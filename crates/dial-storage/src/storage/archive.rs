//! Read-only views over the user's local history: recent projects, their sessions with idle
//! recaps, and the global prompt history.
//!
//! Sources: session JSONL files under `<user_dir>/projects/*/sessions` (stat-ordered; only the
//! listed files get a bounded head/tail scan, never a full transcript parse) and
//! `<user_dir>/history.db` (deduplicated prompt history plus the idle-recap journal). Both live
//! in the user directory, outside every workspace. Each view returns plain records and a compact
//! text rendering for the transcript and the `archive` tool.
use anyhow::{Context, Result, bail, ensure};
use dial_core::text::message_text as content_text;
use rusqlite::{Connection, params, params_from_iter, types::Value as SqlValue};
use serde::Serialize;
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use crate::platform::fs as platform_fs;
use crate::runtime::clock::format_utc_seconds;

/// Prompt history and recap journal, shared by every project.
pub const HISTORY_DB: &str = "history.db";
/// Header window of a session scan: the header line and the first prompt live here.
const HEAD_BYTES: u64 = 16 * 1024;
/// Tail window of a session scan: the newest title, last message and status live here.
const TAIL_BYTES: u64 = 32 * 1024;
/// Largest listing any view returns.
pub const MAX_LIMIT: usize = 500;
/// Listed id length. Dial session ids are 16 hex characters; 8 stay unique in practice and every
/// view accepts any unique prefix.
const SHORT_ID: usize = 8;
const PROMPT_PREVIEW: usize = 160;
const PROMPT_DETAIL: usize = 600;
const RECAP_PREVIEW: usize = 240;
const TITLE_CHARS: usize = 80;
/// Characters of a failure's error text and of its call's arguments shown in a session view.
const FAILURE_TEXT: usize = 400;
const FAILURE_ARGS: usize = 160;
/// Session files scanned per requested row when listing every project's sessions; empty sessions
/// are skipped, so a few extra are read, but never the whole archive.
const SCAN_FACTOR: usize = 4;

// ---------------------------------------------------------------------------------------------
// history.db
// ---------------------------------------------------------------------------------------------

/// A unique prompt with the provenance of its most recent submission.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HistoryEntry {
    pub id: i64,
    /// Normalized prompt text, unique across the database.
    pub prompt: String,
    /// Unix seconds of the most recent submission.
    pub created_at: i64,
    pub cwd: Option<String>,
    pub session_id: Option<String>,
    /// Submissions of this exact prompt, including the first.
    pub use_count: i64,
}

/// Narrows history reads; `None` matches every prompt.
#[derive(Debug, Clone, Copy, Default)]
pub struct HistoryFilter<'a> {
    pub cwd: Option<&'a str>,
    pub session_id: Option<&'a str>,
}

/// One journaled idle recap.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SessionRecap {
    pub session_id: String,
    pub cwd: String,
    pub recap: String,
    /// Unix seconds.
    pub created_at: i64,
}

/// Narrows recap reads; omitted fields match everything. `Some(empty)` session ids match nothing.
#[derive(Debug, Clone, Default)]
pub struct RecapQuery {
    pub session_ids: Option<Vec<String>>,
    pub cwd: Option<String>,
    pub limit: Option<usize>,
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS history (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    prompt TEXT NOT NULL UNIQUE,
    created_at INTEGER NOT NULL DEFAULT (CAST(strftime('%s','now') AS INTEGER)),
    seq INTEGER NOT NULL DEFAULT 0,
    cwd TEXT,
    session_id TEXT,
    use_count INTEGER NOT NULL DEFAULT 1
);
CREATE INDEX IF NOT EXISTS idx_history_seq ON history(seq DESC);
CREATE VIRTUAL TABLE IF NOT EXISTS history_fts USING fts5(prompt, content='history', content_rowid='id');
CREATE TRIGGER IF NOT EXISTS history_ai AFTER INSERT ON history BEGIN
    INSERT INTO history_fts(rowid, prompt) VALUES (new.id, new.prompt);
END;
CREATE TABLE IF NOT EXISTS session_recaps (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id TEXT NOT NULL,
    cwd TEXT NOT NULL,
    recap TEXT NOT NULL,
    created_at INTEGER NOT NULL DEFAULT (CAST(strftime('%s','now') AS INTEGER))
);
CREATE INDEX IF NOT EXISTS idx_session_recaps_session ON session_recaps(session_id, created_at);
";

/// `?first` binds cwd and `?first+1` the session id; NULL disables that half.
fn filter_clause(first: usize) -> String {
    let session = first + 1;
    format!(
        "(?{first} IS NULL OR cwd = ?{first}) AND (?{session} IS NULL OR session_id = ?{session})"
    )
}

/// Canonical stored form: CRLF/CR folded to LF, trailing whitespace stripped from every line,
/// outer whitespace trimmed. Terminal copies pad lines with spaces, so without this a resubmitted
/// copy of an existing prompt would land as a byte-distinct duplicate.
pub fn normalize_prompt(prompt: &str) -> String {
    let unified = prompt.replace("\r\n", "\n").replace('\r', "\n");
    unified
        .split('\n')
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_owned()
}

/// Lowercase alphanumeric runs, mirroring FTS5's `unicode61` tokenizer.
fn tokenize(query: &str) -> Vec<String> {
    query
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|token| !token.is_empty())
        .take(16)
        .map(|token| token.chars().take(64).collect())
        .collect()
}

