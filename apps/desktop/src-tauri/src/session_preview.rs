//! Read-only previews of recent messages, independent of the live engine opening a session.
//!
//! Keep a bounded suffix on disk and reuse recently prepared models in memory. The engine's
//! authoritative recovery still replaces the preview, even when the recovered chat is empty.

use crate::engine::Update;
use crate::model::Model;
use dial_client::{Event, Message};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};

const MAX_FILE_BYTES: usize = 128 * 1024;
const MAX_MESSAGE_BYTES: usize = 120 * 1024; // Leave room for the file envelope.
const MAX_ROWS: usize = 80;
const MAX_WARM: usize = 12;
/// Kept copies per project; the least recently written go first.
const MAX_FILES: usize = 200;
/// Bound work even when the app ingests previews faster than the disk can keep up.
const MAX_PENDING: usize = 64;

/// The preview on screen, if any.
pub struct Shown {
    pub root: String,
    pub id: String,
    pub model: Arc<Model>,
}

/// Kept copies and the preview on screen.
#[derive(Default)]
pub struct Previews {
    /// `None` keeps nothing on disk (tests, or no per-user folder).
    disk: Option<DiskWriter>,
    warm: VecDeque<Shown>,
    shown: Option<Shown>,
}

impl Previews {
    pub fn new(app_dir: Option<PathBuf>) -> Self {
        Self {
            disk: app_dir.and_then(|dir| DiskWriter::start(dir.join("session-previews"))),
            ..Self::default()
        }
    }

    /// Drain pending copies/deletions at graceful exit, outside the Desktop state lock.
    pub fn finish(mut self) {
        if let Some(mut disk) = self.disk.take() {
            disk.close();
            if let Some(handle) = disk.handle.take() {
                let _ = handle.join();
            }
        }
    }

    /// A hit needs no separate `session_messages` RPC before resume.
    pub fn begin(&mut self, root: &str, id: &str) -> bool {
        if let Some(index) = self.warm.iter().position(|s| s.root == root && s.id == id) {
            let found = self.warm.remove(index).unwrap();
            self.select(root, id, Arc::clone(&found.model));
            self.warm.push_front(found);
        } else if let Some(messages) = self.load(root, id) {
            let model = Arc::new(preview_model(&recent_messages(&messages)));
            self.select(root, id, Arc::clone(&model));
            self.remember(root, id, model);
        } else {
            self.select(root, id, Arc::new(Model::default()));
        }
        self.shown
            .as_ref()
            .is_some_and(|s| !s.model.conversation.entries().is_empty())
    }

    /// Start previewing `id` for `root`, requesting recent messages from `tab` on a cache miss.
    pub fn begin_for_tab(&mut self, root: &str, tab: &crate::tabs::Tab, id: &str) {
        if !self.begin(root, id)
            && tab.model.session_messages_supported
            && matches!(
                tab.model.connection(),
                crate::model::Connection::Live { .. }
            )
            && let Some(engine) = &tab.engine
        {
            engine.send(crate::engine::Command::SessionMessages(id.to_owned()));
        }
    }

    /// Keep (and show, when it is opening) each saved conversation the project's engines read.
    pub fn ingest_reads(&mut self, root: &str, tabs: &mut crate::tabs::Tabs) {
        for tab in tabs.iter_mut() {
            for (id, messages) in std::mem::take(&mut tab.model.read_sessions) {
                let messages: Vec<_> = messages.iter().collect();
                self.update_recent(root, &id, &messages);
            }
        }
    }

    fn select(&mut self, root: &str, id: &str, model: Arc<Model>) {
        self.shown = Some(Shown {
            root: root.to_owned(),
            id: id.to_owned(),
            model,
        });
    }

    fn remember(&mut self, root: &str, id: &str, model: Arc<Model>) {
        self.warm.retain(|s| s.root != root || s.id != id);
        self.warm.push_front(Shown {
            root: root.to_owned(),
            id: id.to_owned(),
            model,
        });
        self.warm.truncate(MAX_WARM);
    }

    #[cfg(test)]
    pub(crate) fn update(&mut self, root: &str, id: &str, messages: &[Value]) {
        if !crate::model::has_compaction_truncation(messages) {
            self.update_recent(root, id, &recent_messages(messages));
        }
    }

    /// Keep rows already checked and budgeted by the model when it received the engine reply.
    fn update_recent(&mut self, root: &str, id: &str, messages: &[&Value]) {
        self.queue_save(root, id, messages);
        let model = Arc::new(preview_model(messages));
        if self
            .shown
            .as_ref()
            .is_some_and(|s| s.root == root && s.id == id)
        {
            self.select(root, id, Arc::clone(&model));
        }
        self.remember(root, id, model);
    }

    /// The preview for session `id` of `root` while it is being opened; `None` clears any other.
    pub fn shown(&mut self, root: &str, opening: Option<&str>) -> Option<&Shown> {
        if self
            .shown
            .as_ref()
            .is_some_and(|s| s.root != root || Some(s.id.as_str()) != opening)
        {
            self.shown = None;
        }
        self.shown
            .as_ref()
            .filter(|s| !s.model.conversation.entries().is_empty())
    }

