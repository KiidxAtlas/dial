//! Private session-scoped unsent input. Restoring never starts work.
use super::Shell;
use crate::app::core::App;
use crate::config::paths::Layout;
use crate::platform::{atomic, fs};
use crate::ui::composer::recovery::{RecoverySink, RecoverySnapshot, RecoveryState};
use anyhow::{Context, Result, ensure};
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
mod images;

/// Saved records retained before a recovered draft must wait in the editor.
const MAX_SAVED: usize = 4;
/// How soon a failed writer open is first retried while the editor keeps its input. Every further
/// failure doubles the wait up to [`OPEN_RETRY_MAX`]; explicit recovery commands retry at once.
const OPEN_RETRY: Duration = Duration::from_secs(1);
const OPEN_RETRY_MAX: Duration = Duration::from_secs(32);
/// The recovery store's directory under a project's private state directory.
const DIRECTORY: &str = "input-recovery";

#[derive(Clone)]
struct Record {
    version: u32,
    project: PathBuf,
    session: String,
    pending: Vec<RecoverySnapshot>,
    current: RecoverySnapshot,
}

struct Store {
    path: PathBuf,
    lock_path: PathBuf,
    _lease: File,
    record: Record,
    /// Sidecars referenced by this writer's last publication; `None` before its first one.
    published: Option<images::Referenced>,
}

#[cfg(unix)]
impl Drop for Store {
    fn drop(&mut self) {
        // A concurrently spawned child can still hold a duplicate of our flock descriptor.
        // Release ownership now, rather than waiting for the child to exec or exit.
        let _ = File::unlock(&self._lease);
    }
}

impl Store {
    fn open(layout: &Layout, session: &str) -> Result<Self> {
        Self::open_inner(layout, session, false)
    }

    fn open_inner(layout: &Layout, session: &str, reset: bool) -> Result<Self> {
        ensure!(valid_session(session), "invalid recovery session identity");
        let dir = layout.state_dir.join(DIRECTORY);
        let (lock_path, lease) = acquire_lease(&dir, session)?;
        let path = dir.join(format!("{session}.json"));
        let mut record = match if reset {
            None
        } else {
            atomic::read_private(&path)?
        } {
            Some(bytes) => images::load(&path, &bytes)?,
            None => Record {
                version: 1,
                project: layout.project_root.clone(),
                session: session.into(),
                pending: Vec::new(),
                current: RecoverySnapshot::default(),
            },
        };
        ensure!(
            record.version == 1
                && record.project == layout.project_root
                && record.session == session,
            "input recovery identity/version mismatch; kept unchanged"
        );
        ensure!(
            record.pending.len() <= MAX_SAVED,
            "too many retained input recovery records"
        );
        record.current.validate()?;
        for snapshot in &record.pending {
            snapshot.validate()?;
        }
        images::hydrate(&mut record, &path)?;
        // With every saved slot occupied, the current draft stays in the record unchanged. The
        // shell places it in the editor as held input instead of dropping or overwriting it.
        if !record.current.is_empty() && record.pending.len() < MAX_SAVED {
            record.pending.push(std::mem::take(&mut record.current));
        }
        Ok(Self {
            path,
            lock_path,
            _lease: lease,
            record,
            published: None,
        })
    }