fn escape_like(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(c, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Deduplicated prompt history plus the idle-recap journal (`<user_dir>/history.db`).
pub struct PromptHistory {
    conn: Connection,
}

impl PromptHistory {
    pub fn path(user_dir: &Path) -> PathBuf {
        crate::config::paths::history_db_file(user_dir)
    }

    /// Open (creating) the user's history database.
    pub fn open(user_dir: &Path) -> Result<Self> {
        match platform_fs::create_dir_owner_only(fs::DirBuilder::new().recursive(true), user_dir) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
        let meta = fs::symlink_metadata(user_dir)?;
        ensure!(
            meta.is_dir() && !meta.file_type().is_symlink(),
            "history directory must be a regular directory"
        );
        platform_fs::set_owner_only(user_dir)?;
        Self::open_path(&Self::path(user_dir))
    }

    /// Readers never create the database just to look.
    pub fn open_existing(user_dir: &Path) -> Result<Option<Self>> {
        let path = Self::path(user_dir);
        if !path.is_file() {
            return Ok(None);
        }
        Self::open_path(&path).map(Some)
    }

    pub fn open_path(path: &Path) -> Result<Self> {
        let _file = platform_fs::open_owner_only(
            fs::OpenOptions::new().read(true).write(true).create(true),
            path,
        )
        .with_context(|| format!("opening {}", path.display()))?;
        platform_fs::set_owner_only(path)?;
        let conn = Connection::open(path).with_context(|| format!("opening {}", path.display()))?;
        conn.busy_timeout(Duration::from_secs(5))?;
        super::sqlite::check_version(&conn, 1)?;
        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;")?;
        super::sqlite::migrate(&conn, &[SCHEMA])
            .context("creating the prompt history schema (SQLite without FTS5?)")?;
        Ok(Self { conn })
    }

    /// Store a prompt (normalized), replace its provenance with this submission and bump its use
    /// count on resubmission. Returns false for blank prompts.
    pub fn add(&self, prompt: &str, cwd: Option<&str>, session_id: Option<&str>) -> Result<bool> {
        let prompt = normalize_prompt(prompt);
        if prompt.is_empty() {
            return Ok(false);
        }
        self.conn
            .execute(
                "INSERT INTO history (prompt, created_at, seq, cwd, session_id)
                 VALUES (?1, CAST(strftime('%s','now') AS INTEGER),
                         (SELECT COALESCE(MAX(seq), 0) + 1 FROM history), ?2, ?3)
                 ON CONFLICT(prompt) DO UPDATE SET
                     created_at = excluded.created_at,
                     seq = excluded.seq,
                     cwd = excluded.cwd,
                     session_id = excluded.session_id,
                     use_count = history.use_count + 1",
                params![prompt, cwd, session_id.filter(|id| !id.is_empty())],
            )
            .context("recording prompt history")?;
        Ok(true)
    }

    fn rows(&self, sql: &str, values: Vec<SqlValue>) -> Result<Vec<HistoryEntry>> {
        let mut statement = self.conn.prepare(sql)?;
        let rows = statement.query_map(params_from_iter(values), |row| {
            Ok(HistoryEntry {
                id: row.get(0)?,
                prompt: row.get(1)?,
                created_at: row.get(2)?,
                cwd: row.get(3)?,
                session_id: row.get(4)?,
                use_count: row.get(5)?,
            })
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .context("reading prompt history")
    }

    fn filter_values(filter: HistoryFilter<'_>) -> [SqlValue; 2] {
        let text =
            |value: Option<&str>| value.map_or(SqlValue::Null, |v| SqlValue::Text(v.to_owned()));
        [text(filter.cwd), text(filter.session_id)]
    }

    /// Unique prompts, newest submission first.
    pub fn recent(&self, limit: usize, filter: HistoryFilter<'_>) -> Result<Vec<HistoryEntry>> {
        let limit = limit.min(1000);
        if limit == 0 {
            return Ok(Vec::new());
        }
        let mut values: Vec<SqlValue> = Self::filter_values(filter).into();
        values.push(SqlValue::Integer(limit as i64));
        self.rows(
            &format!(
                "SELECT id, prompt, created_at, cwd, session_id, use_count FROM history
                 WHERE {} ORDER BY seq DESC, id DESC LIMIT ?3",
                filter_clause(1)
            ),
            values,
        )
    }

    /// Unique prompts containing every query token (FTS prefix match, then substring fallback
    /// for infix matches such as `mit` in `commit`), newest submission first.
    pub fn search(
        &self,
        query: &str,
        limit: usize,
        filter: HistoryFilter<'_>,
    ) -> Result<Vec<HistoryEntry>> {
        let limit = limit.min(1000);
        let tokens = tokenize(query);
        if limit == 0 || tokens.is_empty() {
            return Ok(Vec::new());
        }
        let fts_query = tokens
            .iter()
            .map(|token| format!("\"{}\"*", token.replace('"', "\"\"")))
            .collect::<Vec<_>>()
            .join(" ");
        let mut values = vec![SqlValue::Text(fts_query)];
        values.extend(Self::filter_values(filter));
        values.push(SqlValue::Integer(limit as i64));
        // A malformed FTS expression falls through to the substring path.
        let fts = self
            .rows(
                "SELECT h.id, h.prompt, h.created_at, h.cwd, h.session_id, h.use_count
                     FROM history_fts f JOIN history h ON h.id = f.rowid
                     WHERE history_fts MATCH ?1 AND (?2 IS NULL OR h.cwd = ?2)
                       AND (?3 IS NULL OR h.session_id = ?3)
                     ORDER BY h.seq DESC, h.id DESC LIMIT ?4",
                values,
            )
            .unwrap_or_default();
        let clauses = (1..=tokens.len())
            .map(|i| format!("prompt LIKE ?{i} ESCAPE '\\'"))
            .collect::<Vec<_>>()
            .join(" AND ");
        let mut values: Vec<SqlValue> = tokens
            .iter()
            .map(|token| SqlValue::Text(format!("%{}%", escape_like(token))))
            .collect();
        values.extend(Self::filter_values(filter));
        values.push(SqlValue::Integer(limit as i64));
        let substring = self.rows(
            &format!(
                "SELECT id, prompt, created_at, cwd, session_id, use_count FROM history
                 WHERE {clauses} AND {} ORDER BY seq DESC, id DESC LIMIT ?{}",
                filter_clause(tokens.len() + 1),
                tokens.len() + 3
            ),
            values,
        )?;
        let order: HashMap<i64, i64> = self.seq_of(fts.iter().chain(&substring).map(|e| e.id))?;
        let mut seen = HashSet::new();
        let mut merged: Vec<HistoryEntry> = fts
            .into_iter()
            .chain(substring)
            .filter(|entry| seen.insert(entry.id))
            .collect();
        merged.sort_by_key(|entry| {
            std::cmp::Reverse((order.get(&entry.id).copied().unwrap_or(0), entry.id))
        });
        merged.truncate(limit);
        Ok(merged)
    }

    fn seq_of(&self, ids: impl Iterator<Item = i64>) -> Result<HashMap<i64, i64>> {
        let mut statement = self
            .conn
            .prepare_cached("SELECT seq FROM history WHERE id = ?1")?;
        let mut out = HashMap::new();
        for id in ids {
            if out.contains_key(&id) {
                continue;
            }
            let seq: i64 = statement.query_row([id], |row| row.get(0))?;
            out.insert(id, seq);
        }
        Ok(out)
    }

    /// Append an idle recap to the session's recap journal.
    pub fn record_recap(&self, session_id: &str, cwd: &str, recap: &str) -> Result<()> {
        ensure!(!session_id.is_empty(), "a recap needs a session id");
        let recap = recap.trim();
        ensure!(!recap.is_empty(), "an empty recap is not journaled");
        self.conn
            .execute(
                "INSERT INTO session_recaps (session_id, cwd, recap) VALUES (?1, ?2, ?3)",
                params![session_id, cwd, recap],
            )
            .context("journaling session recap")?;
        Ok(())
    }

    /// Journaled recaps matching `query`, newest first.
    pub fn recaps(&self, query: &RecapQuery) -> Result<Vec<SessionRecap>> {
        if query.session_ids.as_ref().is_some_and(Vec::is_empty) {
            return Ok(Vec::new());
        }
        let mut clauses = Vec::new();
        let mut values: Vec<SqlValue> = Vec::new();
        if let Some(ids) = &query.session_ids {
            let start = values.len() + 1;
            let marks = (start..start + ids.len())
                .map(|i| format!("?{i}"))
                .collect::<Vec<_>>()
                .join(", ");
            clauses.push(format!("session_id IN ({marks})"));
            values.extend(ids.iter().map(|id| SqlValue::Text(id.clone())));
        }
        if let Some(cwd) = &query.cwd {
            values.push(SqlValue::Text(cwd.clone()));
            clauses.push(format!("cwd = ?{}", values.len()));
        }
        let mut sql = "SELECT session_id, cwd, recap, created_at FROM session_recaps".to_owned();
        if !clauses.is_empty() {
            sql.push_str(&format!(" WHERE {}", clauses.join(" AND ")));
        }
        sql.push_str(" ORDER BY created_at DESC, id DESC");
        if let Some(limit) = query.limit {
            values.push(SqlValue::Integer(limit.min(1000) as i64));
            sql.push_str(&format!(" LIMIT ?{}", values.len()));
        }
        let mut statement = self.conn.prepare(&sql)?;
        let rows = statement.query_map(params_from_iter(values), |row| {
            Ok(SessionRecap {
                session_id: row.get(0)?,
                cwd: row.get(1)?,
                recap: row.get(2)?,
                created_at: row.get(3)?,
            })
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .context("reading the recap journal")
    }
}

/// Record one submitted prompt. Failures never block a submission; callers report or ignore them.
pub fn record_prompt(
    user_dir: &Path,
    cwd: &Path,
    session_id: Option<&str>,
    prompt: &str,
) -> Result<()> {
    if normalize_prompt(prompt).is_empty() {
        return Ok(());
    }
    let cwd = cwd.display().to_string();
    PromptHistory::open(user_dir)?.add(prompt, Some(&cwd), session_id)?;
    Ok(())
}

/// Searches prompt history: `(query, limit)` to matching prompts.
pub type HistoryProvider = Arc<dyn Fn(&str, usize) -> Vec<String> + Send + Sync>;

/// Provider for the composer's Ctrl+R search over every project's prompts: an empty query lists
/// the newest prompts. The connection stays open; each call is one indexed query.
pub fn history_provider(user_dir: &Path) -> Option<HistoryProvider> {
    let history = Mutex::new(PromptHistory::open(user_dir).ok()?);
    Some(Arc::new(move |query: &str, limit: usize| {
        let history = history.lock().unwrap_or_else(|e| e.into_inner());
        let entries = if query.trim().is_empty() {
            history.recent(limit, HistoryFilter::default())
        } else {
            history.search(query, limit, HistoryFilter::default())
        };
        entries
            .unwrap_or_default()
            .into_iter()
            .map(|entry| entry.prompt)
            .collect()
    }))
}

// ---------------------------------------------------------------------------------------------
// Bounded session scans
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    /// The last message is an assistant reply without pending tool calls.
    Complete,
    /// The last message is a tool call or result that never got a reply.
    Interrupted,
    /// The last message is a user prompt still awaiting a reply.
    Pending,
    Unknown,
}

impl SessionStatus {
    fn label(self) -> &'static str {
        match self {
            Self::Complete => "complete",
            Self::Interrupted => "interrupted",
            Self::Pending => "pending",
            Self::Unknown => "unknown",
        }
    }
}

/// A listed session. Times are ISO-8601 (UTC).
#[derive(Debug, Clone, Serialize)]
pub struct ArchiveSession {
    pub id: String,
    /// Session JSONL file.
    pub file: PathBuf,
    /// Working directory the session ran in.
    pub project: String,
    /// Title, else first prompt, else a timestamp label.
    pub title: String,
    pub created: String,
    pub modified: String,
    /// Messages seen by the bounded scan.
    pub messages: usize,
    /// False when the file is larger than the scan windows; `messages` is then a lower bound.
    pub messages_exact: bool,
    pub status: SessionStatus,
    /// Newest journaled idle recap.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recap: Option<String>,
    #[serde(skip)]
    modified_secs: i64,
    #[serde(skip)]
    parent: Option<String>,
}

/// A project with its newest session.
#[derive(Debug, Clone, Serialize)]
pub struct ArchiveProject {
    /// Working directory; pass it as `project` to scope other views.
    pub path: String,
    /// Session files in the project, empty ones included.
    pub sessions: usize,
    pub last_active: String,
    pub latest: ArchiveSession,
}

/// A unique prompt with its latest submission's provenance.
#[derive(Debug, Clone, Serialize)]
pub struct ArchivePrompt {
    pub text: String,
    pub at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    pub uses: i64,
    #[serde(skip)]
    at_secs: i64,
}

/// A journaled idle recap.
#[derive(Debug, Clone, Serialize)]
pub struct ArchiveRecap {
    pub text: String,
    pub at: String,
    pub session: String,
    pub project: String,
    #[serde(skip)]
    at_secs: i64,
}

/// One session with its whole recap journal and its newest prompts.
#[derive(Debug, Clone, Serialize)]
pub struct ArchiveSessionDetail {
    #[serde(flatten)]
    pub session: ArchiveSession,
    /// Session id this one was forked from.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// Oldest first.
    pub recaps: Vec<ArchiveRecap>,
    /// Newest `limit` prompts submitted in this session, oldest first.
    pub prompts: Vec<ArchivePrompt>,
    /// Newest `limit` failed tool calls and failed or interrupted turns, oldest first.
    pub failures: Vec<ArchiveFailure>,
    /// Every failure found in the transcript, including those beyond `limit`.
    pub failures_total: usize,
    pub counts: FailureCounts,
}

#[derive(Debug, Serialize)]
pub struct RecentFailures {
    pub sessions: Vec<FailureSession>,
    pub failures_total: usize,
    pub counts: FailureCounts,
    pub failures: Vec<ProjectFailure>,
}

#[derive(Debug, Serialize)]
pub struct FailureSession {
    pub id: String,
    pub failures_total: usize,
    pub counts: FailureCounts,
}

/// Mutually exclusive transcript outcomes, counted before the display limit.
#[derive(Debug, Default, Clone, Copy, Serialize)]
pub struct FailureCounts {
    pub tool_errors: usize,
    pub blocked_or_aborted: usize,
    pub command_or_check_failures: usize,
    pub turn_outcomes: usize,
}

impl FailureCounts {
    fn total(self) -> usize {
        self.tool_errors
            + self.blocked_or_aborted
            + self.command_or_check_failures
            + self.turn_outcomes
    }

    fn summary(self) -> String {
        format!(
            "{}, {} blocked/aborted, {}, {}",
            count(self.tool_errors, "tool error"),
            self.blocked_or_aborted,
            count(self.command_or_check_failures, "command/check failure"),
            count(self.turn_outcomes, "turn outcome")
        )
    }
}

#[derive(Debug, Serialize)]
pub struct ProjectFailure {
    pub session: String,
    #[serde(flatten)]
    pub failure: ArchiveFailure,
}

/// One failure recorded in a session transcript: a tool call that returned an error (including
/// harness refusals), or a turn that ended failed or interrupted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ArchiveFailure {
    /// The record's timestamp as written (RFC 3339), empty when the record has none.
    pub at: String,
    /// `"tool"` or `"turn"`.
    pub kind: &'static str,
    /// The failed tool, or the turn's outcome (`failed`, `interrupted`, ...).
    pub name: String,
    /// The failed call's arguments, clipped; absent for turns.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub arguments: Option<String>,
    /// The error text on one line, with harness recovery notices removed.
    pub text: String,
}

/// Records plus their text rendering.
#[derive(Debug, Clone, Serialize)]
pub struct View<T> {
    pub text: String,
    pub records: T,
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// `<ts>_<id>.jsonl` -> `<id>`.
fn file_id(name: &str) -> Option<&str> {
    let stem = name.strip_suffix(".jsonl")?;
    let (_, id) = stem.split_once('_')?;
    valid_id(id).then_some(id)
}

struct SessionFile {
    path: PathBuf,
    modified: i64,
}

/// Session files of one sessions directory with their modification times (stat only).
fn session_files(dir: &Path) -> Vec<SessionFile> {
    let Ok(read) = fs::read_dir(dir) else {
        return Vec::new();
    };
    read.filter_map(|entry| entry.ok())
        .filter(|entry| entry.file_type().is_ok_and(|t| t.is_file()))
        .filter(|entry| entry.file_name().to_str().and_then(file_id).is_some())
        .filter_map(|entry| {
            let modified = entry.metadata().ok()?.modified().ok()?;
            Some(SessionFile {
                path: entry.path(),
                modified: unix_secs(modified),
            })
        })
        .collect()
}

fn unix_secs(time: SystemTime) -> i64 {
    time.duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Parse the complete JSON lines of `bytes`. `drop_head`/`drop_tail` discard a leading/trailing
/// fragment cut by a scan window.
fn lines(bytes: &[u8], drop_head: bool, drop_tail: bool) -> Vec<Value> {
    let mut slice = bytes;
    if drop_head {
        match slice.iter().position(|&b| b == b'\n') {
            Some(at) => slice = &slice[at + 1..],
            None => return Vec::new(),
        }
    }
    if drop_tail {
        match slice.iter().rposition(|&b| b == b'\n') {
            Some(at) => slice = &slice[..at],
            None => return Vec::new(),
        }
    }
    slice
        .split(|&b| b == b'\n')
        .filter(|line| !line.iter().all(u8::is_ascii_whitespace))
        .filter_map(|line| serde_json::from_slice(line).ok())
        .collect()
}

/// Error text without Dial's recovery notices and retry hints, which repeat on every failure and
/// hide the cause.
fn failure_text(text: &str) -> String {
    let mut kept = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("<dial-notice") {
        kept.push_str(&rest[..start]);
        match rest[start..].find("</dial-notice>") {
            Some(end) => rest = &rest[start + end + "</dial-notice>".len()..],
            None => {
                rest = "";
            }
        }
    }
    kept.push_str(rest);
    let kept: Vec<&str> = kept
        .lines()
        .filter(|line| {
            let line = line.trim_start();
            !line.starts_with("Retry barrier:")
                && !line.starts_with("Recovery checkpoint:")
                && !line.starts_with("[Complete tool evidence")
        })
        .collect();
    let text = kept.join("\n");
    clip(&one_line(&super::redact::redact_text(&text)), FAILURE_TEXT)
}

// Only surface bounded controller metadata. Older journals have no class;
// never infer it from a tool's diagnostic or from the command it echoed.
fn tool_failure_text(message: &Value) -> String {
    let mut text = failure_text(&content_text(message));
    let class = message["dial_evidence"]["error_class"]
        .as_str()
        .filter(|name| {
            !name.is_empty()
                && name.len() <= 32
                && name.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
        });
    for label in [
        class.filter(|name| *name != "effects_unknown" || message["dial_effects"] != "unknown"),
        (message["dial_effects"] == "unknown").then_some("effects_unknown"),
        message["dial_execution_status"]
            .as_str()
            .filter(|s| matches!(*s, "blocked" | "timeout" | "skipped" | "aborted")),
        message["dial_result_origin"]["kind"]
            .as_str()
            .filter(|s| matches!(*s, "retry_barrier" | "duplicate")),
    ]
    .into_iter()
    .flatten()
    {
        text.insert_str(0, &format!("[{label}] "));
    }
    text
}

/// Whether a transcript line can hold a failure or the tool call a failure refers to; lets the
/// scan skip parsing the bulk of a large transcript.
fn may_hold_failure(line: &[u8]) -> bool {
    let has = |needle: &[u8]| line.windows(needle.len()).any(|window| window == needle);
    has(b"\"tool_calls\"")
        || has(b"\"is_error\"")
        || has(b"\"tool_call_id\"")
        || has(b"\"completion\"")
}

/// Failed tool results and failed or interrupted turns in a session transcript, streamed one line
/// at a time so a transcript of any size is covered. Returns the newest `limit`, oldest first, and
/// the total found.
fn scan_failures(
    reader: impl BufRead,
    limit: usize,
) -> std::io::Result<(Vec<ArchiveFailure>, FailureCounts)> {
    scan_failures_with_arguments(reader, limit, true)
}

fn scan_failures_with_arguments(
    reader: impl BufRead,
    limit: usize,
    include_arguments: bool,
) -> std::io::Result<(Vec<ArchiveFailure>, FailureCounts)> {
    let mut calls: HashMap<String, (String, Option<String>)> = HashMap::new();
    let mut found = std::collections::VecDeque::with_capacity(limit);
    let mut counts = FailureCounts::default();
    let mut push = |failure: ArchiveFailure| {
        if found.len() == limit {
            found.pop_front();
        }
        found.push_back(failure);
    };
    for line in reader.split(b'\n') {
        let line = line?;
        if !may_hold_failure(&line) {
            continue;
        }
        let Ok(record) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        let at = record["ts"].as_str().unwrap_or_default().to_owned();
        match record["type"].as_str() {
            Some("message") => {
                let message = &record["message"];
                for call in message["tool_calls"].as_array().into_iter().flatten() {
                    let (Some(id), Some(name)) =
                        (call["id"].as_str(), call["function"]["name"].as_str())
                    else {
                        continue;
                    };
                    let arguments = include_arguments.then(|| {
                        let arguments = match &call["function"]["arguments"] {
                            Value::String(text) => text.clone(),
                            other => other.to_string(),
                        };
                        clip(&one_line(&arguments), FAILURE_ARGS)
                    });
                    calls.insert(id.to_owned(), (name.to_owned(), arguments));
                }
                if message["role"] == "tool" {
                    let call = message["tool_call_id"]
                        .as_str()
                        .and_then(|id| calls.remove(id));
                    if message["is_error"] == true {
                        match (
                            message["dial_execution_status"].as_str(),
                            message["dial_evidence"]["error_class"].as_str(),
                        ) {
                            (Some("blocked" | "skipped" | "aborted"), _) => {
                                counts.blocked_or_aborted += 1
                            }
                            (_, Some("check_failed" | "nonzero_exit")) => {
                                counts.command_or_check_failures += 1
                            }
                            _ => counts.tool_errors += 1,
                        }
                        let (name, arguments) = call.unwrap_or_else(|| ("tool".to_owned(), None));
                        push(ArchiveFailure {
                            at,
                            kind: "tool",
                            name,
                            arguments,
                            text: tool_failure_text(message),
                        });
                    }
                }
            }
            Some("runtime") if record["node"]["kind"] == "completion" => {
                let data = &record["node"]["result"]["data"];
                let outcome = data["evidence"]["execution_outcome"].as_str();
                let error = data["error"]
                    .as_str()
                    .filter(|error| !error.trim().is_empty());
                if error.is_none() && matches!(outcome, None | Some("completed")) {
                    continue;
                }
                let class = data["error_class"].as_str();
                let text = match (error, class) {
                    (Some(error), Some(class)) => format!("{class}: {error}"),
                    (Some(error), None) => error.to_owned(),
                    (None, _) => String::new(),
                };
                counts.turn_outcomes += 1;
                push(ArchiveFailure {
                    at,
                    kind: "turn",
                    name: outcome.unwrap_or("failed").to_owned(),
                    arguments: None,
                    text: failure_text(&text),
                });
            }
            _ => {}
        }
    }
    Ok((found.into(), counts))
}

/// The "Failures" section of a session view.
fn failure_lines(failures: &[ArchiveFailure], counts: FailureCounts) -> Vec<String> {
    let total = counts.total();
    if failures.is_empty() {
        return vec!["No failed tool calls or failed turns recorded.".into()];
    }
    let shown = if total > failures.len() {
        format!("latest {} of {total}", failures.len())
    } else {
        count(total, "failure")
    };
    let mut lines = vec![format!("Failures ({shown}), oldest first:")];
    for failure in failures {
        // RFC 3339 `YYYY-MM-DDTHH:MM:SS...`: the time of day is enough within one session.
        let at = failure.at.get(11..19).unwrap_or(&failure.at);
        let mut line = format!("- {at} {} {}", failure.kind, failure.name);
        if let Some(arguments) = &failure.arguments {
            line.push_str(&format!(" {arguments}"));
        }
        if !failure.text.is_empty() {
            line.push_str(&format!(" -> {}", failure.text));
        }
        lines.push(line);
    }
    lines.push(counts.summary());
    lines
}

/// Whether the final record of `window` is complete JSON. A window that begins inside a record
/// (`line_start` false) cannot prove its last record unless an earlier newline shows where it starts.
fn terminal_record_parses(window: &[u8], line_start: bool) -> bool {
    let body = window.trim_ascii_end();
    let record = match body.iter().rposition(|&b| b == b'\n') {
        Some(at) => &body[at + 1..],
        None if line_start => body,
        None => return false,
    };
    serde_json::from_slice::<Value>(record).is_ok()
}

#[derive(Default)]
struct ScanState {
    id: Option<String>,
    cwd: String,
    started: String,
    parent: Option<String>,
    title: Option<String>,
    first_user: Option<String>,
    messages: usize,
    last_role: Option<String>,
    last_has_calls: bool,
}

impl ScanState {
    fn absorb(&mut self, entries: &[Value], header_window: bool) {
        for value in entries {
            match value.get("type").and_then(Value::as_str) {
                Some("session") if header_window && self.id.is_none() => {
                    self.id = value
                        .get("id")
                        .and_then(Value::as_str)
                        .filter(|id| valid_id(id))
                        .map(str::to_owned);
                    self.cwd = value
                        .get("cwd")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned();
                    self.started = value
                        .get("started")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned();
                    self.parent = value
                        .get("forked_from")
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                }
                Some("message") => {
                    let Some(message) = value.get("message") else {
                        continue;
                    };
                    let role = message.get("role").and_then(Value::as_str).unwrap_or("");
                    if role.is_empty() || role == "dial_state" {
                        continue;
                    }
                    self.messages += 1;
                    if role == "user"
                        && self.first_user.is_none()
                        && message["dial_transient"] != true
                    {
                        let text = one_line(&content_text(message));
                        if !text.is_empty() {
                            self.first_user = Some(text);
                        }
                    }
                    self.last_role = Some(role.to_owned());
                    self.last_has_calls = message
                        .get("tool_calls")
                        .and_then(Value::as_array)
                        .is_some_and(|calls| !calls.is_empty());
                }
                Some("meta") if value.get("kind").and_then(Value::as_str) == Some("title") => {
                    if let Some(title) = value.get("title").and_then(Value::as_str) {
                        self.title = Some(title.to_owned());
                    }
                }
                _ => {}
            }
        }
    }
}

/// Scan one session file reading at most [`HEAD_BYTES`] + [`TAIL_BYTES`].
fn scan_session(path: &Path) -> Option<ArchiveSession> {
    let file =
        platform_fs::open_nofollow_nonblocking(fs::OpenOptions::new().read(true), path).ok()?;
    scan_session_file(path, file)
}

fn scan_session_file(path: &Path, mut file: File) -> Option<ArchiveSession> {
    let meta = file.metadata().ok()?;
    if !meta.is_file() {
        return None;
    }
    let size = meta.len();
    let modified = meta.modified().map(unix_secs).unwrap_or(0);
    let mut state = ScanState::default();
    let exact = size <= HEAD_BYTES + TAIL_BYTES;
    let terminal_observed = if exact {
        let mut bytes = Vec::with_capacity(size as usize);
        (&mut file).take(size).read_to_end(&mut bytes).ok()?;
        state.absorb(&lines(&bytes, false, false), true);
        terminal_record_parses(&bytes, true)
    } else {
        let mut head = vec![0; HEAD_BYTES as usize];
        file.read_exact(&mut head).ok()?;
        state.absorb(&lines(&head, false, true), true);
        // One byte before the window shows whether the window starts on a line boundary.
        let start = size - TAIL_BYTES;
        file.seek(SeekFrom::Start(start - 1)).ok()?;
        let mut window = Vec::with_capacity(TAIL_BYTES as usize + 1);
        (&mut file)
            .take(TAIL_BYTES + 1)
            .read_to_end(&mut window)
            .ok()?;
        let line_start = window.first() == Some(&b'\n');
        let tail = &window[1..];
        let messages_before = state.messages;
        // The tail window starts mid-file; a partial first line belongs to an unseen record.
        state.absorb(&lines(tail, !line_start, false), false);
        // The last message is known only when this window holds a message and its final record
        // is complete. Otherwise that message may sit in the unseen middle or be cut off.
        state.messages > messages_before && terminal_record_parses(tail, line_start)
    };
    let name_id = path
        .file_name()
        .and_then(|n| n.to_str())
        .and_then(file_id)
        .map(str::to_owned);
    let id = state.id.clone().or(name_id)?;
    let status = match (
        terminal_observed,
        state.last_role.as_deref(),
        state.last_has_calls,
    ) {
        (false, _, _) | (_, None, _) => SessionStatus::Unknown,
        (_, Some("user"), _) => SessionStatus::Pending,
        (_, Some("assistant"), false) => SessionStatus::Complete,
        _ => SessionStatus::Interrupted,
    };
    let title = state
        .title
        .clone()
        .or_else(|| {
            state
                .first_user
                .as_deref()
                .map(|text| clip(text, TITLE_CHARS))
        })
        .unwrap_or_else(|| {
            if state.started.is_empty() {
                "(no messages)".to_owned()
            } else {
                format!("(no messages) {}", state.started)
            }
        });
    let created = if state.started.is_empty() {
        format_utc_seconds(modified)
    } else {
        state.started.clone()
    };
    Some(ArchiveSession {
        id,
        file: path.to_path_buf(),
        project: state.cwd,
        title,
        created,
        modified: format_utc_seconds(modified),
        messages: state.messages,
        messages_exact: exact,
        status,
        recap: None,
        modified_secs: modified,
        parent: state.parent,
    })
}

// ---------------------------------------------------------------------------------------------
// Views
// ---------------------------------------------------------------------------------------------

/// Read-only access to every project's sessions and the global history database.
pub struct Archive {
    user_dir: PathBuf,
    now: i64,
}

impl Archive {
    pub fn new(user_dir: &Path) -> Self {
        Self {
            user_dir: user_dir.to_path_buf(),
            now: unix_secs(SystemTime::now()),
        }
    }

    fn projects_root(&self) -> PathBuf {
        crate::config::paths::projects_dir(&self.user_dir)
    }

    fn history(&self) -> Result<Option<PromptHistory>> {
        PromptHistory::open_existing(&self.user_dir)
    }

    /// Every per-project state directory's sessions directory.
    fn session_dirs(&self) -> Vec<PathBuf> {
        let Ok(read) = fs::read_dir(self.projects_root()) else {
            return Vec::new();
        };
        read.filter_map(|entry| entry.ok())
            .filter(|entry| entry.file_type().is_ok_and(|t| t.is_dir()))
            .map(|entry| entry.path().join("sessions"))
            .filter(|dir| dir.is_dir())
            .collect()
    }

    /// The sessions directory of `project`: the state layout when the directory still exists,
    /// else the directory whose newest session ran there.
    fn project_sessions_dir(&self, project: &Path) -> Option<PathBuf> {
        if let Ok(layout) =
            crate::config::paths::Layout::with_user_dir(project, self.user_dir.clone())
        {
            return Some(layout.sessions_dir());
        }
        let wanted = project.display().to_string();
        self.session_dirs().into_iter().find(|dir| {
            let mut files = session_files(dir);
            files.sort_by_key(|f| std::cmp::Reverse(f.modified));
            files
                .first()
                .and_then(|f| scan_session(&f.path))
                .is_some_and(|s| s.project == wanted)
        })
    }

    fn attach_recaps(&self, sessions: &mut [ArchiveSession]) -> Result<()> {
        let Some(history) = self.history()? else {
            return Ok(());
        };
        let ids = sessions.iter().map(|s| s.id.clone()).collect::<Vec<_>>();
        let mut latest: HashMap<String, String> = HashMap::new();
        for row in history.recaps(&RecapQuery {
            session_ids: Some(ids),
            ..Default::default()
        })? {
            latest.entry(row.session_id).or_insert(row.recap);
        }
        for session in sessions {
            session.recap = latest.get(&session.id).cloned();
        }
        Ok(())
    }

    /// Recent projects, newest activity first.
    pub fn projects(&self, limit: usize) -> Result<View<Vec<ArchiveProject>>> {
        let limit = limit.clamp(1, MAX_LIMIT);
        let mut candidates: Vec<(usize, SessionFile)> = self
            .session_dirs()
            .iter()
            .filter_map(|dir| {
                let files = session_files(dir);
                let count = files.len();
                files
                    .into_iter()
                    .max_by_key(|f| f.modified)
                    .map(|newest| (count, newest))
            })
            .collect();
        candidates.sort_by_key(|(_, newest)| std::cmp::Reverse(newest.modified));
        let mut records = Vec::new();
        for (count, newest) in candidates {
            if records.len() >= limit {
                break;
            }
            let Some(latest) = scan_session(&newest.path) else {
                continue;
            };
            records.push(ArchiveProject {
                path: latest.project.clone(),
                sessions: count,
                last_active: latest.modified.clone(),
                latest,
            });
        }
        let mut latest: Vec<ArchiveSession> = records.iter().map(|p| p.latest.clone()).collect();
        self.attach_recaps(&mut latest)?;
        for (project, session) in records.iter_mut().zip(latest) {
            project.latest = session;
        }
        if records.is_empty() {
            return Ok(View {
                text: "No projects with sessions yet.".into(),
                records,
            });
        }
        let mut lines = vec!["Recent projects, newest first:".to_owned()];
        for project in &records {
            lines.push(format!(
                "- {} · {} · active {}",
                shorten_path(&project.path),
                count(project.sessions, "session"),
                self.ago(project.latest.modified_secs)
            ));
            lines.push(format!(
                "  latest {} · {}",
                short_id(&project.latest.id),
                project.latest.title
            ));
            if let Some(recap) = &project.latest.recap {
                lines.push(format!(
                    "  recap: {}",
                    clip(&one_line(recap), RECAP_PREVIEW)
                ));
            }
        }
        Ok(View {
            text: lines.join("\n"),
            records,
        })
    }

    /// Newest non-empty sessions of one project, or of every project when `project` is `None`.
    pub fn sessions(
        &self,
        project: Option<&Path>,
        limit: usize,
    ) -> Result<View<Vec<ArchiveSession>>> {
        let limit = limit.clamp(1, MAX_LIMIT);
        let mut records = self.recent_sessions(project, limit);
        self.attach_recaps(&mut records)?;
        Ok(self.render_sessions(project, records))
    }

    fn recent_sessions(&self, project: Option<&Path>, limit: usize) -> Vec<ArchiveSession> {
        let mut files: Vec<SessionFile> = match project {
            Some(project) => self
                .project_sessions_dir(project)
                .map(|dir| session_files(&dir))
                .unwrap_or_default(),
            None => self
                .session_dirs()
                .iter()
                .flat_map(|dir| session_files(dir))
                .collect(),
        };
        files.sort_by_key(|f| std::cmp::Reverse(f.modified));
        files
            .iter()
            .take(limit.saturating_mul(SCAN_FACTOR))
            .filter_map(|f| scan_session(&f.path))
            .filter(|s| s.messages > 0)
            .take(limit)
            .collect()
    }

    /// Newest failures from up to ten recent non-empty sessions, without prompts or call arguments.
    pub fn failures(&self, project: Option<&Path>, limit: usize) -> Result<View<RecentFailures>> {
        const SESSION_LIMIT: usize = 10;
        let limit = limit.clamp(1, MAX_LIMIT);
        let mut records = RecentFailures {
            sessions: Vec::new(),
            failures_total: 0,
            counts: FailureCounts::default(),
            failures: Vec::new(),
        };
        for session in self.recent_sessions(project, SESSION_LIMIT) {
            let (failures, counts) = File::open(&session.file)
                .and_then(|file| scan_failures_with_arguments(BufReader::new(file), limit, false))
                .with_context(|| format!("reading failures for session {}", session.id))?;
            records.counts.tool_errors += counts.tool_errors;
            records.counts.blocked_or_aborted += counts.blocked_or_aborted;
            records.counts.command_or_check_failures += counts.command_or_check_failures;
            records.counts.turn_outcomes += counts.turn_outcomes;
            records.failures_total = records.counts.total();
            records.sessions.push(FailureSession {
                id: session.id.clone(),
                failures_total: counts.total(),
                counts,
            });
            records
                .failures
                .extend(failures.into_iter().map(|failure| ProjectFailure {
                    session: session.id.clone(),
                    failure,
                }));
        }
        records
            .failures
            .sort_by(|a, b| b.failure.at.cmp(&a.failure.at));
        records.failures.truncate(limit);
        let mut lines = vec![format!(
            "Failures: showing {} of {} across {} recent sessions (up to {SESSION_LIMIT}), newest first.",
            records.failures.len(),
            records.failures_total,
            records.sessions.len(),
        )];
        lines.push(records.counts.summary());
        for session in &records.sessions {
            lines.push(format!(
                "Session {}: {}",
                session.id,
                session.counts.summary()
            ));
        }
        for row in &records.failures {
            let failure = &row.failure;
            lines.push(format!(
                "- {} session {} {} {} -> {}",
                failure.at, row.session, failure.kind, failure.name, failure.text
            ));
        }
        Ok(View {
            text: lines.join("\n"),
            records,
        })
    }

    /// Read bounded previews in the attached project's storage only. Do not open the user-wide
    /// prompts/recap database or fall back to scanning other projects when this layout is missing.
    pub fn attached_sessions(
        layout: &crate::config::paths::Layout,
        limit: usize,
    ) -> Result<View<Vec<ArchiveSession>>> {
        let archive = Self::new(&layout.user_dir);
        let project = Some(layout.project_root.as_path());
        let dir = layout.sessions_dir();
        let anchor = dir
            .ancestors()
            .last()
            .filter(|p| p.has_root())
            .context("session storage requires an absolute path")?;
        let handle = match platform_fs::open_beneath(anchor, dir.strip_prefix(anchor)?, true) {
            Ok(handle) => handle,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(archive.render_sessions(project, Vec::new()));
            }
            Err(error) => return Err(error).context("opening attached project session directory"),
        };
        let mut candidates = Vec::new();
        for name in platform_fs::read_dir_beneath(&handle)? {
            if name.to_str().and_then(file_id).is_none() {
                continue;
            }
            let path = Path::new(&name);
            if let Ok(file) = platform_fs::open_beneath_handle(&handle, path)
                && let Ok(meta) = file.metadata()
                && meta.is_file()
                && platform_fs::link_count(&file).ok() == Some(1)
                && let Ok(modified) = meta.modified()
            {
                candidates.push((modified, name));
            }
        }
        candidates.sort_unstable_by(|a, b| b.cmp(a));
        let limit = limit.clamp(1, MAX_LIMIT);
        let records = candidates
            .into_iter()
            .take(limit * SCAN_FACTOR)
            .filter_map(|(_, name)| {
                let file = platform_fs::open_beneath_handle(&handle, Path::new(&name)).ok()?;
                (platform_fs::link_count(&file).ok()? == 1).then_some(())?;
                scan_session_file(&dir.join(name), file)
            })
            .filter(|s| s.messages > 0 && Path::new(&s.project) == layout.project_root)
            .take(limit)
            .collect();
        Ok(archive.render_sessions(project, records))
    }

    fn render_sessions(
        &self,
        project: Option<&Path>,
        records: Vec<ArchiveSession>,
    ) -> View<Vec<ArchiveSession>> {
        let scope = scope_label(project);
        if records.is_empty() {
            return View {
                text: format!("No sessions {scope}."),
                records,
            };
        }
        let mut lines = vec![format!("Sessions {scope}, newest first:")];
        for session in &records {
            let mut facts = vec![
                short_id(&session.id).to_owned(),
                self.ago(session.modified_secs),
            ];
            if project.is_none() && !session.project.is_empty() {
                facts.push(shorten_path(&session.project));
            }
            facts.push(message_count(session));
            if session.status != SessionStatus::Complete {
                facts.push(session.status.label().to_owned());
            }
            facts.push(session.title.clone());
            lines.push(format!("- {}", facts.join(" · ")));
            if let Some(recap) = &session.recap {
                lines.push(format!(
                    "  recap: {}",
                    clip(&one_line(recap), RECAP_PREVIEW)
                ));
            }
        }
        View {
            text: lines.join("\n"),
            records,
        }
    }

    /// Resolve a session id prefix, or a `.jsonl` path inside the archive, to its file.
    pub fn resolve_session(&self, id_or_file: &str) -> Result<PathBuf> {
        let input = id_or_file.trim();
        let as_path = Path::new(input);
        if as_path.is_absolute() {
            let canonical =
                fs::canonicalize(as_path).with_context(|| format!("no session file at {input}"))?;
            let root =
                fs::canonicalize(self.projects_root()).context("no archived sessions yet")?;
            ensure!(
                canonical.starts_with(&root)
                    && canonical
                        .file_name()
                        .and_then(|n| n.to_str())
                        .and_then(file_id)
                        .is_some(),
                "{input} is not a session file inside the Dial archive"
            );
            return Ok(canonical);
        }
        ensure!(
            valid_id(input),
            "session ids contain only letters, digits, '-' and '_'; got {input:?}"
        );
        let mut matches: Vec<PathBuf> = self
            .session_dirs()
            .iter()
            .flat_map(|dir| session_files(dir))
            .map(|f| f.path)
            .filter(|path| {
                path.file_name()
                    .and_then(|n| n.to_str())
                    .and_then(file_id)
                    .is_some_and(|id| id.starts_with(input))
            })
            .collect();
        matches.sort();
        match matches.len() {
            0 => bail!(
                "No session id starts with {input:?}. List sessions with action \"sessions\" (project \"*\" spans every project)."
            ),
            1 => Ok(matches.remove(0)),
            n => {
                let ids = matches
                    .iter()
                    .take(5)
                    .filter_map(|p| p.file_name().and_then(|n| n.to_str()).and_then(file_id))
                    .collect::<Vec<_>>()
                    .join(", ");
                bail!("{input:?} matches {n} sessions ({ids}); use a longer prefix.")
            }
        }
    }

    /// One session with every recap and its newest `limit` prompts.
    pub fn session(&self, id_or_file: &str, limit: usize) -> Result<View<ArchiveSessionDetail>> {
        let limit = limit.clamp(1, MAX_LIMIT);
        let file = self.resolve_session(id_or_file)?;
        let session = scan_session(&file).with_context(|| {
            format!(
                "not a readable session file: {}",
                shorten_path(&file.display().to_string())
            )
        })?;
        let (mut recaps, mut prompts) = (Vec::new(), Vec::new());
        if let Some(history) = self.history()? {
            recaps = history
                .recaps(&RecapQuery {
                    session_ids: Some(vec![session.id.clone()]),
                    ..Default::default()
                })?
                .into_iter()
                .map(to_recap)
                .collect();
            recaps.reverse();
            prompts = history
                .recent(
                    limit,
                    HistoryFilter {
                        session_id: Some(&session.id),
                        cwd: None,
                    },
                )?
                .into_iter()
                .map(to_prompt)
                .collect();
            prompts.reverse();
        }
        let mut session = session;
        session.recap = recaps.last().map(|r| r.text.clone());
        let mut facts = vec![
            format!("project {}", shorten_path(&session.project)),
            format!("created {}", session.created),
            format!("active {}", self.ago(session.modified_secs)),
            message_count(&session),
        ];
        facts.push(session.status.label().to_owned());
        let mut lines = vec![
            format!("Session {} · {}", session.id, session.title),
            facts.join(" · "),
            format!("file {}", shorten_path(&session.file.display().to_string())),
        ];
        if let Some(parent) = &session.parent {
            lines.push(format!("forked from {parent}"));
        }
        lines.push(String::new());
        if recaps.is_empty() {
            lines.push("No recaps journaled.".into());
        } else {
            lines.push("Recaps, oldest first:".into());
            for recap in &recaps {
                lines.push(format!(
                    "- {}: {}",
                    self.ago(recap.at_secs),
                    clip(&one_line(&recap.text), RECAP_PREVIEW)
                ));
            }
        }
        if prompts.is_empty() {
            lines.push("No prompts in prompt history.".into());
        } else {
            let more = if prompts.len() == limit {
                format!("latest {limit}, ")
            } else {
                String::new()
            };
            lines.push(format!("Prompts, {more}oldest first:"));
            for prompt in &prompts {
                lines.push(format!(
                    "- {}: {}",
                    self.ago(prompt.at_secs),
                    clip(&one_line(&prompt.text), PROMPT_DETAIL)
                ));
            }
        }
        let (failures, counts) = File::open(&file)
            .and_then(|handle| scan_failures(BufReader::new(handle), limit))
            .with_context(|| {
                format!(
                    "reading failures from {}",
                    shorten_path(&file.display().to_string())
                )
            })?;
        lines.push(String::new());
        lines.extend(failure_lines(&failures, counts));
        let parent = session.parent.clone();
        Ok(View {
            text: lines.join("\n"),
            records: ArchiveSessionDetail {
                session,
                parent,
                recaps,
                prompts,
                failures,
                failures_total: counts.total(),
                counts,
            },
        })
    }

    /// Prompt history of one project or every project, newest first; a query switches to search.
    pub fn prompts(
        &self,
        query: Option<&str>,
        project: Option<&Path>,
        limit: usize,
    ) -> Result<View<Vec<ArchivePrompt>>> {
        let limit = limit.clamp(1, MAX_LIMIT);
        let cwd = project.map(|p| p.display().to_string());
        let filter = HistoryFilter {
            cwd: cwd.as_deref(),
            session_id: None,
        };
        let query = query.map(str::trim).filter(|q| !q.is_empty());
        let records: Vec<ArchivePrompt> = match self.history()? {
            None => Vec::new(),
            Some(history) => match query {
                Some(query) => history.search(query, limit, filter)?,
                None => history.recent(limit, filter)?,
            }
            .into_iter()
            .map(to_prompt)
            .collect(),
        };
        let scope = scope_label(project);
        let subject = match query {
            Some(query) => format!("{scope} matching {query:?}"),
            None => scope,
        };
        if records.is_empty() {
            return Ok(View {
                text: format!("No prompts {subject}."),
                records,
            });
        }
        let mut lines = vec![format!("Prompts {subject}, newest first:")];
        for prompt in &records {
            let mut facts = vec![self.ago(prompt.at_secs)];
            if project.is_none()
                && let Some(project) = &prompt.project
            {
                facts.push(shorten_path(project));
            }
            if let Some(session) = &prompt.session {
                facts.push(short_id(session).to_owned());
            }
            if prompt.uses > 1 {
                facts.push(format!("used {}×", prompt.uses));
            }
            lines.push(format!("- {}", facts.join(" · ")));
            lines.push(format!(
                "  {}",
                clip(&one_line(&prompt.text), PROMPT_PREVIEW)
            ));
        }
        Ok(View {
            text: lines.join("\n"),
            records,
        })
    }

    /// Journaled idle recaps of one project or every project, newest first.
    pub fn recaps(&self, project: Option<&Path>, limit: usize) -> Result<View<Vec<ArchiveRecap>>> {
        let limit = limit.clamp(1, MAX_LIMIT);
        let records: Vec<ArchiveRecap> = match self.history()? {
            None => Vec::new(),
            Some(history) => history
                .recaps(&RecapQuery {
                    session_ids: None,
                    cwd: project.map(|p| p.display().to_string()),
                    limit: Some(limit),
                })?
                .into_iter()
                .map(to_recap)
                .collect(),
        };
        let scope = scope_label(project);
        if records.is_empty() {
            return Ok(View {
                text: format!("No recaps {scope}."),
                records,
            });
        }
        let mut lines = vec![format!("Recaps {scope}, newest first:")];
        for recap in &records {
            let mut facts = vec![self.ago(recap.at_secs)];
            if project.is_none() {
                facts.push(shorten_path(&recap.project));
            }
            facts.push(short_id(&recap.session).to_owned());
            lines.push(format!("- {}", facts.join(" · ")));
            lines.push(format!("  {}", clip(&one_line(&recap.text), RECAP_PREVIEW)));
        }
        Ok(View {
            text: lines.join("\n"),
            records,
        })
    }

    /// Relative age (`5m ago`); sub-minute ages read `just now`.
    fn ago(&self, then: i64) -> String {
        let secs = (self.now - then).max(0);
        match secs {
            0..=59 => "just now".into(),
            60..=3599 => format!("{}m ago", secs / 60),
            3600..=86_399 => format!("{}h ago", secs / 3600),
            _ => format!("{}d ago", secs / 86_400),
        }
    }
}

fn to_prompt(entry: HistoryEntry) -> ArchivePrompt {
    ArchivePrompt {
        at: format_utc_seconds(entry.created_at),
        at_secs: entry.created_at,
        text: entry.prompt,
        project: entry.cwd,
        session: entry.session_id,
        uses: entry.use_count,
    }
}

fn to_recap(row: SessionRecap) -> ArchiveRecap {
    ArchiveRecap {
        at: format_utc_seconds(row.created_at),
        at_secs: row.created_at,
        text: row.recap,
        session: row.session_id,
        project: row.cwd,
    }
}

fn message_count(session: &ArchiveSession) -> String {
    let prefix = if session.messages_exact { "" } else { "≥" };
    format!("{prefix}{}", count(session.messages, "msg"))
}

fn count(n: usize, noun: &str) -> String {
    if n == 1 {
        format!("1 {noun}")
    } else {
        format!("{n} {noun}s")
    }
}

fn short_id(id: &str) -> &str {
    match id.char_indices().nth(SHORT_ID) {
        Some((at, _)) => &id[..at],
        None => id,
    }
}

fn scope_label(project: Option<&Path>) -> String {
    match project {
        Some(project) => format!("in {}", shorten_path(&project.display().to_string())),
        None => "across all projects".into(),
    }
}

fn shorten_path(path: &str) -> String {
    let home = crate::config::paths::home_dir().map(|home| home.to_string_lossy().into_owned());
    match home {
        // Only whole path components: `/Users/al` must not shorten `/Users/alice/x`.
        Some(home)
            if home.len() > 1
                && path.starts_with(&home)
                && path[home.len()..]
                    .chars()
                    .next()
                    .is_none_or(std::path::is_separator) =>
        {
            format!("~{}", &path[home.len()..])
        }
        _ => path.to_owned(),
    }
}

fn one_line(text: &str) -> String {
    dial_core::text::collapse_whitespace(text)
}

fn clip(text: &str, max: usize) -> String {
    dial_core::text::truncate_chars(text, max)
}

/// `~/x` and relative paths resolve like a shell would; the archive matches canonical roots.
pub fn expand_home(path: &str) -> PathBuf {
    let relative = path
        .strip_prefix("~/")
        .or_else(|| cfg!(windows).then(|| path.strip_prefix("~\\")).flatten());
    let expanded = match (relative, crate::config::paths::home_dir()) {
        (Some(rest), Some(home)) => home.join(rest),
        _ if path == "~" => crate::config::paths::home_dir().unwrap_or_default(),
        _ => PathBuf::from(path),
    };
    fs::canonicalize(&expanded).unwrap_or(expanded)
}

#[cfg(test)]
mod tests;