    /// Remove the kept copies of sessions deleted permanently.
    pub fn forget(&mut self, root: &str, ids: &[String]) {
        self.warm.retain(|s| s.root != root || !ids.contains(&s.id));
        if let Some(disk) = &self.disk {
            for file in ids.iter().filter_map(|id| self.file(root, id)) {
                disk.enqueue(Job::Remove(file));
            }
        }
        if self
            .shown
            .as_ref()
            .is_some_and(|s| s.root == root && ids.contains(&s.id))
        {
            self.shown = None;
        }
    }

    fn file(&self, root: &str, id: &str) -> Option<PathBuf> {
        let safe = !id.is_empty()
            && id.len() <= 128
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        if !safe {
            return None;
        }
        Some(
            self.disk
                .as_ref()?
                .dir
                .join(format!("{:016x}", fnv1a(root.as_bytes())))
                .join(format!("{id}.json")),
        )
    }

    fn load(&self, root: &str, id: &str) -> Option<Vec<Value>> {
        let file = self.file(root, id)?;
        let mut bytes = Vec::new();
        let queued;
        let bytes = match self.disk.as_ref()?.lookup(&file) {
            Lookup::Queued(contents) => {
                queued = contents;
                &queued[..]
            }
            Lookup::Deleted => return None,
            Lookup::Disk => {
                fs::File::open(file)
                    .ok()?
                    .take(MAX_FILE_BYTES as u64 + 1)
                    .read_to_end(&mut bytes)
                    .ok()?;
                if bytes.len() > MAX_FILE_BYTES {
                    return None;
                }
                &bytes[..]
            }
        };
        #[derive(serde::Deserialize)]
        struct Saved {
            root: String,
            session_id: String,
            messages: Vec<Value>,
        }
        let saved: Saved = serde_json::from_slice(bytes).ok()?;
        // A different project folder with the same hash must not show another project's session.
        (saved.root == root && saved.session_id == id)
            .then_some(saved.messages)
            .filter(|messages| !crate::model::has_compaction_truncation(messages))
    }

    fn queue_save(&self, root: &str, id: &str, messages: &[&Value]) {
        let (Some(disk), Some(file)) = (&self.disk, self.file(root, id)) else {
            return;
        };
        #[derive(serde::Serialize)]
        struct Saved<'a> {
            root: &'a str,
            session_id: &'a str,
            messages: &'a [&'a Value],
        }
        let Ok(bytes) = serde_json::to_vec(&Saved {
            root,
            session_id: id,
            messages,
        }) else {
            return;
        };
        let job = if bytes.len() > MAX_FILE_BYTES {
            Job::Remove(file)
        } else {
            Job::Save(file, bytes.into())
        };
        disk.enqueue(job);
    }
}

#[derive(Clone)]
enum Job {
    Save(PathBuf, Arc<[u8]>),
    Remove(PathBuf),
    Clear(PathBuf),
}

impl Job {
    fn path(&self) -> &Path {
        match self {
            Self::Save(path, _) | Self::Remove(path) | Self::Clear(path) => path,
        }
    }
}

enum Lookup {
    Queued(Arc<[u8]>),
    Deleted,
    Disk,
}

#[derive(Default)]
struct Queue {
    pending: VecDeque<Job>,
    active: Option<Job>,
    closed: bool,
}

#[derive(Default)]
struct Worker {
    queue: Mutex<Queue>,
    wake: Condvar,
}

impl Worker {
    fn run(&self) {
        loop {
            let job = {
                let queue = self.queue.lock().unwrap();
                let mut queue = self
                    .wake
                    .wait_while(queue, |q| !q.closed && q.pending.is_empty())
                    .unwrap();
                let Some(job) = queue.pending.pop_front() else {
                    return;
                };
                queue.active = Some(job.clone());
                job
            };
            // Never hold the queue (or Desktop state) lock across filesystem calls.
            match job {
                Job::Save(file, bytes) => persist(&file, &bytes),
                Job::Remove(file) => {
                    let _ = fs::remove_file(file);
                }
                Job::Clear(dir) => {
                    let _ = fs::remove_dir_all(dir);
                }
            }
            self.queue.lock().unwrap().active = None;
        }
    }
}

struct DiskWriter {
    dir: PathBuf,
    worker: Arc<Worker>,
    handle: Option<JoinHandle<()>>,
}

impl DiskWriter {
    fn start(dir: PathBuf) -> Option<Self> {
        let worker = Arc::new(Worker::default());
        let runner = Arc::clone(&worker);
        let handle = thread::Builder::new()
            .name("session-preview-store".into())
            .spawn(move || runner.run())
            .ok()?;
        Some(Self {
            dir,
            worker,
            handle: Some(handle),
        })
    }

