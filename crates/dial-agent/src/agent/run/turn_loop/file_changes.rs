//! A turn's net local file changes, independent of Git and of undo's pre-image storage. The scans
//! see what everyone changed; the caller names the paths that are not this session's.
use crate::storage::checkpoint::TurnVersion;
use crate::tools::Workspace;
use dial_core::workspace_copy::{
    DEPENDENCY_DIRS, ROOT_GENERATED_DIRS, SECRET_DIRS, is_secret_file,
};
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime},
};

const MAX_ENTRIES: usize = 100_000;
const MAX_BYTES: u64 = 1024 * 1024 * 1024;
pub(super) const MAX_REPORTED_PATHS: usize = 2_000;
/// Uncheckpointed (notably shell) edits need a preimage. Keep only a bounded sample of
/// the bytes already being fingerprinted, shared across scans, never written to the receipt.
pub(super) const CACHE_BYTES: u64 = 16 * 1024 * 1024;
const CACHE_FILE_BYTES: u64 = 512 * 1024;
const DIFF_BUDGET: Duration = Duration::from_millis(500);
/// How long before a scan a file must last have been modified for its fingerprint to be kept
/// for later scans. A write after the contents were read then always moves the modification
/// time, even on a filesystem that records it in two-second steps.
const SETTLED: Duration = Duration::from_secs(2);

#[derive(Serialize)]
pub(super) struct FileChanges {
    paths: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    line_counts: Vec<Value>,
    /// None means the tracked scope was covered at both boundaries and the list was not capped.
    incomplete: Option<&'static str>,
}

type Fingerprint = ([u8; 32], u32);
type Files = BTreeMap<PathBuf, Tracked>;

/// File metadata that differs after any write to the file or replacement of it.
#[derive(Clone, PartialEq, Eq)]
struct Stamp {
    len: u64,
    modified: SystemTime,
    created: Option<SystemTime>,
    /// The device and inode: a file renamed over this one is a different file.
    #[cfg(unix)]
    inode: (u64, u64),
    /// The status change time, which a program cannot set back as it can `modified`.
    #[cfg(unix)]
    changed: (i64, i64),
}

impl Stamp {
    fn of(meta: &fs::Metadata) -> io::Result<Self> {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Ok(Self {
            len: meta.len(),
            modified: meta.modified()?,
            created: meta.created().ok(),
            #[cfg(unix)]
            inode: (meta.dev(), meta.ino()),
            #[cfg(unix)]
            changed: (meta.ctime(), meta.ctime_nsec()),
        })
    }

    /// Whether the file was last modified at least [`SETTLED`] before `scan_started`.
    fn settled(&self, scan_started: SystemTime) -> bool {
        self.modified
            .checked_add(SETTLED)
            .is_some_and(|earliest| earliest <= scan_started)
    }
}

struct Tracked {
    fingerprint: Fingerprint,
    content: Option<Arc<[u8]>>,
    /// Set when the contents were read from a settled file. While the file's metadata still
    /// equals it, a later scan takes `fingerprint` instead of reading the file again.
    stamp: Option<Stamp>,
}

/// The tracked files of a workspace with a fingerprint of each one's contents and mode.
///
/// A turn takes one before and one after, and reading every file both times costs more than
/// the rest of a short turn in a large project. A scan given an earlier snapshot therefore
/// reads only the files whose metadata changed since, or that were modified too recently for
/// metadata to be trusted. Where a program can set a modification time back and no status
/// change time exists to betray it (Windows), such a rewrite of a file to the same length is
/// not seen.
pub(in crate::agent) struct Snapshot {
    roots: BTreeSet<PathBuf>,
    files: Files,
    complete: bool,
}

/// A repository's own ignore rules, used only to skip whole directories such as experiment output
/// or generated trees (the scan already skips `target/` and `node_modules/` the same way).
/// Ignored files inside scanned directories still count, so the list stays independent of Git.
#[derive(Clone, Default)]
struct IgnoredDirs(Arc<Mutex<Vec<(PathBuf, Gitignore)>>>);

impl IgnoredDirs {
    /// Load `dir`'s root ignore rules when it is a repository root. Nested `.gitignore` files are
    /// not read; directories they alone exclude are scanned within the usual limits.
    fn register(&self, dir: &Path) {
        if !dir.join(".git").exists() {
            return;
        }
        let mut repos = self.0.lock().unwrap_or_else(|p| p.into_inner());
        if repos.iter().any(|(root, _)| root == dir) {
            return;
        }
        let mut builder = GitignoreBuilder::new(dir);
        // A malformed pattern line is skipped; the remaining rules still apply.
        let _ = builder.add(dir.join(".gitignore"));
        let _ = builder.add(dir.join(".git/info/exclude"));
        if let Ok(rules) = builder.build() {
            repos.push((dir.to_owned(), rules));
        }
    }

