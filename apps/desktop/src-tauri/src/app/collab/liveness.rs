//! Grounded liveness for delegated sessions: the host measures when a session last did anything,
//! what step it is on and how long its journal is, so Companion reports facts instead of guessing.

use super::progress::{JournalProgress, Snapshot};
use dial_desktop_companion::mind::Liveness;
use std::{
    collections::HashMap,
    fs,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// A journal line longer than this is skipped for progress (it still counts as a line).
const MAX_LINE: usize = 4 * 1024 * 1024;

/// How long to wait before looking again for a journal that was not on disk yet.
const SEARCH_RETRY: Duration = Duration::from_secs(10);

/// Dial's private user directory as the engine resolves it: `DIAL_HOME`, else `HOME/.dial`.
/// A relative `DIAL_HOME` is relative to the engine's working directory, the project root.
pub(super) fn user_dir(home: Option<&Path>, root: &str) -> Option<PathBuf> {
    match std::env::var_os("DIAL_HOME").filter(|value| !value.is_empty()) {
        Some(dir) if Path::new(&dir).is_absolute() => Some(PathBuf::from(dir)),
        Some(dir) => Some(Path::new(root).join(dir)),
        None => home.map(|home| home.join(".dial")),
    }
}

/// Session journals under `<user dir>/projects/<project>/sessions/`, read incrementally.
#[derive(Default)]
pub(super) struct Journals {
    user_dir: Option<PathBuf>,
    /// The project's sessions directory, once any delegated journal was found there.
    sessions_dir: Option<PathBuf>,
    entries: HashMap<String, Journal>,
}

#[derive(Default)]
struct Journal {
    path: Option<PathBuf>,
    searched: Option<Instant>,
    len: u64,
    lines: u64,
    modified: Option<SystemTime>,
    /// The unfinished last line, held until its newline is written.
    partial: Vec<u8>,
    /// The partial line grew past [`MAX_LINE`]; drop the rest of it.
    overlong: bool,
    progress: JournalProgress,
}

/// What one look at a session's journal showed. The modification time and `written` change only
/// when the session writes (to its journal or its `.streams` sidecar), so callers compare them
/// with the last ones they counted.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct JournalFacts {
    pub lines: Option<u64>,
    pub modified: Option<SystemTime>,
    /// Bytes in the journal and its sidecar together: grows with every write.
    pub written: u64,
    pub snapshot: Snapshot,
}

impl Journals {
    pub(super) fn new(user_dir: Option<PathBuf>) -> Self {
        Self {
            user_dir,
            ..Self::default()
        }
    }

    pub(super) fn located(&self) -> bool {
        self.user_dir.is_some()
    }

    /// Stat the session's journal and count any lines appended since the last look.
    pub(super) fn observe(&mut self, session: &str) -> JournalFacts {
        let Some(user_dir) = &self.user_dir else {
            return JournalFacts::default();
        };
        if session.is_empty() {
            return JournalFacts::default();
        }
        let entry = self.entries.entry(session.to_owned()).or_default();
        if entry.path.is_none() {
            if entry.searched.is_some_and(|at| at.elapsed() < SEARCH_RETRY) {
                return JournalFacts::default();
            }
            entry.searched = Some(Instant::now());
            entry.path = find_journal(user_dir, self.sessions_dir.as_deref(), session);
            if let Some(dir) = entry.path.as_deref().and_then(Path::parent) {
                self.sessions_dir = Some(dir.to_owned());
            }
        }
        let Some(path) = entry.path.clone() else {
            return JournalFacts::default();
        };
        let Ok(meta) = fs::metadata(&path) else {
            // Moved or removed: look for it again later.
            *entry = Journal {
                searched: Some(Instant::now()),
                ..Journal::default()
            };
            return JournalFacts::default();
        };
        let len = meta.len();
        if len < entry.len {
            // Rewritten in place (compaction, restore): read it again from the start.
            entry.len = 0;
            entry.lines = 0;
            entry.partial.clear();
            entry.overlong = false;
            entry.progress = JournalProgress::default();
        }
        if len > entry.len {
            let old = entry.len;
            if let Some((lines, read)) = read_lines(&path, old, len, entry) {
                entry.lines += lines;
                entry.len = old + read;
            }
        }
        // Streamed text and running tool output go to the sidecar first; a write there is
        // activity too.
        let sidecar = fs::metadata(path.with_extension("streams")).ok();
        entry.modified = meta
            .modified()
            .ok()
            .max(sidecar.as_ref().and_then(|meta| meta.modified().ok()));
        JournalFacts {
            lines: Some(entry.lines),
            modified: entry.modified,
            written: len + sidecar.map_or(0, |meta| meta.len()),
            snapshot: entry.progress.snapshot(),
        }
    }
}