    /// Owner-private state can be deleted while Dial runs (for example by a disk cleanup). Our
    /// lease would then lock an unlinked file, so recreate the directory and take the session
    /// lease again before writing. A different process that claimed the session meanwhile wins:
    /// the save fails closed and nothing is overwritten.
    fn renew_lease(&mut self) -> Result<()> {
        let held = fs::identity(&self._lease)?;
        match fs::path_identity(&self.lock_path) {
            Ok(current) if current == held => return Ok(()),
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        let dir = self
            .lock_path
            .parent()
            .context("input recovery lock has no directory")?;
        let session = self
            .lock_path
            .file_stem()
            .context("input recovery lock has no session")?
            .to_string_lossy()
            .into_owned();
        let (lock_path, lease) = acquire_lease(dir, &session)
            .context("input recovery storage was removed and could not be reclaimed")?;
        self.lock_path = lock_path;
        self._lease = lease;
        Ok(())
    }

    fn publish(&mut self, record: Record) -> Result<()> {
        self.renew_lease()?;
        self.publish_claimed(record)
    }

    fn require_lease(&self) -> Result<()> {
        ensure!(
            fs::path_identity(&self.lock_path)? == fs::identity(&self._lease)?,
            "saved input lease changed"
        );
        Ok(())
    }

    fn publish_claimed(&mut self, record: Record) -> Result<()> {
        self.require_lease()?;
        let (bytes, referenced) = images::prepare(&record, &self.path)?;
        self.require_lease()?;
        atomic::write_private(&self.path, &bytes)?;
        self.record = record;
        // Only the committed record may retire sidecars. If pruning fails, the leftovers are
        // unreferenced private files that a later publish retries; the saved input stays valid.
        let _ = images::prune(&self.path, &referenced);
        self.published = Some(referenced);
        Ok(())
    }

    fn checkpoint(&mut self, snapshot: &RecoverySnapshot) -> Result<()> {
        if self.record.current == *snapshot {
            return Ok(());
        }
        let mut next = self.record.clone();
        next.current = snapshot.clone();
        self.publish(next)
    }

    /// A forced checkpoint must restore a record or sidecar deleted since the last save (for
    /// example by a disk cleanup), so it republishes unless memory matches and those files are
    /// still present. That check is a few metadata reads; a publication decodes, hashes and
    /// compares every image and rewrites the record.
    fn persist_current(&mut self, snapshot: &RecoverySnapshot) -> Result<()> {
        if self.record.current == *snapshot && self.durable() {
            return Ok(());
        }
        let mut next = self.record.clone();
        next.current = snapshot.clone();
        self.publish(next)
    }

    /// Whether the in-memory record needs no publication: this writer published it and every file
    /// it wrote is still there, or nothing was ever saved and there is nothing to save.
    fn durable(&self) -> bool {
        match &self.published {
            Some(referenced) => self.path.is_file() && images::present(&self.path, referenced),
            None => self.record.pending.is_empty() && self.record.current.is_empty(),
        }
    }

    /// Deletes the committed record and all its sidecars. The lease file stays while this writer
    /// lives; the caller removes it once the writer is dropped.
    fn erase(&mut self) -> Result<()> {
        self.renew_lease()?;
        self.erase_claimed()
    }

    fn erase_claimed(&mut self) -> Result<()> {
        self.require_lease()?;
        erase(&self.path)?;
        self.record.pending.clear();
        self.record.current = RecoverySnapshot::default();
        self.published = None;
        Ok(())
    }

    /// Publishes this session's saved records and `current` in the store of the project the
    /// session moved to, and returns that writer. Records an earlier stay left at the destination
    /// are older, so they come first; whatever exceeds the saved slots is dropped from that old
    /// end and counted for the caller to report. The source is untouched: the caller erases it.
    fn carry_to(&self, target: &Layout, current: RecoverySnapshot) -> Result<(Store, usize)> {
        let mut destination = Store::open(target, &self.record.session)?;
        let mut next = destination.record.clone();
        if !next.current.is_empty() {
            next.pending.push(std::mem::take(&mut next.current));
        }
        next.pending.extend(self.record.pending.iter().cloned());
        let dropped = next.pending.len().saturating_sub(MAX_SAVED);
        next.pending.drain(..dropped);
        next.current = current;
        // An empty record needs no file unless it replaces one that is already there.
        if !next.pending.is_empty() || !next.current.is_empty() || destination.path.exists() {
            destination.publish(next)?;
        }
        Ok((destination, dropped))
    }
}

fn valid_session(session: &str) -> bool {
    !session.is_empty()
        && session.len() <= 128
        && session
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Removes a record file and its sidecar directory. Absent files are not an error.
fn erase(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(error).with_context(|| format!("removing {}", path.display()));
        }
    }
    images::remove_all(path)
}