    fn register_ancestors(&self, root: &Path) {
        for dir in root.ancestors() {
            self.register(dir);
        }
    }

    fn is_ignored(&self, dir: &Path) -> bool {
        let repos = self.0.lock().unwrap_or_else(|p| p.into_inner());
        repos.iter().any(|(root, rules)| {
            dir != root && dir.starts_with(root) && rules.matched(dir, true).is_ignore()
        })
    }
}

/// What a scan covers, taken from the workspace up front so a scan can run on another thread.
struct Scope {
    roots: BTreeSet<PathBuf>,
    exclusions: Vec<PathBuf>,
}

impl Scope {
    fn of(workspace: &Workspace) -> Self {
        Self {
            roots: workspace.roots().map(Path::to_owned).collect(),
            exclusions: workspace
                .file_tracking_exclusions()
                .map(Path::to_owned)
                .collect(),
        }
    }

    /// Scan the files in scope, taking from `known` the fingerprints of files unchanged since.
    fn scan(self, known: Option<&Snapshot>) -> Snapshot {
        let scan_started = SystemTime::now();
        let Self { roots, exclusions } = self;
        let mut snapshot = Snapshot {
            roots,
            files: Files::new(),
            complete: true,
        };
        let mut entries = 0;
        let mut bytes = MAX_BYTES;
        // Reserve space for creations even when unchanged files already fill the cache.
        let mut creations = if known.is_some() { CACHE_BYTES / 4 } else { 0 };
        let mut cache = CACHE_BYTES - creations;
        for root in &snapshot.roots {
            // Do not scan an overlapping attached root twice or bypass the parent's exclusions.
            if snapshot
                .roots
                .iter()
                .any(|other| other != root && root.starts_with(other))
            {
                continue;
            }
            if exclusions.iter().any(|path| root.starts_with(path))
                || !fs::symlink_metadata(root).is_ok_and(|m| m.is_dir())
            {
                snapshot.complete = false;
                continue;
            }
            let mut builder = ignore::WalkBuilder::new(root);
            builder
                .standard_filters(false)
                .follow_links(false)
                .sort_by_file_path(Path::cmp);
            let ignored = IgnoredDirs::default();
            ignored.register_ancestors(root);
            let exclusions = exclusions.clone();
            builder.filter_entry(move |entry| {
                if entry.depth() == 0 {
                    return true;
                }
                let name = entry.file_name().to_string_lossy();
                let is_dir = entry.file_type().is_some_and(|t| t.is_dir());
                if exclusions.iter().any(|path| entry.path().starts_with(path))
                    || SECRET_DIRS.contains(&name.as_ref())
                    || is_secret_file(&name)
                    || (is_dir
                        && (DEPENDENCY_DIRS.contains(&name.as_ref())
                            || ROOT_GENERATED_DIRS.contains(&name.as_ref())))
                {
                    return false;
                }
                if is_dir {
                    if ignored.is_ignored(entry.path()) {
                        return false;
                    }
                    ignored.register(entry.path());
                }
                true
            });
            for entry in builder.build() {
                entries += 1;
                if entries > MAX_ENTRIES {
                    snapshot.complete = false;
                    return snapshot;
                }
                let Ok(entry) = entry else {
                    snapshot.complete = false;
                    continue;
                };
                if !entry.file_type().is_some_and(|kind| kind.is_file()) {
                    continue;
                }
                let earlier = known.and_then(|known| known.files.get(entry.path()));
                let budget = if earlier.is_none() && known.is_some() {
                    &mut creations
                } else {
                    &mut cache
                };
                match track(entry.path(), earlier, scan_started, &mut bytes, budget) {
                    Ok(value) => {
                        snapshot.files.insert(entry.into_path(), value);
                    }
                    Err(_) => snapshot.complete = false,
                }
            }
        }
        snapshot
    }
}

/// The files a turn starts from. The scan runs beside the first model request, because nothing
/// in the turn can write files before the first hook, check or tool call that is not read-only.
/// Each of those must settle the baseline first, or its own writes could be scanned as the
/// starting state and go unreported.
pub(in crate::agent) enum Baseline {
    Scanning(std::thread::JoinHandle<Snapshot>),
    Ready(Snapshot),
}

