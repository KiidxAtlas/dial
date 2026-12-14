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
    journal_modified: Option<SystemTime>,
    /// The unfinished last line, held until its newline is written.
    partial: Vec<u8>,
    /// The partial line grew past [`MAX_LINE`]; drop the rest of it.
    overlong: bool,
    progress: JournalProgress,
    latest: JournalFacts,
    quiet_since: Option<Instant>,
}

/// A single read backs both the decision and the facts shown to the user.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct JournalFacts {
    pub lines: Option<u64>,
    modified: Option<SystemTime>,
    /// Monotonic deadline anchor paired with its display timestamp.
    pub activity: Option<(Instant, SystemTime)>,
    /// Bytes in the journal and its sidecar together: grows with every write.
    pub written: u64,
    pub snapshot: Snapshot,
    pub partial: bool,
}
/// Evidence for one observation, before idle timers and launch bookkeeping. None
/// means no new evidence; in particular, it is not a successful turn.
pub(super) struct Observation {
    pub turn: Option<String>,
    pub state: &'static str,
    pub detail: Option<String>,
}

impl JournalFacts {
    /// A turn being open is not by itself evidence of ongoing work. A live
    /// tool, background wait or current, session-scoped sample is.
    pub(super) fn active(&self, tab: &super::Tab, now: Instant) -> bool {
        let conversation = &tab.model.conversation;
        matches!(
            tab.model.connection(),
            crate::model::Connection::Live { .. }
        ) && (tab.has_active_work(now)
            || conversation.waiting_for_background()
            || (conversation
                .turn_run_id()
                .is_none_or(|run| self.snapshot.admitted.as_deref() == Some(run))
                && (self.snapshot.children_running
                    || (conversation.turn_running() && self.snapshot.tool_running))))
    }

    pub(super) fn resolve(
        &self,
        tab: Option<&super::Tab>,
        receipt: Option<(String, String)>,
    ) -> Option<Observation> {
        use crate::tabs::ActivityState::*;
        let snapshot = &self.snapshot;
        let activity = tab.map_or(Idle, super::Tab::activity_state);
        let conversation = tab.map(|t| &t.model.conversation);
        let run = conversation.and_then(|c| c.turn_run_id());
        let matched = run.is_some() && run == snapshot.admitted.as_deref();
        let turn = run.map(str::to_owned).or_else(|| snapshot.turn.clone());
        let observed = |state, detail| {
            Some(Observation {
                turn: turn.clone(),
                state,
                detail,
            })
        };
        if let Some(c) = conversation {
            if activity == NeedsApproval
                && let Some(a) = c.pending_approvals().first()
            {
                return observed(
                    "needs_approval",
                    Some(format!(
                        "approval for {}: {}",
                        a.request.tool, a.request.summary
                    )),
                );
            }
            if activity == NeedsAnswer
                && let Some(q) = c.question()
            {
                return observed(
                    "needs_answer",
                    Some(
                        q["questions"][0]["question"]
                            .as_str()
                            .unwrap_or("Waiting for your answer")
                            .to_owned(),
                    ),
                );
            }
        }
        // A queued/new request masks the previous turn even before its admission
        // reaches disk. Only its own synced settlement can supersede a busy snapshot.
        if activity == Queued || (matches!(activity, Running | WaitingForBackground) && !matched) {
            return observed("running", None);
        }
        if self.partial {
            return observed("unknown", None);
        }
        let durable = snapshot
            .outcome
            .clone()
            .filter(|_| matched || run.is_none());
        let live = || {
            let c = conversation?;
            let phase = c.turn_outcome()?;
            let detail = super::final_reply(c.entries());
            super::delegation_outcome(phase, detail.as_deref())
        };
        // A send receipt belongs only to the original dispatch, never to a
        // subsequent admission. An unkeyed old reply cannot settle a keyed run.
        let terminal = durable.or_else(|| {
            if matches!(activity, Running | WaitingForBackground)
                || (snapshot.admitted.is_some() && run.is_none())
            {
                return None;
            }
            receipt
                .filter(|_| snapshot.user_turns <= 1)
                .or_else(|| if activity == Unknown { None } else { live() })
        });
        if let Some((state, detail)) = terminal {
            let state = match state.as_str() {
                "done" if snapshot.children_running => return observed("running", None),
                "done" => "done",
                "failed" => "failed",
                "cancelled" => "cancelled",
                "needs_answer" => "needs_answer",
                _ => return None,
            };
            return observed(state, Some(detail));
        }
        if let Some(question) = &snapshot.progress.pending {
            return observed("needs_answer", Some(question.clone()));
        }
        if activity == Running || tab.is_some_and(|t| self.active(t, Instant::now())) {
            return observed("running", None);
        }
        None
    }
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
    /// A saved admission absent from this journal cannot be ordered by comparing
    /// opaque ids. Require its presence before replacing it with a different head.
    pub(super) fn superseded(&self, session: &str, run: &str) -> bool {
        self.entries
            .get(session)
            .is_some_and(|j| j.progress.superseded(run))
    }

