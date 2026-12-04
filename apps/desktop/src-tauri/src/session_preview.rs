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
use std::sync::Arc;

const MAX_FILE_BYTES: usize = 128 * 1024;
const MAX_MESSAGE_BYTES: usize = 120 * 1024; // Leave room for the file envelope.
const MAX_ROWS: usize = 80;
const MAX_WARM: usize = 12;
/// Kept copies per project; the least recently written go first.
const MAX_FILES: usize = 200;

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
    dir: Option<PathBuf>,
    warm: VecDeque<Shown>,
    shown: Option<Shown>,
}

impl Previews {
    pub fn new(app_dir: Option<PathBuf>) -> Self {
        Self {
            dir: app_dir.map(|dir| dir.join("session-previews")),
            ..Self::default()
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
                self.update(root, &id, &messages);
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

    /// The engine read session `id`: keep the copy and show it if that session is being opened.
    pub fn update(&mut self, root: &str, id: &str, messages: &[Value]) {
        if crate::model::has_compaction_truncation(messages) {
            return;
        }
        let messages = recent_messages(messages);
        self.save(root, id, &messages);
        let model = Arc::new(preview_model(&messages));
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
        for id in ids {
            if let Some(file) = self.file(root, id) {
                let _ = fs::remove_file(file);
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
            self.dir
                .as_ref()?
                .join(format!("{:016x}", fnv1a(root.as_bytes())))
                .join(format!("{id}.json")),
        )
    }

    fn load(&self, root: &str, id: &str) -> Option<Vec<Value>> {
        let mut bytes = Vec::new();
        fs::File::open(self.file(root, id)?)
            .ok()?
            .take(MAX_FILE_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        if bytes.len() > MAX_FILE_BYTES {
            return None;
        }
        #[derive(serde::Deserialize)]
        struct Saved {
            root: String,
            session_id: String,
            messages: Vec<Value>,
        }
        let saved: Saved = serde_json::from_slice(&bytes).ok()?;
        // A different project folder with the same hash must not show another project's session.
        (saved.root == root && saved.session_id == id)
            .then_some(saved.messages)
            .filter(|messages| !crate::model::has_compaction_truncation(messages))
    }

    fn save(&self, root: &str, id: &str, messages: &[&Value]) {
        let Some(file) = self.file(root, id) else {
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
        if bytes.len() > MAX_FILE_BYTES {
            let _ = fs::remove_file(&file);
            return;
        }
        let Some(dir) = file.parent() else { return };
        if create_private_dir(dir).is_err() {
            return;
        }
        let tmp = file.with_extension("tmp");
        if write_private(&tmp, &bytes).is_ok() && fs::rename(&tmp, &file).is_err() {
            let _ = fs::remove_file(&tmp);
        }
        prune(dir);
    }
}

/// Select recent records without serializing an unbounded tool result or the whole chat.
fn recent_messages(messages: &[Value]) -> Vec<&Value> {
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

fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)?.write_all(bytes)
}

#[cfg(test)]
mod tests;