impl Baseline {
    /// Start scanning, reusing what the previous turn's snapshot already knows.
    pub(super) fn start(workspace: &Workspace, last_turn: Option<Self>) -> Self {
        let scope = Scope::of(workspace);
        let known = last_turn.map(Self::settle);
        let spawned = std::thread::Builder::new()
            .name("dial-file-baseline".into())
            .spawn(move || scope.scan(known.as_ref()));
        match spawned {
            Ok(scan) => Self::Scanning(scan),
            // No thread to spare: scan here, before the turn does anything.
            Err(_) => Self::Ready(Snapshot::capture(workspace, None)),
        }
    }

    /// The finished snapshot, waiting for the scan if it is still running.
    pub(super) fn settle(self) -> Snapshot {
        match self {
            Self::Ready(snapshot) => snapshot,
            // A failed scan is reported as incomplete, never as an empty project.
            Self::Scanning(scan) => scan.join().unwrap_or_else(|_| Snapshot {
                roots: BTreeSet::new(),
                files: Files::new(),
                complete: false,
            }),
        }
    }
}

impl crate::agent::Agent<'_> {
    /// Wait for the turn's starting scan. Call before anything that may write workspace files.
    pub(in crate::agent) fn settle_file_baseline(&mut self) {
        if let Some(baseline) = self.file_snapshot.take() {
            self.file_snapshot = Some(Baseline::Ready(baseline.settle()));
        }
    }
}

impl Snapshot {
    /// Scan the workspace now, taking from `known` the fingerprints of files unchanged since.
    pub(super) fn capture(workspace: &Workspace, known: Option<&Self>) -> Self {
        Scope::of(workspace).scan(known)
    }

    pub(super) fn changes(
        &self,
        next: &Self,
        root: &Path,
        checkpoint_paths: &[String],
        versions: &[TurnVersion],
        not_own: &dyn Fn(&[String]) -> BTreeSet<String>,
    ) -> FileChanges {
        let complete = self.complete && next.complete && self.roots == next.roots;
        let mut paths = BTreeSet::new();
        let mut incomplete = (!complete).then_some("Workspace roots changed, or a filesystem scan could not cover every tracked file within its limits.");
        for (path, before) in &self.files {
            let changed = match next.files.get(path) {
                Some(after) => before.fingerprint != after.fingerprint,
                None => complete,
            };
            if changed {
                add_path(&mut paths, path, root, &mut incomplete);
            }
        }
        if complete {
            for path in next.files.keys().filter(|p| !self.files.contains_key(*p)) {
                add_path(&mut paths, path, root, &mut incomplete);
            }
        } else {
            // Absence in an incomplete scan is not evidence of creation/deletion.
            paths.extend(checkpoint_paths.iter().cloned());
        }
        if !paths.is_empty() {
            let candidates: Vec<_> = std::mem::take(&mut paths).into_iter().collect();
            let others = not_own(&candidates);
            paths.extend(candidates.into_iter().filter(|path| !others.contains(path)));
        }
        if paths.len() > MAX_REPORTED_PATHS {
            incomplete = Some("The recorded file list reached its reporting limit.");
        }
        let paths: Vec<_> = paths.into_iter().take(MAX_REPORTED_PATHS).collect();
        let versions: BTreeMap<_, _> = versions.iter().map(|v| (Path::new(&v.path), v)).collect();
        let started = Instant::now();
        let line_counts = paths
            .iter()
            .take_while(|_| started.elapsed() < DIFF_BUDGET)
            .filter_map(|path| {
                let absolute = root.join(path);
                let before = self.files.get(&absolute);
                let after = next.files.get(&absolute);
                if let Some(version) = versions.get(Path::new(path)) {
                    // The first checkpoint may follow an external write. Its current bytes may
                    // also postdate settlement. Neither is a substitute for the scan boundary.
                    if !matches_boundary(before, version.before.as_deref(), complete)
                        || !matches_boundary(after, version.after.as_deref(), complete)
                    {
                        return Some(json!({
                            "path":path,"overlap":"Checkpoint differs from turn boundaries"
                        }));
                    }
                    return counts(
                        path,
                        version.before.as_deref().unwrap_or_default(),
                        version.after.as_deref().unwrap_or_default(),
                    );
                }
                if !complete && (before.is_none() || after.is_none()) {
                    return None;
                }
                let old = match before {
                    Some(file) => file.content.as_deref()?,
                    None => &[],
                };
                let new = match after {
                    Some(file) => file.content.as_deref()?,
                    None => &[],
                };
                counts(path, old, new)
            })
            .collect();
        FileChanges {
            paths,
            line_counts,
            incomplete,
        }
    }
}