    /// Compare connection-independent ids, not the delivery time of a tab snapshot.
    pub(super) fn current_tab<'a>(&self, tab: &'a super::Tab) -> Option<&'a super::Tab> {
        let session = tab.session()?;
        let stale = tab
            .model
            .conversation
            .turn_run_id()
            .is_some_and(|run| self.superseded(session, run));
        (!stale
            && !tab.opening_session()
            && matches!(
                tab.model.connection(),
                crate::model::Connection::Live { .. }
            ))
        .then_some(tab)
    }
    /// Live evidence may have continued long after the last journal write.
    /// Never inherit that earlier silence when a live observer goes away.
    pub(super) fn detach(&mut self, session: &str) {
        if let Some(entry) = self.entries.get_mut(session) {
            entry.quiet_since = None;
        }
    }

    /// Views, briefings and notices must use the same read as the decision.
    pub(super) fn latest(&self, session: &str) -> JournalFacts {
        self.entries
            .get(session)
            .map(|entry| entry.latest.clone())
            .unwrap_or_default()
    }

    /// A first look at an old file, or a gap in coverage, cannot establish a
    /// stall. Require a full observed quiet window on a readable admitted turn.
    pub(super) fn detached_state(
        &self,
        session: &str,
        now: Instant,
        wall: SystemTime,
    ) -> &'static str {
        let Some(entry) = self.entries.get(session) else {
            return "unknown";
        };
        let facts = &entry.latest;
        let Some((at, written)) = facts.activity else {
            return "unknown";
        };
        if facts.partial || facts.lines == Some(0) || written > wall {
            return "unknown";
        }
        if now.duration_since(at) < super::DELEGATION_STALL
            || wall
                .duration_since(written)
                .is_ok_and(|age| age < super::DELEGATION_STALL)
        {
            return "running";
        }
        if facts.snapshot.tool_running
            || facts.snapshot.children_running
            || facts.snapshot.user_turns == 0
        {
            return "unknown";
        }
        if entry
            .quiet_since
            .is_some_and(|at| now.duration_since(at) >= super::DELEGATION_STALL)
        {
            "idle"
        } else {
            "unknown"
        }
    }

    /// Stat the session's journal and count any lines appended since the last look.
    pub(super) fn observe(&mut self, session: &str) -> JournalFacts {
        self.observe_at(session, Instant::now(), SystemTime::now())
    }

    pub(super) fn observe_at(
        &mut self,
        session: &str,
        now: Instant,
        wall: SystemTime,
    ) -> JournalFacts {
        let mut facts = self.read(session);
        if let Some(entry) = self.entries.get_mut(session) {
            let previous = &entry.latest;
            let unchanged =
                facts.modified == previous.modified && facts.written == previous.written;
            // A growing file is progress even on a coarse filesystem. Do not
            // refresh an unchanged file on every poll, or count a restore
            // with an older mtime as new work.
            facts.activity = if unchanged && previous.activity.is_some() {
                previous.activity
            } else if facts
                .modified
                .is_some_and(|at| at <= wall && at >= UNIX_EPOCH)
                && facts.modified == previous.modified
                && facts.written > previous.written
            {
                Some((now, wall))
            } else {
                facts
                    .modified
                    .filter(|at| *at >= UNIX_EPOCH && *at <= wall)
                    .map(|at| {
                        let age = wall.duration_since(at).unwrap_or_default();
                        (
                            now.checked_sub(age.min(super::DELEGATION_STALL))
                                .unwrap_or(now),
                            at,
                        )
                    })
            };
            if facts.partial || facts.activity.is_none() || facts.lines == Some(0) {
                entry.quiet_since = None;
            } else if !unchanged || entry.quiet_since.is_none() {
                entry.quiet_since = Some(now);
            }
            entry.latest = facts.clone();
        }
        facts
    }

    fn read(&mut self, session: &str) -> JournalFacts {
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
        let modified = meta.modified().ok();
        if len < entry.len || (len == entry.len && modified != entry.journal_modified) {
            // Rewritten in place (compaction, restore): read it again from the start.
            entry.len = 0;
            entry.lines = 0;
            entry.partial.clear();
            entry.overlong = false;
            entry.progress = JournalProgress::default();
        }
        entry.journal_modified = modified;
        if len > entry.len {
            let old = entry.len;
            if let Some((lines, read)) = read_lines(&path, old, len, entry) {
                entry.lines += lines;
                entry.len = old + read;
            }
        }
        // Streamed text and running tool output go to the sidecar first; a write there is
        // activity too.
        let sidecar = match fs::metadata(path.with_extension("streams")) {
            Ok(meta) => Some(meta),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(_) => return JournalFacts::default(),
        };
        let mut snapshot = entry.progress.snapshot();
        // A partial append can be the start of the next turn. Never publish a cached
        // terminal result until the observed journal tail has been consumed.
        let partial = entry.len != len || entry.overlong || !entry.partial.is_empty();
        if partial {
            snapshot.outcome = None;
        }
        JournalFacts {
            lines: Some(entry.lines),
            modified: modified.max(sidecar.as_ref().and_then(|meta| meta.modified().ok())),
            activity: None,
            written: len + sidecar.map_or(0, |meta| meta.len()),
            snapshot,
            partial,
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
        last_activity_at: stream_activity_at
            .max(journal.activity.and_then(|(_, at)| unix_seconds(at))),
        step,
        journal_lines: journal.lines,
        progress,
    }
}