/// Deletes everything saved for `session` under the project state directory `state_dir`: the
/// record, its sidecars and the lease file. Callers run it once the session's journal is deleted;
/// a journal that was kept keeps its saved input. Returns whether a record or sidecars existed.
/// A writer lease held elsewhere refuses the removal.
pub(crate) fn remove_saved_input(state_dir: &Path, session: &str) -> Result<bool> {
    if !valid_session(session) {
        // No store can exist for such an id, and it is never joined into a path.
        return Ok(false);
    }
    let dir = state_dir.join(DIRECTORY);
    let exists = |name: String| std::fs::symlink_metadata(dir.join(name)).is_ok();
    let saved = exists(format!("{session}.json")) || exists(format!("{session}-images"));
    if !saved && !exists(format!("{session}.lock")) {
        return Ok(false);
    }
    let (lock_path, lease) = acquire_lease(&dir, session)?;
    let erased = erase(&dir.join(format!("{session}.json")));
    // As in `Store::drop`: a spawned child may still hold a duplicate of the lock descriptor.
    #[cfg(unix)]
    let _ = File::unlock(&lease);
    drop(lease);
    let _ = std::fs::remove_file(lock_path);
    erased.map(|()| saved)
}

/// Moves `session`'s saved input from the `source` project to `target` after its journal was
/// relocated by a caller that holds no recovery writer (`dial rpc`). The terminal shell carries
/// its own live writer instead (`Shell::poll_input_recovery`).
pub(in crate::app) fn carry_saved_input(
    source: &Layout,
    target: &Layout,
    session: &str,
) -> Result<()> {
    if !valid_session(session) {
        return Ok(());
    }
    let record = source
        .state_dir
        .join(DIRECTORY)
        .join(format!("{session}.json"));
    if std::fs::symlink_metadata(record).is_err() {
        // Nothing to carry; a bare lease file or orphaned sidecars are only removed.
        return remove_saved_input(&source.state_dir, session).map(|_| ());
    }
    let mut store = Store::open(source, session)?;
    store.carry_to(target, store.record.current.clone())?;
    let erased = store.erase();
    let lock_path = store.lock_path.clone();
    drop(store);
    let _ = std::fs::remove_file(lock_path);
    erased
}

/// Create an owner-private local state directory if needed and lock a session's store.
pub(in crate::app) fn acquire_lease(dir: &Path, session: &str) -> Result<(PathBuf, File)> {
    ensure!(
        valid_session(session),
        "invalid local state session identity"
    );
    atomic::private_dir(dir)?;
    let lock_path = dir.join(format!("{session}.lock"));
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true);
    let lease = fs::open_nofollow_nonblocking(&options, &lock_path)?;
    atomic::check_file(&lease)?;
    fs::try_lock_journal(&lease, true)
        .context("another Dial process owns this session's local state store")?;
    Ok((lock_path, lease))
}

/// Temporary-file names are random, so the same failure would otherwise never compare equal and
/// every retry would print another note. Compare errors with those names masked.
fn stable_error(error: &str) -> String {
    let mut stable = String::with_capacity(error.len());
    let mut rest = error;
    while let Some(index) = rest.find(".tmp") {
        stable.push_str(&rest[..index + 4]);
        rest = &rest[index + 4..];
        let random = rest.bytes().take_while(u8::is_ascii_alphanumeric).count();
        if random > 0 {
            stable.push('*');
            rest = &rest[random..];
        }
    }
    stable.push_str(rest);
    stable
}

/// Fail closed at execution boundaries: an older record must not resurrect a send.
fn fail_closed_sink() -> RecoverySink {
    Arc::new(|_| anyhow::bail!("recovery unavailable; resolve the recovery error before sending"))
}

#[derive(Default)]
pub(in crate::app::shell) struct InputRecovery {
    layout: Option<Layout>,
    session: String,
    store: Option<Arc<Mutex<Store>>>,
    checked: Option<Instant>,
    retry_at: Option<Instant>,
    /// Consecutive failed opens of the bound session; sets the wait before the next retry.
    open_failures: u32,
    error: Option<String>,
    epoch: Arc<AtomicU64>,
    saved: Option<Checkpoint>,
    save_job: Option<SaveJob>,
}

struct Checkpoint {
    epoch: u64,
    state: RecoveryState,
}

struct SaveJob {
    checkpoint: Checkpoint,
    /// `Ok(false)` reports a save skipped because a newer ownership barrier owns the input.
    result: Receiver<std::result::Result<bool, String>>,
}