fn matches_boundary(file: Option<&Tracked>, bytes: Option<&[u8]>, complete: bool) -> bool {
    match (file, bytes) {
        (Some(file), Some(bytes)) => file.fingerprint.0 == <[u8; 32]>::from(Sha256::digest(bytes)),
        (Some(_), None) => false,
        (None, _) => !complete || bytes.is_none(),
    }
}

fn counts(path: &str, old: &[u8], new: &[u8]) -> Option<Value> {
    let text = |s: &&str| !s.contains('\0');
    let (Some(before), Some(after)) = (
        std::str::from_utf8(old).ok().filter(text),
        std::str::from_utf8(new).ok().filter(text),
    ) else {
        return Some(json!({"path":path,"binary":true}));
    };
    // Bound the diff's per-line allocations even for newline-dense generated files.
    if before.lines().count() + after.lines().count() > 100_000 {
        return None;
    }
    let (added, removed) = crate::tools::edit::line_counts(before, after);
    Some(json!({"path":path,"added":added,"removed":removed}))
}

fn add_path(
    paths: &mut BTreeSet<String>,
    path: &Path,
    root: &Path,
    incomplete: &mut Option<&'static str>,
) {
    if let Some(path) = path.strip_prefix(root).unwrap_or(path).to_str() {
        paths.insert(path.to_owned());
    } else {
        *incomplete = Some("A changed filename could not be represented as text.");
    }
}

fn over_budget() -> io::Error {
    io::Error::other("not a regular file or scan byte budget exceeded")
}

/// The fingerprint of `path`, from `earlier` when the file is unchanged since that scan.
/// Either way the file's length is charged to `remaining`, so a scan covers the same files
/// whether or not it had an earlier one to draw on.
fn track(
    path: &Path,
    earlier: Option<&Tracked>,
    scan_started: SystemTime,
    remaining: &mut u64,
    cache: &mut u64,
) -> io::Result<Tracked> {
    if let Some(Tracked {
        fingerprint: (hash, _),
        stamp: Some(stamp),
        content,
    }) = earlier
        // Asked of the file itself: a directory listing can lag behind a file still open.
        && let Ok(meta) = fs::symlink_metadata(path)
        && meta.is_file()
        && Stamp::of(&meta).is_ok_and(|current| current == *stamp)
    {
        if meta.len() > *remaining {
            return Err(over_budget());
        }
        *remaining -= meta.len();
        let mode = crate::platform::fs::mode(&meta) & 0o7777;
        return Ok(Tracked {
            fingerprint: (*hash, mode),
            content: content
                .as_ref()
                .filter(|_| meta.len() <= *cache)
                .map(|bytes| {
                    *cache -= meta.len();
                    bytes.clone()
                }),
            stamp: Some(stamp.clone()),
        });
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    let before = file.metadata()?;
    if !before.is_file() || before.len() > *remaining {
        return Err(over_budget());
    }
    let mut hash = Sha256::new();
    let mut reader = (&file).take(before.len().saturating_add(1));
    let mut content = None;
    let read = if before.len() <= CACHE_FILE_BYTES.min(*cache) {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).map(|n| {
            hash.update(&bytes);
            *cache = cache.saturating_sub(n as u64);
            content = Some(Arc::from(bytes));
            n as u64
        })
    } else {
        io::copy(
            &mut reader,
            &mut dial_core::runtime::fingerprint::Sha256Writer(&mut hash),
        )
    };
    // Charge failed/unstable reads too, not only successful fingerprints.
    *remaining = remaining.saturating_sub(read.as_ref().copied().unwrap_or(before.len()));
    let after = file.metadata()?;
    if read? != before.len()
        || before.modified()? != after.modified()?
        || before.len() != after.len()
    {
        return Err(io::Error::other("file changed during scan"));
    }
    let mode = crate::platform::fs::mode(&after) & 0o7777;
    Ok(Tracked {
        fingerprint: (hash.finalize().into(), mode),
        content,
        stamp: Stamp::of(&after)
            .ok()
            .filter(|stamp| stamp.settled(scan_started)),
    })
}

#[cfg(test)]
mod tests;