    fn enqueue(&self, job: Job) {
        let mut queue = self.worker.queue.lock().unwrap();
        queue.pending.retain(|older| match (&job, older) {
            (Job::Save(file, _) | Job::Remove(file), Job::Save(old, _)) => file != old,
            (Job::Remove(file), Job::Remove(old)) => file != old,
            _ => true,
        });
        if let Job::Remove(file) = &job
            && queue
                .pending
                .iter()
                .any(|older| matches!(older, Job::Clear(dir) if file.starts_with(dir)))
        {
            return;
        }
        // Keep a Remove even if a later Save is queued: that Save might be dropped on overflow.
        if queue.pending.len() == MAX_PENDING {
            if let Some(oldest_save) = queue
                .pending
                .iter()
                .position(|job| matches!(job, Job::Save(..)))
            {
                queue.pending.remove(oldest_save);
            } else if matches!(job, Job::Save(..)) {
                return;
            } else {
                // Collapse a delete burst into a project cache reset. Only if the queue is
                // full of deletes for other projects do we reset the entire disposable cache.
                // Both run after the in-flight operation and before subsequent saves.
                let project = job.path().parent().expect("a preview file has a parent");
                queue
                    .pending
                    .retain(|older| !older.path().starts_with(project));
                let dir = if queue.pending.len() == MAX_PENDING {
                    queue.pending.clear();
                    self.dir.clone()
                } else {
                    project.to_owned()
                };
                queue.pending.push_back(Job::Clear(dir));
                self.worker.wake.notify_one();
                return;
            }
        }
        queue.pending.push_back(job);
        self.worker.wake.notify_one();
    }

    /// A queued delete is immediately invisible, even while an older save is on disk/in flight.
    fn lookup(&self, file: &Path) -> Lookup {
        let queue = self.worker.queue.lock().unwrap();
        for job in queue.pending.iter().rev().chain(&queue.active) {
            match job {
                Job::Save(path, bytes) if path == file => return Lookup::Queued(Arc::clone(bytes)),
                Job::Remove(path) if path == file => return Lookup::Deleted,
                Job::Clear(dir) if file.starts_with(dir) => return Lookup::Deleted,
                _ => {}
            }
        }
        Lookup::Disk
    }

    fn close(&self) {
        self.worker.queue.lock().unwrap().closed = true;
        self.worker.wake.notify_one();
    }
}

impl Drop for DiskWriter {
    fn drop(&mut self) {
        // Drain the bounded queue without waiting on I/O in Drop.
        self.close();
    }
}

fn persist(file: &Path, bytes: &[u8]) {
    let Some(dir) = file.parent() else { return };
    if create_private_dir(dir).is_err() {
        return;
    }
    let _ = dial_core::platform::atomic::write_durable_owner_only(file, bytes);
    prune(dir);
}

/// Select recent records without serializing an unbounded tool result or the whole chat.
pub(crate) fn recent_messages(messages: &[Value]) -> Vec<&Value> {
    struct Budget(usize);
    impl Write for Budget {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0 = self
                .0
                .checked_sub(bytes.len())
                .ok_or_else(|| io::Error::other("preview budget"))?;
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    let mut rows = Vec::new();
    let mut remaining = MAX_MESSAGE_BYTES;
    for message in messages.iter().rev().take(MAX_ROWS) {
        let Some(limit) = remaining.checked_sub(1) else {
            break;
        };
        let mut budget = Budget(limit);
        if serde_json::to_writer(&mut budget, message).is_ok() {
            remaining = budget.0;
            rows.push(message);
        }
    }
    rows.reverse();
    rows
}

/// A scratch model holding `messages` as a resumed session's replay would.
pub fn preview_model(messages: &[impl std::borrow::Borrow<Value>]) -> Model {
    let mut model = Model::default();
    for message in messages {
        model.apply(Update::Message(Message::Event(Event {
            kind: "replay_message".into(),
            body: json!({ "message": message.borrow() }),
        })));
    }
    model
}

/// What the user typed in saved `messages`, newest first. Mail from workers and other chats is not
/// a prompt.
pub(crate) fn typed_prompts(messages: Option<&Vec<Value>>) -> Vec<String> {
    let model = preview_model(messages.map_or(&[][..], Vec::as_slice));
    let entries = model.conversation.entries().iter().enumerate().rev();
    entries
        .filter(|(index, _)| !model.received_from.contains_key(index))
        .filter_map(|(_, entry)| match entry {
            dial_client::Entry::User(user) if !user.text.trim().is_empty() => {
                Some(user.text.clone())
            }
            _ => None,
        })
        .collect()
}

/// Stable across runs and versions (unlike `DefaultHasher`), so a project keeps its folder.
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, b| {
        (hash ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
    })
}

fn prune(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<_> = entries
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    if files.len() <= MAX_FILES {
        return;
    }
    files.sort();
    for (_, path) in &files[..files.len() - MAX_FILES] {
        let _ = fs::remove_file(path);
    }
}

fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