/// A review is bound to the writer lease, session, saved records and exact current input.
pub(in crate::app::shell) struct InputPreview {
    store: Arc<Mutex<Store>>,
    session: String,
    pending: Vec<RecoverySnapshot>,
    /// The saved record a restore acts on: the oldest for `/draft`.
    index: usize,
    current: RecoverySnapshot,
}

impl InputPreview {
    pub(in crate::app::shell) fn text(&self) -> String {
        let saved = self
            .pending
            .get(self.index)
            .map_or_else(|| "[no saved input]".into(), RecoverySnapshot::preview_text);
        format!(
            "Session: {}\nSaved records: {} (oldest shown first)\n\nSAVED INPUT\n{}\n\nCURRENT INPUT\n{}\n\nRestore held refuses nonempty current input. Replace reviewed input overwrites only the current input shown here. Discard removes all saved records, not current input. Nothing here sends a request. PageUp/PageDown scroll; Keep current or Esc cancels.",
            self.session,
            self.pending.len(),
            saved,
            self.current.preview_text()
        )
    }
}

#[derive(Clone, Copy)]
pub(in crate::app::shell) enum InputReviewChoice {
    Keep,
    RestoreHeld,
    ReplaceReviewed,
    Discard,
}

impl Shell {
    /// Must run before changing an agent/session/project, while the old editor still owns its key.
    pub(in crate::app) fn prepare_input_session_change(&mut self) -> Result<()> {
        if self.input_recovery.session.is_empty() {
            ensure!(
                self.composer.recovery_snapshot()?.is_empty(),
                "input recovery is not bound yet; keep this session open until unsent input can be saved"
            );
            return Ok(());
        }
        if self.input_recovery.store.is_none() {
            // A transient open failure must not block leaving: retry now, before refusing.
            self.open_input_recovery();
        }
        let Some(_) = self.input_recovery.store.as_ref() else {
            // No writer: leaving is allowed only with nothing unsaved in the editor or queue.
            // Nothing is written, and the old record stays untouched for a later reopen.
            // Sends stay fail-closed while the editor is still bound to this session.
            let error = self
                .input_recovery
                .error
                .clone()
                .unwrap_or_else(|| "input recovery is unavailable".into());
            ensure!(
                self.composer.recovery_snapshot()?.is_empty(),
                "Cannot leave this session: unsent input was not saved: {error}. Your draft and queue are unchanged; copy them or resolve the recovery error first."
            );
            return Ok(());
        };
        self.checkpoint_input(true);
        if let Some(error) = &self.input_recovery.error {
            anyhow::bail!(
                "Cannot leave this session: unsent input was not saved: {error}. Resolve the recovery error first; your draft and queue are unchanged."
            );
        }
        Ok(())
    }

    /// Defensive fallback for identity owners; a failed save never clears the old input.
    pub(in crate::app) fn recovery_session_changed(&mut self, _id: &str) -> bool {
        if let Err(error) = self.prepare_input_session_change() {
            self.note("Input recovery", format!("{error:#}"));
            return false;
        }
        self.composer.clear_recovery_input();
        self.composer.set_recovery_sink(None);
        self.input_recovery.store = None;
        self.input_recovery.saved = None;
        self.input_recovery.session.clear();
        self.input_recovery.checked = None;
        true
    }

    pub(in crate::app) fn poll_input_recovery(&mut self, app: &App) -> bool {
        if self.session_id.is_empty() {
            return false;
        }
        let different_project = self
            .input_recovery
            .layout
            .as_ref()
            .is_some_and(|layout| layout.project_root != app.layout.project_root);
        if different_project && self.input_recovery.session == self.session_id {
            // The same session under another project root was relocated (`/move`, `/wt`): its
            // saved input follows it instead of staying behind in the old project.
            self.carry_input_recovery(&app.layout);
            return true;
        }
        if different_project && !self.recovery_session_changed("") {
            return true;
        }
        self.input_recovery.layout = Some(app.layout.clone());
        if self.input_recovery.session != self.session_id {
            self.input_recovery.session = self.session_id.clone();
            // The previous session's writer must never receive this session's input.
            self.input_recovery.store = None;
            self.input_recovery.error = None;
            self.input_recovery.open_failures = 0;
            self.composer.set_recovery_sink(Some(fail_closed_sink()));
            return self.open_input_recovery();
        }
        if self.input_recovery.store.is_none()
            && self
                .input_recovery
                .retry_at
                .is_some_and(|at| Instant::now() >= at)
        {
            return self.open_input_recovery();
        }
        self.checkpoint_input(false)
    }