/// Read `path` between `from` and `to`, feeding each complete line to the journal's progress.
/// Returns the newlines seen and how many bytes were actually read.
fn read_lines(path: &Path, from: u64, to: u64, entry: &mut Journal) -> Option<(u64, u64)> {
    let mut file = fs::File::open(path).ok()?;
    file.seek(SeekFrom::Start(from)).ok()?;
    let mut file = file.take(to - from);
    let mut buffer = vec![0u8; 64 * 1024];
    let (mut lines, mut read) = (0, 0);
    loop {
        match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => {
                read += n as u64;
                let mut rest = &buffer[..n];
                while let Some(at) = rest.iter().position(|byte| *byte == b'\n') {
                    lines += 1;
                    if !entry.overlong {
                        entry.partial.extend_from_slice(&rest[..at]);
                        entry.progress.feed(&entry.partial);
                    }
                    entry.partial.clear();
                    entry.overlong = false;
                    rest = &rest[at + 1..];
                }
                if !entry.overlong {
                    entry.partial.extend_from_slice(rest);
                    if entry.partial.len() > MAX_LINE {
                        entry.partial = Vec::new();
                        entry.overlong = true;
                    }
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
    Some((lines, read))
}

/// Journals are named `<id>.jsonl` or `<timestamp>_<id>.jsonl`. Try the project's known sessions
/// directory first, then every project, since a delegated session may run in a worktree.
fn find_journal(user_dir: &Path, hint: Option<&Path>, session: &str) -> Option<PathBuf> {
    let suffix = format!("_{session}");
    let matches = |path: &Path| {
        path.extension().is_some_and(|ext| ext == "jsonl")
            && path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .is_some_and(|stem| stem == session || stem.ends_with(&suffix))
    };
    let in_dir = |dir: &Path| {
        fs::read_dir(dir)
            .ok()?
            .flatten()
            .map(|entry| entry.path())
            .find(|path| matches(path))
    };
    hint.and_then(in_dir).or_else(|| {
        fs::read_dir(user_dir.join("projects"))
            .ok()?
            .flatten()
            .find_map(|project| in_dir(&project.path().join("sessions")))
    })
}

/// The instant a wall-clock time corresponds to, never later than `now`.
pub(super) fn instant_of(at: SystemTime, now: Instant) -> Instant {
    let ago = SystemTime::now().duration_since(at).unwrap_or_default();
    now.checked_sub(ago).unwrap_or(now)
}

pub(super) fn unix_seconds(at: SystemTime) -> Option<u64> {
    at.duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs())
}

/// Combine what the runner saw on the engine stream and in the live engine state with what the
/// journal shows. A live wait (approval, question) is the current step; otherwise the journal's
/// running tool, then the live activity, then where the journal says the session last was.
pub(super) fn liveness(
    stream_activity_at: Option<u64>,
    live_step: Option<String>,
    waiting: Option<String>,
    journal: JournalFacts,
) -> Liveness {
    let Snapshot {
        step, mut progress, ..
    } = journal.snapshot;
    let running = step
        .as_deref()
        .is_some_and(|step| step.starts_with("running ") || step.starts_with("waiting "));
    let step = match &waiting {
        Some(waiting) => Some(format!("waiting on {waiting}")),
        None if running => step,
        None => live_step.or(step),
    };
    if waiting.is_some() {
        progress.pending = waiting;
    }
    Liveness {
        last_activity_at: stream_activity_at.max(journal.modified.and_then(unix_seconds)),
        step,
        journal_lines: journal.lines,
        progress,
    }
}