    /// Opens the bound session's writer or schedules a retry. A failure never latches: a later
    /// poll, an explicit recovery command or a session change tries again while the editor keeps
    /// its input.
    fn open_input_recovery(&mut self) -> bool {
        let Some(layout) = self.input_recovery.layout.clone() else {
            return false;
        };
        self.input_recovery.checked = Some(Instant::now());
        match Store::open(&layout, &self.input_recovery.session) {
            Ok(store) => {
                let count = store.record.pending.len();
                let held = !store.record.current.is_empty();
                if held {
                    // Every saved slot is occupied: the recovered draft becomes held editor input.
                    // An editor that already has text refuses it, and the saved record stays intact.
                    if let Err(error) = self
                        .composer
                        .restore_recovery(store.record.current.clone(), false)
                    {
                        self.recovery_unavailable(format!(
                            "all {MAX_SAVED} saved slots are full and the recovered draft cannot enter the editor ({error:#}). Clear the editor and queue, then run /draft, to recover it; /draft discard removes the saved records and keeps this draft as the only saved one"
                        ));
                        return true;
                    }
                }
                self.install_store(store);
                if held {
                    self.note("Recover input", format!("All {MAX_SAVED} saved slots are in use, so the recovered draft is held in the editor. Nothing was discarded; /draft previews saved records."));
                } else if count > 0 {
                    self.note("Recover input", format!("{count} saved unsent draft/queue record(s) for this session. /draft previews saved and current input before you choose. Restored requests stay held until you send or /draft resume."));
                }
            }
            Err(error) => self.recovery_unavailable(format!("{error:#}")),
        }
        true
    }

    /// An explicit recovery command never waits for the backed-off automatic retry.
    pub(in crate::app::shell) fn reopen_input_recovery(&mut self) {
        if self.input_recovery.store.is_none()
            && self.input_recovery.layout.is_some()
            && !self.input_recovery.session.is_empty()
        {
            self.open_input_recovery();
        }
    }

    /// The bound session now lives under another project root. Its saved records move to that
    /// project's store and the editor keeps its input, bound to the new writer. If they cannot be
    /// moved, a note names the project they stayed in and the editor is still kept.
    fn carry_input_recovery(&mut self, target: &Layout) {
        let old_root = self
            .input_recovery
            .layout
            .as_ref()
            .map(|layout| layout.project_root.display().to_string())
            .unwrap_or_default();
        self.input_recovery.epoch.fetch_add(1, Ordering::AcqRel);
        if let Some(job) = self.input_recovery.save_job.take() {
            // The in-memory record is what moves; wait so no late write lands in the old store.
            let _ = job.result.recv();
        }
        self.reopen_input_recovery();
        let carried = self
            .input_recovery
            .store
            .clone()
            .context("its recovery writer is unavailable")
            .and_then(|store| {
                let current = self.composer.recovery_snapshot()?;
                let mut source = store
                    .lock()
                    .map_err(|_| anyhow::anyhow!("input recovery lock poisoned"))?;
                let (destination, dropped) = source.carry_to(target, current)?;
                // The destination is authoritative now; a source that cannot be erased is stale.
                let leftover = source.erase().err();
                Ok((destination, dropped, leftover, source.lock_path.clone()))
            });
        self.input_recovery.layout = Some(target.clone());
        match carried {
            Ok((destination, dropped, leftover, old_lock)) => {
                self.install_store(destination);
                // Every clone of the old writer is gone now, so its lease file can go too.
                let _ = std::fs::remove_file(old_lock);
                if dropped > 0 {
                    self.note("Input recovery", format!("This session's saved input moved with it. {dropped} older saved record(s) left in this project by an earlier stay were discarded to fit the {MAX_SAVED} saved slots."));
                }
                if let Some(error) = leftover {
                    self.note("Input recovery", format!("This session's saved input moved with it, but the old copy in {old_root} could not be removed: {error:#}"));
                }
            }
            Err(error) => {
                self.note("Input recovery", format!("Saved unsent input for this session stayed in {old_root} and was not moved: {error:#}. Your editor and queue are unchanged."));
                self.input_recovery.store = None;
                self.input_recovery.error = None;
                self.input_recovery.open_failures = 0;
                self.composer.set_recovery_sink(Some(fail_closed_sink()));
                self.open_input_recovery();
            }
        }
    }

    fn install_store(&mut self, store: Store) {
        self.input_recovery.epoch.fetch_add(1, Ordering::AcqRel);
        self.input_recovery.saved = None;
        let store = Arc::new(Mutex::new(store));
        let sink = store.clone();
        let epoch = self.input_recovery.epoch.clone();
        self.composer
            .set_recovery_sink(Some(Arc::new(move |snapshot| {
                epoch.fetch_add(1, Ordering::AcqRel);
                sink.lock()
                    .map_err(|_| anyhow::anyhow!("input recovery lock poisoned"))?
                    .checkpoint(snapshot)
            })));
        self.input_recovery.store = Some(store);
        self.input_recovery.error = None;
        self.input_recovery.retry_at = None;
        self.input_recovery.open_failures = 0;
    }

    fn recovery_unavailable(&mut self, error: String) {
        // No writer lease means no writes or discard, but the editor keeps its input.
        self.input_recovery.store = None;
        // A permanent failure (a corrupt record, a draft that cannot enter the editor) would
        // otherwise reload and re-verify the whole record on the UI thread every second.
        let wait = OPEN_RETRY
            .saturating_mul(1 << self.input_recovery.open_failures.min(8))
            .min(OPEN_RETRY_MAX);
        self.input_recovery.open_failures = self.input_recovery.open_failures.saturating_add(1);
        self.input_recovery.retry_at = Some(Instant::now() + wait);
        self.composer.set_recovery_sink(Some(fail_closed_sink()));
        if self.input_recovery.error.as_deref().map(stable_error) != Some(stable_error(&error)) {
            self.note(
                "Input recovery",
                format!("Recovery unavailable: {error}. Saved input was not changed; retrying while your editor keeps its input."),
            );
        }
        self.input_recovery.error = Some(error);
    }

    /// At most one background timer write exists. Execution barriers invalidate older snapshots
    /// before taking the writer mutex, so a delayed save cannot resurrect already-consumed input.
    pub(in crate::app) fn checkpoint_input(&mut self, force: bool) -> bool {
        if force {
            self.input_recovery.epoch.fetch_add(1, Ordering::AcqRel);
        }
        let mut changed = false;
        if let Some(job) = self.input_recovery.save_job.take() {
            let result = if force {
                job.result
                    .recv()
                    .unwrap_or_else(|_| Err("input recovery writer stopped".into()))
            } else {
                match job.result.try_recv() {
                    Ok(result) => result,
                    Err(TryRecvError::Empty) => {
                        self.input_recovery.save_job = Some(job);
                        return false;
                    }
                    Err(TryRecvError::Disconnected) => Err("input recovery writer stopped".into()),
                }
            };
            if matches!(result, Ok(true)) {
                self.input_recovery.saved = Some(job.checkpoint);
            }
            // A save skipped for a newer ownership barrier wrote nothing, so it proves nothing
            // about the store: it must not clear a recorded failure.
            if !matches!(result, Ok(false)) {
                changed |= self.input_recovery_result(result.err());
            }
        }
        if !force
            && self
                .input_recovery
                .checked
                .is_some_and(|at| at.elapsed() < Duration::from_millis(750))
        {
            return changed;
        }
        self.input_recovery.checked = Some(Instant::now());
        let Some(store) = self.input_recovery.store.clone() else {
            return changed;
        };
        let epoch = self.input_recovery.epoch.clone();
        let expected = epoch.load(Ordering::Acquire);
        let previous = self
            .input_recovery
            .saved
            .as_ref()
            .filter(|saved| {
                !force && self.input_recovery.error.is_none() && saved.epoch == expected
            })
            .map(|saved| &saved.state);
        let (state, snapshot) = match self.composer.capture_recovery(previous) {
            Ok(Some(captured)) => captured,
            Ok(None) => return changed,
            Err(error) => return self.input_recovery_result(Some(format!("{error:#}"))) || changed,
        };
        let checkpoint = Checkpoint {
            epoch: expected,
            state,
        };
        if force {
            let result = store
                .lock()
                .map_err(|_| anyhow::anyhow!("input recovery lock poisoned"))
                .and_then(|mut store| store.persist_current(&snapshot));
            if result.is_ok() {
                self.input_recovery.saved = Some(checkpoint);
            }
            return self.input_recovery_result(result.err().map(|error| format!("{error:#}")))
                || changed;
        }
        let (tx, result) = mpsc::channel();
        self.input_recovery.save_job = Some(SaveJob { checkpoint, result });
        std::thread::spawn(move || {
            let result = store
                .lock()
                .map_err(|_| anyhow::anyhow!("input recovery lock poisoned"))
                .and_then(|mut store| {
                    if epoch.load(Ordering::Acquire) != expected {
                        return Ok(false);
                    }
                    store.checkpoint(&snapshot).map(|()| true)
                });
            // Release this clone of the writer before reporting, so whoever waited for the job
            // can drop the writer and reopen or remove its files at once.
            drop(store);
            let _ = tx.send(result.map_err(|error| format!("{error:#}")));
        });
        changed
    }

    fn input_recovery_result(&mut self, error: Option<String>) -> bool {
        if error.as_deref().map(stable_error)
            == self.input_recovery.error.as_deref().map(stable_error)
        {
            return false;
        }
        if let Some(error) = &error {
            self.note(
                "Input recovery",
                format!("Could not save unsent input: {error}"),
            );
        }
        self.input_recovery.error = error;
        true
    }

    /// Returns true for the /draft command family. Explicit replace is the only overwrite path.
    pub(in crate::app) fn input_recovery_command(&mut self, command: &str) -> bool {
        let mut words = command.split_whitespace();
        if words.next() != Some("/draft") {
            return false;
        }
        let action = words.next().unwrap_or("status");
        if words.next().is_some() {
            self.note(
                "Input recovery",
                "Use /draft restore, replace, discard or resume.",
            );
            return true;
        }
        let result = self.input_recovery_action(action);
        match result {
            Ok(text) => self.note("Input recovery", text),
            Err(error) => self.note("Input recovery", format!("{error:#}")),
        }
        true
    }

    /// Call only after an explicit history-return action and after binding the destination session.
    /// Unlike replacement, this never overwrites a newer destination draft or queue. The newest
    /// saved record is restored: it is the input this conversation held when it was last left,
    /// while older records stay saved for `/draft`.
    pub(in crate::app) fn restore_input_recovery_if_empty(&mut self) -> bool {
        if !self
            .composer
            .recovery_snapshot()
            .is_ok_and(|snapshot| snapshot.is_empty())
        {
            return false;
        }
        let restored = self.preview_input_recovery().and_then(|mut preview| {
            preview.index = preview.pending.len().saturating_sub(1);
            self.apply_input_review(preview, InputReviewChoice::RestoreHeld)
        });
        match restored {
            Ok(text) => {
                self.note("Input recovery", text);
                true
            }
            Err(error) => {
                self.note(
                    "Input recovery",
                    format!("Could not restore input: {error:#}"),
                );
                false
            }
        }
    }

    pub(in crate::app::shell) fn preview_input_recovery(&self) -> Result<InputPreview> {
        let store = self
            .input_recovery
            .store
            .clone()
            .context("recovery is unavailable for this session; saved input was not changed")?;
        let pending = {
            let writer = store
                .lock()
                .map_err(|_| anyhow::anyhow!("input recovery lock poisoned"))?;
            ensure!(
                writer.record.session == self.session_id,
                "recovery session changed; reopen /draft"
            );
            writer.record.pending.clone()
        };
        Ok(InputPreview {
            store,
            session: self.session_id.clone(),
            pending,
            index: 0,
            current: self.composer.recovery_snapshot()?,
        })
    }

    pub(in crate::app::shell) fn apply_input_review(
        &mut self,
        preview: InputPreview,
        choice: InputReviewChoice,
    ) -> Result<String> {
        if matches!(choice, InputReviewChoice::Keep) {
            return Ok("Current input and saved records kept unchanged.".into());
        }
        ensure!(
            self.session_id == preview.session
                && self
                    .input_recovery
                    .store
                    .as_ref()
                    .is_some_and(|store| Arc::ptr_eq(store, &preview.store)),
            "recovery session changed; reopen /draft to review again"
        );
        ensure!(
            self.composer.recovery_snapshot()? == preview.current,
            "current input changed after preview; reopen /draft to review again"
        );
        self.input_recovery.epoch.fetch_add(1, Ordering::AcqRel);
        let mut store = preview
            .store
            .lock()
            .map_err(|_| anyhow::anyhow!("input recovery lock poisoned"))?;
        ensure!(
            store.record.pending == preview.pending,
            "saved input changed after preview; reopen /draft to review again"
        );
        if matches!(choice, InputReviewChoice::Discard) {
            let mut next = store.record.clone();
            next.pending.clear();
            next.current = preview.current;
            store.publish(next)?;
            return Ok("Saved recovery records discarded; current editor and queue kept.".into());
        }
        let snapshot = preview
            .pending
            .get(preview.index)
            .cloned()
            .context("no saved input for this session")?;
        self.composer.restore_recovery(
            snapshot,
            matches!(choice, InputReviewChoice::ReplaceReviewed),
        )?;
        let result = (|| {
            let mut next = store.record.clone();
            next.pending.remove(preview.index);
            next.current = self.composer.recovery_snapshot()?;
            store.publish(next)
        })();
        if let Err(error) = result {
            self.composer.restore_recovery(preview.current, true)?;
            return Err(error);
        }
        Ok("Input restored and held. Review it, then Enter to send or /draft resume to release the queue.".into())
    }

    /// `/draft discard` without a writer. A record that still loads keeps the draft that was
    /// waiting for a free slot: it becomes the only saved record instead of being wiped with the
    /// rest. Only a record that cannot be read at all is reset.
    fn discard_unopened_input(&mut self) -> Result<String> {
        let layout = self
            .input_recovery
            .layout
            .clone()
            .context("recovery has not been initialized")?;
        let current = self.composer.recovery_snapshot()?;
        let mut store = Store::open(&layout, &self.session_id)
            .or_else(|_| Store::open_inner(&layout, &self.session_id, true))?;
        let mut next = store.record.clone();
        let waiting = std::mem::take(&mut next.current);
        next.pending.clear();
        if !waiting.is_empty() && waiting != current {
            next.pending.push(waiting);
        }
        next.current = current;
        store.publish(next)?;
        let kept = !store.record.pending.is_empty();
        self.install_store(store);
        Ok(if kept {
            "Saved recovery records discarded. The recovered draft that was waiting for a free slot is now the only saved record; current editor and queue kept."
        } else {
            "Saved recovery records discarded; current editor and queue kept."
        }
        .into())
    }

    fn input_recovery_action(&mut self, action: &str) -> Result<String> {
        self.input_recovery.epoch.fetch_add(1, Ordering::AcqRel);
        if action != "resume" {
            self.reopen_input_recovery();
        }
        if action == "discard" && self.input_recovery.store.is_none() {
            return self.discard_unopened_input();
        }
        if action == "resume" {
            self.composer.resume_recovered_queue();
            return Ok("Recovered queue released by your explicit request.".into());
        }
        if action == "restore" {
            let preview = self.preview_input_recovery()?;
            return self.apply_input_review(preview, InputReviewChoice::RestoreHeld);
        }
        let store = self
            .input_recovery
            .store
            .clone()
            .context("recovery is unavailable for this session")?;
        let mut store = store
            .lock()
            .map_err(|_| anyhow::anyhow!("input recovery lock poisoned"))?;
        match action {
            "status" => Ok(format!(
                "{} saved input record(s). /draft opens a read-only preview with Restore held, Keep current, Replace reviewed input and Discard saved choices. /draft resume releases a held queue.",
                store.record.pending.len()
            )),
            "discard" => {
                let mut next = store.record.clone();
                next.pending.clear();
                next.current = self.composer.recovery_snapshot()?;
                store.publish(next)?;
                Ok("Saved recovery records discarded; current editor and queue kept.".into())
            }
            "replace" => anyhow::bail!("Replacement requires a fresh review; open /draft replace."),
            _ => anyhow::bail!("Use /draft restore, replace, discard or resume."),
        }
    }
}

#[cfg(test)]
mod tests;
