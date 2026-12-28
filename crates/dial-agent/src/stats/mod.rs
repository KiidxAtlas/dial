//! Cross-session usage statistics.
//!
//! Two sources feed one private SQLite database at `<user_dir>/stats.sqlite3`:
//!
//! * runtime events from `crate::telemetry` — one row per model request (tokens, cache, cost,
//!   latency, finish reason) and per tool call (latency, error), written by the telemetry thread;
//! * every project's session transcripts (`<user_dir>/projects/*/sessions/*.jsonl`), synced
//!   incrementally by size/mtime for session counts, message counts, activity time and
//!   historical tool-call counts. Message bodies are discarded after counting.
//!
//! Raw request/tool rows are rolled up per hour, project and model (or tool) in the same
//! transaction that records them, so range queries read only the rollups and stay exact.

pub mod local_models;
pub mod requests;
pub mod server;
pub mod turns;
pub mod user_metrics;

pub use crate::storage::retention::now_ms;
pub use turns::{FeedbackRecord, TurnRecord, TurnTotals};

use crate::platform::time::calendar::{civil_from_days, days_from_civil};
use anyhow::{Context, Result, bail};
use rusqlite::{Connection, params};
use serde::Serialize;
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
    time::{Duration, UNIX_EPOCH},
};

const HOUR_MS: i64 = 3_600_000;
const DAY_MS: i64 = 86_400_000;
/// Transcript lines longer than this are skipped while counting (they are tool payloads).
const MAX_LINE: usize = 8 * 1024 * 1024;

pub fn db_path(user_dir: &Path) -> PathBuf {
    crate::config::paths::stats_db_file(user_dir)
}

/// Best-effort catch-up of the transcript index when an interactive session ends, so `sessions`
/// covers sessions that never opened `/stats`. Unchanged files cost one `stat` each.
pub fn sync_after_session(config: &crate::config::Config) {
    if !config.stats.enabled || !config.user_dir.is_absolute() {
        return;
    }
    if let Ok(mut db) = Db::open_default(&config.user_dir) {
        let _ = db.sync_sessions(&config.user_dir);
    }
}

#[derive(Debug, Clone, Default)]
pub struct RequestRecord {
    pub ts_ms: i64,
    pub session: String,
    pub project: String,
    pub model: String,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub reasoning: u64,
    /// The provider reported both input and output counts.
    pub reported: bool,
    pub cost_usd: Option<f64>,
    pub duration_ms: u64,
    pub finish_reason: String,
    pub error: bool,
    pub wire: Option<WireRecord>,
    /// `api`, `local` or `subscription`; `None` when the reply's billing was not known.
    pub billing: Option<String>,
    /// Milliseconds to the first streamed output; `None` when the reply was not streamed.
    pub first_output_ms: Option<u64>,
    /// Reasoning effort the request asked for; `None` when the provider default applied.
    pub effort: Option<String>,
    /// For failed requests, a content-free failure kind (`http_400`, `transport_connection`,
    /// `response.failed:server_error`, ...); `None` on success or for untyped errors.
    pub failure: Option<String>,
}

/// Cache diagnostics for one request: `invalidation` is `none`/`transport_changed` when the
/// prompt extended the previous one, so a low `cache_read` there is provider-side.
#[derive(Debug, Clone, Default)]
pub struct WireRecord {
    /// Final transport, including `http_fallback_*` and `websocket_new`/`websocket_reused`.
    /// `_chained` means a delta over `previous_response_id`; older rows omit socket detail.
    pub transport: String,
    /// `initial`, `none`, `prompt_changed`, `model_changed` or `transport_changed`.
    pub invalidation: String,
    /// Serialized prompt bytes shared with the previous request of the same backend.
    pub common_prompt_bytes: u64,
    pub prompt_bytes: u64,
    /// On `prompt_changed`: the request section (`system`, `tools`, `messages`, ...) where the
    /// prompt first differed from the previous request.
    pub changed_part: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct ToolRecord {
    pub facts: crate::telemetry::ExecutionFacts,
    pub status: Option<crate::tools::ToolStatus>,
    pub ts_ms: i64,
    pub session: String,
    pub project: String,
    pub tool: String,
    pub duration_ms: u64,
    pub error: bool,
    /// Fixed label for why an errored call failed; see [`crate::telemetry::error_class`].
    pub error_class: Option<String>,
}

// ---------------------------------------------------------------- report types

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Totals {
    pub requests: u64,
    pub errors: u64,
    pub reported: u64,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub reasoning: u64,
    /// Sum over priced requests only; see `priced_requests`.
    pub cost_usd: f64,
    pub priced_requests: u64,
    /// Requests billed through a subscription: never priced, so they are not "unknown cost".
    pub subscription_requests: u64,
    pub duration_ms: u64,
    /// `output / (duration / 1000)`: end-to-end, so it includes prompt processing time.
    pub tokens_per_second: Option<f64>,
    /// `cache_read / input * 100` (Dial's input counts include cached prompt tokens).
    pub cache_rate: Option<f64>,
    /// `errors / requests * 100`.
    pub error_rate: Option<f64>,
    pub avg_latency_ms: Option<f64>,
}

impl Totals {
    fn finish(mut self) -> Self {
        let ratio = |num: f64, den: f64| (den > 0.0).then(|| num / den);
        self.tokens_per_second = ratio(self.output as f64, self.duration_ms as f64 / 1000.0);
        self.cache_rate = ratio(self.cache_read as f64 * 100.0, self.input as f64);
        self.error_rate = ratio(self.errors as f64 * 100.0, self.requests as f64);
        // Failed requests add no model time (see `Db::record_request`), so latency averages
        // the requests that answered.
        self.avg_latency_ms = ratio(
            self.duration_ms as f64,
            self.requests.saturating_sub(self.errors) as f64,
        );
        self
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Group {
    pub key: String,
    pub label: String,
    #[serde(flatten)]
    pub totals: Totals,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ToolGroup {
    pub tool: String,
    pub calls: u64,
    pub errors: u64,
    pub duration_ms: u64,
    pub avg_ms: Option<f64>,
    pub error_rate: Option<f64>,
    /// Outcome statuses of this tool's calls (`ok`, `error`, plus control outcomes).
    pub outcomes: Vec<NamedCount>,
    /// Errored calls per error class, most frequent first. Rows recorded before classes existed
    /// are not listed, so the counts can sum to less than the `error` outcome.
    pub error_classes: Vec<NamedCount>,
    /// Breakdown of `error` outcomes only; control outcomes retain their own statuses.
    pub error_breakdown: ToolErrorBreakdown,
    /// Calls whose tool name or arguments the dispatcher repaired before validating them,
    /// whatever their outcome. Calls recorded before this was tracked are not counted.
    pub repaired: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ToolErrorBreakdown {
    pub command_or_check: u64,
    pub execution_failure: u64,
    pub unclassified: u64,
    /// Calls refused before running: arguments that did not fit the schema, or an unknown tool.
    pub bad_args: u64,
}

impl std::fmt::Display for ToolErrorBreakdown {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "command/check findings: {} · execution failures: {} · unclassified errors: {} · bad arguments: {}",
            self.command_or_check, self.execution_failure, self.unclassified, self.bad_args
        )
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Day {
    pub day: String,
    pub start_ms: i64,
    #[serde(flatten)]
    pub totals: Totals,
    pub tool_calls: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct SessionTotals {
    pub sessions: u64,
    pub projects: u64,
    pub user_messages: u64,
    pub assistant_messages: u64,
    pub tool_calls: u64,
    /// Sum of first-to-last entry spans.
    pub active_ms: u64,
    pub avg_session_ms: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NamedCount {
    pub name: String,
    pub count: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Report {
    pub generated_ms: i64,
    pub since_ms: Option<i64>,
    pub overall: Totals,
    pub by_model: Vec<Group>,
    pub by_project: Vec<Group>,
    pub by_tool: Vec<ToolGroup>,
    pub tool_outcomes: Vec<NamedCount>,
    pub turns: TurnTotals,
    pub daily: Vec<Day>,
    pub sessions: SessionTotals,
    /// Tool calls counted from transcripts (includes history from before runtime recording).
    pub transcript_tools: Vec<NamedCount>,
    pub transcript_models: Vec<NamedCount>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct SyncReport {
    pub files: u64,
    pub updated: u64,
    pub removed: u64,
}

/// Decode speed of one model from recorded requests: output tokens per second of whole-request
/// time, including prompt processing (end-to-end), the same measure as `Totals::tokens_per_second`.
/// `None` is unknown; it is never estimated.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct DecodeSpeed {
    /// `None` when the stats database could not be read; `Some(0)` when no request matched.
    pub samples: Option<u64>,
    /// Median of the newest `SAMPLE_LIMIT` successful requests.
    pub median_tok_per_s: Option<f64>,
    /// Median of the newest `TREND_WINDOW` of those samples.
    pub recent_median_tok_per_s: Option<f64>,
    /// Median of the `TREND_WINDOW` samples before those; needs at least three of them.
    pub previous_median_tok_per_s: Option<f64>,
    /// `up` or `down` when recent differs from previous by more than 10%, `flat` otherwise.
    pub trend: Option<&'static str>,
    /// The samples behind the medians, oldest first.
    pub history: Vec<f64>,
}

/// Newest successful requests read per model for speed summaries.
pub const SAMPLE_LIMIT: usize = 40;
const TREND_WINDOW: usize = 20;

fn median(values: &[f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let mid = sorted.len() / 2;
    Some(if sorted.len().is_multiple_of(2) {
        (sorted[mid - 1] + sorted[mid]) / 2.0
    } else {
        sorted[mid]
    })
}

/// Summarizes tokens-per-second samples given oldest first.
pub fn speed_summary(rates: &[f64]) -> DecodeSpeed {
    let n = rates.len();
    let recent = &rates[n.saturating_sub(TREND_WINDOW)..];
    let previous =
        (n > TREND_WINDOW).then(|| &rates[n.saturating_sub(2 * TREND_WINDOW)..n - TREND_WINDOW]);
    let recent_median = median(recent);
    let previous_median = previous.filter(|p| p.len() >= 3).and_then(median);
    let trend = match (recent_median, previous_median) {
        (Some(recent), Some(previous)) if previous > 0.0 => Some(if recent > previous * 1.1 {
            "up"
        } else if recent < previous * 0.9 {
            "down"
        } else {
            "flat"
        }),
        _ => None,
    };
    DecodeSpeed {
        samples: Some(n as u64),
        median_tok_per_s: median(rates),
        recent_median_tok_per_s: recent_median,
        previous_median_tok_per_s: previous_median,
        trend,
        history: rates.to_vec(),
    }
}

/// Recorded use of one model over all time: request totals and decode speed. Both stay empty
/// (unknown) for a model without matching requests; nothing is estimated.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ModelUsage {
    pub totals: Totals,
    pub speed: DecodeSpeed,
    /// When the latest request was recorded, in Unix milliseconds.
    pub last_used_ms: Option<i64>,
}

impl ModelUsage {
    /// Mean recorded cost of a priced request, when any request was priced.
    pub fn avg_cost_usd(&self) -> Option<f64> {
        (self.totals.priced_requests > 0)
            .then(|| self.totals.cost_usd / self.totals.priced_requests as f64)
    }
}

/// Every model's recorded usage, keyed by the model name stats record (the backend's model label).
/// Empty when the stats database is missing or unreadable; the database is opened read-only.
pub fn read_model_usage(user_dir: &Path) -> BTreeMap<String, ModelUsage> {
    Db::open_read_only(&db_path(user_dir))
        .and_then(|db| db.model_usage())
        .unwrap_or_default()
}

const TOTALS_SQL: &str =
    "SUM(requests), SUM(errors), SUM(reported), SUM(input), SUM(output), SUM(cache_read),
    SUM(cache_write), SUM(reasoning), SUM(cost), SUM(priced), SUM(duration_ms), SUM(subscription)";

/// Reads the [`TOTALS_SQL`] columns starting at column `at`.
fn read_totals(r: &rusqlite::Row<'_>, at: usize) -> rusqlite::Result<Totals> {
    let n = |i: usize| -> rusqlite::Result<u64> {
        Ok(r.get::<_, Option<i64>>(at + i)?.unwrap_or(0).max(0) as u64)
    };
    Ok(Totals {
        requests: n(0)?,
        errors: n(1)?,
        reported: n(2)?,
        input: n(3)?,
        output: n(4)?,
        cache_read: n(5)?,
        cache_write: n(6)?,
        reasoning: n(7)?,
        cost_usd: r.get::<_, Option<f64>>(at + 8)?.unwrap_or(0.0),
        priced_requests: n(9)?,
        duration_ms: n(10)?,
        subscription_requests: n(11)?,
        ..Default::default()
    }
    .finish())
}

// ---------------------------------------------------------------- database
// ---------------------------------------------------------------- database

pub struct Db {
    conn: Connection,
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS requests(id INTEGER PRIMARY KEY, ts INTEGER NOT NULL, session TEXT NOT NULL,
  project TEXT NOT NULL, model TEXT NOT NULL, input INTEGER NOT NULL, output INTEGER NOT NULL,
  cache_read INTEGER NOT NULL, cache_write INTEGER NOT NULL, reasoning INTEGER NOT NULL,
  reported INTEGER NOT NULL, cost REAL, duration_ms INTEGER NOT NULL, finish TEXT NOT NULL, error INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS requests_ts ON requests(ts);
CREATE TABLE IF NOT EXISTS tool_calls(id INTEGER PRIMARY KEY, ts INTEGER NOT NULL, session TEXT NOT NULL,
  project TEXT NOT NULL, tool TEXT NOT NULL, duration_ms INTEGER NOT NULL, error INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS tool_outcomes(call_id INTEGER PRIMARY KEY, status TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS tool_facts(call_id INTEGER PRIMARY KEY, facts TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS tool_calls_ts ON tool_calls(ts);
CREATE TABLE IF NOT EXISTS request_hourly(hour INTEGER NOT NULL, project TEXT NOT NULL, model TEXT NOT NULL,
  requests INTEGER NOT NULL, errors INTEGER NOT NULL, reported INTEGER NOT NULL, input INTEGER NOT NULL,
  output INTEGER NOT NULL, cache_read INTEGER NOT NULL, cache_write INTEGER NOT NULL, reasoning INTEGER NOT NULL,
  cost REAL NOT NULL, priced INTEGER NOT NULL, duration_ms INTEGER NOT NULL,
  subscription INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY(hour, project, model)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS tool_hourly(hour INTEGER NOT NULL, project TEXT NOT NULL, tool TEXT NOT NULL,
  calls INTEGER NOT NULL, errors INTEGER NOT NULL, duration_ms INTEGER NOT NULL,
  PRIMARY KEY(hour, project, tool)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS sessions(path TEXT PRIMARY KEY, size INTEGER NOT NULL, mtime INTEGER NOT NULL,
  session TEXT NOT NULL, project TEXT NOT NULL, cwd TEXT NOT NULL, model TEXT NOT NULL,
  started INTEGER NOT NULL, last INTEGER NOT NULL, user_msgs INTEGER NOT NULL,
  assistant_msgs INTEGER NOT NULL, tool_calls INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS sessions_last ON sessions(last);
CREATE TABLE IF NOT EXISTS session_tools(path TEXT NOT NULL, tool TEXT NOT NULL, calls INTEGER NOT NULL,
  PRIMARY KEY(path, tool)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS worker_sessions(session TEXT PRIMARY KEY, agent TEXT NOT NULL, ts INTEGER NOT NULL)
  WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS turns(id INTEGER PRIMARY KEY, ts INTEGER NOT NULL, session TEXT NOT NULL,
  project TEXT NOT NULL, outcome TEXT NOT NULL, steps INTEGER NOT NULL, duration_ms INTEGER NOT NULL,
  interrupted INTEGER NOT NULL, error_class TEXT, changed_files INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS turns_ts ON turns(ts);
CREATE TABLE IF NOT EXISTS turn_feedback(id INTEGER PRIMARY KEY, ts INTEGER NOT NULL, session TEXT NOT NULL,
  project TEXT NOT NULL, kind TEXT NOT NULL, turns INTEGER NOT NULL);
";

/// Columns added after the first release; NULL (or the default) on rows recorded before them.
const ADDED_COLUMNS: [(&str, &str, &str); 11] = [
    ("requests", "transport", "TEXT"),
    ("requests", "invalidation", "TEXT"),
    ("requests", "common_prompt_bytes", "INTEGER"),
    ("requests", "prompt_bytes", "INTEGER"),
    ("requests", "billing", "TEXT"),
    ("requests", "first_output_ms", "INTEGER"),
    ("requests", "effort", "TEXT"),
    ("requests", "changed_part", "TEXT"),
    ("requests", "failure", "TEXT"),
    (
        "request_hourly",
        "subscription",
        "INTEGER NOT NULL DEFAULT 0",
    ),
    ("tool_outcomes", "error_class", "TEXT"),
];

/// Idempotent and safe against a concurrent opener: the write lock is held across check and alter.
fn migrate(conn: &Connection) -> Result<()> {
    conn.execute_batch("BEGIN IMMEDIATE")?;
    let result = (|| {
        let mut existing = HashSet::new();
        for table in ["requests", "request_hourly", "tool_outcomes"] {
            let names = conn
                .prepare(&format!("SELECT name FROM pragma_table_info('{table}')"))?
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            existing.extend(names.into_iter().map(|name| (table, name)));
        }
        for (table, name, kind) in ADDED_COLUMNS {
            if !existing.contains(&(table, name.to_owned())) {
                conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {name} {kind}"))?;
            }
        }
        Ok(())
    })();
    conn.execute_batch(if result.is_ok() { "COMMIT" } else { "ROLLBACK" })?;
    result
}

fn sql_u64(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

impl Db {
    pub fn open(path: &Path) -> Result<Self> {
        let conn = crate::storage::sqlite::open_private_path(path, Duration::from_secs(5))?;
        conn.execute_batch(SCHEMA)
            .context("creating the stats schema")?;
        migrate(&conn).context("migrating the stats schema")?;
        Ok(Self { conn })
    }

    pub fn open_default(user_dir: &Path) -> Result<Self> {
        Self::open(&db_path(user_dir))
    }

    /// Open the ledger and bring its transcript index up to date for an interactive report.
    fn open_synced(user_dir: &Path) -> Result<Self> {
        let mut db = Self::open_default(user_dir)?;
        db.sync_sessions(user_dir)?;
        Ok(db)
    }

    /// Opens an existing database read-only: it is never created, migrated or synced.
    pub fn open_read_only(path: &Path) -> Result<Self> {
        let conn = Connection::open_with_flags(
            path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .with_context(|| format!("opening {}", path.display()))?;
        conn.busy_timeout(Duration::from_secs(1))?;
        Ok(Self { conn })
    }

    /// Every model name with recorded requests.
    pub fn model_names(&self) -> Result<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT DISTINCT model FROM request_hourly ORDER BY model")?;
        Ok(stmt
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// Output tokens per second of the newest successful requests to any of `models`, oldest first.
    /// Failed requests and requests without output or duration are not speed evidence.
    pub fn decode_speed(&self, models: &[&str]) -> Result<DecodeSpeed> {
        if models.is_empty() {
            return Ok(speed_summary(&[]));
        }
        let marks = vec!["?"; models.len()].join(",");
        let sql = format!(
            "SELECT output, duration_ms FROM (SELECT output, duration_ms, ts, id FROM requests
               WHERE model IN ({marks}) AND error=0 AND output>0 AND duration_ms>0
               ORDER BY ts DESC, id DESC LIMIT {SAMPLE_LIMIT}) ORDER BY ts, id"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(models.iter().copied()), |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
        })?;
        let mut rates = Vec::new();
        for row in rows {
            let (output, duration_ms) = row?;
            rates.push(output as f64 / (duration_ms as f64 / 1000.0));
        }
        Ok(speed_summary(&rates))
    }

    /// All-time totals and decode speed of every model with recorded requests.
    pub fn model_usage(&self) -> Result<BTreeMap<String, ModelUsage>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT model, {TOTALS_SQL} FROM request_hourly GROUP BY model"
        ))?;
        let totals: Vec<(String, Totals)> = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, read_totals(r, 1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let mut latest = self
            .conn
            .prepare("SELECT model, MAX(ts) FROM requests GROUP BY model")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<BTreeMap<String, i64>>>()?;
        totals
            .into_iter()
            .map(|(model, totals)| {
                let speed = self.decode_speed(&[model.as_str()])?;
                let last_used_ms = latest.remove(&model);
                Ok((
                    model,
                    ModelUsage {
                        totals,
                        speed,
                        last_used_ms,
                    },
                ))
            })
            .collect()
    }

    pub fn record_request(&mut self, r: &RequestRecord) -> Result<()> {
        let tx = self.conn.transaction()?;
        let cost = r.cost_usd.filter(|c| c.is_finite() && *c >= 0.0);
        let subscription = r.billing.as_deref() == Some("subscription");
        tx.execute(
            "INSERT INTO requests(ts, session, project, model, input, output, cache_read, cache_write, reasoning, reported, cost, duration_ms, finish, error,
               transport, invalidation, common_prompt_bytes, prompt_bytes, billing, first_output_ms, effort, changed_part, failure)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23)",
            params![r.ts_ms, r.session, r.project, r.model, sql_u64(r.input), sql_u64(r.output),
                sql_u64(r.cache_read), sql_u64(r.cache_write), sql_u64(r.reasoning), r.reported,
                cost, sql_u64(r.duration_ms), r.finish_reason, r.error,
                r.wire.as_ref().map(|w| &w.transport), r.wire.as_ref().map(|w| &w.invalidation),
                r.wire.as_ref().map(|w| sql_u64(w.common_prompt_bytes)),
                r.wire.as_ref().map(|w| sql_u64(w.prompt_bytes)), r.billing,
                r.first_output_ms.map(sql_u64), r.effort,
                r.wire.as_ref().and_then(|w| w.changed_part.as_ref()), r.failure],
        )?;
        tx.execute(
            "INSERT INTO request_hourly(hour, project, model, requests, errors, reported, input, output,
               cache_read, cache_write, reasoning, cost, priced, duration_ms, subscription)
             VALUES(?1, ?2, ?3, 1, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
             ON CONFLICT(hour, project, model) DO UPDATE SET requests = requests + 1,
               errors = errors + excluded.errors, reported = reported + excluded.reported,
               input = input + excluded.input, output = output + excluded.output,
               cache_read = cache_read + excluded.cache_read, cache_write = cache_write + excluded.cache_write,
               reasoning = reasoning + excluded.reasoning, cost = cost + excluded.cost,
               priced = priced + excluded.priced, duration_ms = duration_ms + excluded.duration_ms,
               subscription = subscription + excluded.subscription",
            params![r.ts_ms.div_euclid(HOUR_MS), r.project, r.model, r.error as i64, r.reported as i64,
                sql_u64(r.input), sql_u64(r.output), sql_u64(r.cache_read), sql_u64(r.cache_write),
                sql_u64(r.reasoning), cost.unwrap_or(0.0), cost.is_some() as i64,
                // A failed attempt (refused connection, retries) is not model time.
                if r.error { 0 } else { sql_u64(r.duration_ms) },
                subscription as i64],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn record_tool(&mut self, r: &ToolRecord) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO tool_calls(ts, session, project, tool, duration_ms, error) VALUES(?1, ?2, ?3, ?4, ?5, ?6)",
            params![r.ts_ms, r.session, r.project, r.tool, sql_u64(r.duration_ms), r.error],
        )?;
        let call_id = tx.last_insert_rowid();
        tx.execute(
            "INSERT INTO tool_facts(call_id, facts) VALUES(?1, ?2)",
            params![call_id, serde_json::to_string(&r.facts)?],
        )?;
        let status = r.status.unwrap_or(if r.error {
            crate::tools::ToolStatus::Error
        } else {
            crate::tools::ToolStatus::Ok
        });
        tx.execute(
            "INSERT INTO tool_outcomes(call_id, status, error_class) VALUES(?1, ?2, ?3)",
            params![call_id, status.as_str(), r.error_class],
        )?;
        tx.execute(
            "INSERT INTO tool_hourly VALUES(?1, ?2, ?3, 1, ?4, ?5)
             ON CONFLICT(hour, project, tool) DO UPDATE SET calls = calls + 1,
               errors = errors + excluded.errors, duration_ms = duration_ms + excluded.duration_ms",
            params![
                r.ts_ms.div_euclid(HOUR_MS),
                r.project,
                r.tool,
                r.error as i64,
                sql_u64(r.duration_ms)
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Marks a private worker session so its `requests`/`tool_calls` rows can be told apart from
    /// top-level sessions (`session IN (SELECT session FROM worker_sessions)`).
    pub fn record_worker_session(&mut self, session: &str, agent: &str, ts_ms: i64) -> Result<()> {
        self.conn.execute(
            "INSERT OR IGNORE INTO worker_sessions(session, agent, ts) VALUES(?1, ?2, ?3)",
            params![session, agent, ts_ms],
        )?;
        Ok(())
    }

    /// Bring transcript-derived rows up to date with every project's session files.
    pub fn sync_sessions(&mut self, user_dir: &Path) -> Result<SyncReport> {
        let mut report = SyncReport::default();
        let known: HashMap<String, (i64, i64)> = {
            let mut stmt = self
                .conn
                .prepare("SELECT path, size, mtime FROM sessions")?;
            stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, (r.get(1)?, r.get(2)?))))?
                .collect::<rusqlite::Result<_>>()?
        };
        let mut present = HashSet::new();
        let projects = crate::config::paths::projects_dir(user_dir);
        let mut files = Vec::new();
        if let Ok(entries) = fs::read_dir(&projects) {
            for project in entries.flatten() {
                if !project.file_type().is_ok_and(|t| t.is_dir()) {
                    continue;
                }
                let Ok(sessions) = fs::read_dir(project.path().join("sessions")) else {
                    continue;
                };
                for file in sessions.flatten() {
                    let name = file.file_name();
                    let name = name.to_string_lossy();
                    if file.file_type().is_ok_and(|t| t.is_file()) && name.ends_with(".jsonl") {
                        files.push((
                            project.file_name().to_string_lossy().into_owned(),
                            file.path(),
                        ));
                    }
                }
            }
        }
        for (project, path) in files {
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            let key = path.to_string_lossy().into_owned();
            present.insert(key.clone());
            report.files += 1;
            let modified = meta.modified().unwrap_or(UNIX_EPOCH);
            let mtime = modified
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let stamp = (meta.len() as i64, i64::try_from(mtime).unwrap_or(i64::MAX));
            if known.get(&key) == Some(&stamp) {
                continue;
            }
            let Ok(summary) = summarize_transcript(&path) else {
                continue;
            };
            let tx = self.conn.transaction()?;
            tx.execute("DELETE FROM session_tools WHERE path = ?1", [&key])?;
            tx.execute(
                "INSERT OR REPLACE INTO sessions VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                params![key, stamp.0, stamp.1, summary.session, project, summary.cwd, summary.model,
                    summary.started_ms, summary.last_ms, summary.user_msgs, summary.assistant_msgs,
                    summary.tool_calls],
            )?;
            for (tool, calls) in &summary.tools {
                tx.execute(
                    "INSERT INTO session_tools VALUES(?1, ?2, ?3)",
                    params![key, tool, calls],
                )?;
            }
            tx.commit()?;
            report.updated += 1;
        }
        for gone in known.keys().filter(|k| !present.contains(*k)) {
            let tx = self.conn.transaction()?;
            tx.execute("DELETE FROM sessions WHERE path = ?1", [gone])?;
            tx.execute("DELETE FROM session_tools WHERE path = ?1", [gone])?;
            tx.commit()?;
            report.removed += 1;
        }
        Ok(report)
    }

    /// Totals per `column` of `request_hourly` for hours `>= hour`, busiest first.
    fn grouped(&self, column: &str, hour: i64) -> Result<Vec<(String, Totals)>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {column}, {TOTALS_SQL} FROM request_hourly WHERE hour >= ?1 GROUP BY {column}
             ORDER BY SUM(input) + SUM(output) DESC, SUM(requests) DESC"
        ))?;
        Ok(stmt
            .query_map([hour], |r| Ok((r.get::<_, String>(0)?, read_totals(r, 1)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// Per-model totals since `since_ms` (None = all time), busiest first.
    pub fn models(&self, since_ms: Option<i64>) -> Result<Vec<Group>> {
        let hour = since_ms.map_or(i64::MIN, |s| s.div_euclid(HOUR_MS));
        Ok(self
            .grouped("model", hour)?
            .into_iter()
            .map(|(key, totals)| Group {
                label: key.clone(),
                key,
                totals,
            })
            .collect())
    }

    /// Per-tool calls, errors, timing and outcome statuses since `since_ms` (None = all time).
    pub fn tools(&self, since_ms: Option<i64>) -> Result<Vec<ToolGroup>> {
        let hour = since_ms.map_or(i64::MIN, |s| s.div_euclid(HOUR_MS));
        let mut tools = {
            let mut stmt = self.conn.prepare(
                "SELECT tool, SUM(calls), SUM(errors), SUM(duration_ms) FROM tool_hourly WHERE hour >= ?1
                 GROUP BY tool ORDER BY SUM(calls) DESC, tool",
            )?;
            stmt.query_map([hour], |r| {
                let calls = r.get::<_, i64>(1)?.max(0) as u64;
                let errors = r.get::<_, i64>(2)?.max(0) as u64;
                let duration_ms = r.get::<_, i64>(3)?.max(0) as u64;
                Ok(ToolGroup {
                    tool: r.get(0)?,
                    calls,
                    errors,
                    duration_ms,
                    avg_ms: (calls > 0).then(|| duration_ms as f64 / calls as f64),
                    error_rate: (calls > 0).then(|| errors as f64 * 100.0 / calls as f64),
                    outcomes: Vec::new(),
                    error_breakdown: ToolErrorBreakdown::default(),
                    error_classes: Vec::new(),
                    repaired: 0,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
        };
        let mut stmt = self.conn.prepare(
            "SELECT c.tool, COALESCE(o.status, CASE WHEN c.error THEN 'error' ELSE 'ok' END) AS outcome,
                    o.error_class, COUNT(*) FROM tool_calls c LEFT JOIN tool_outcomes o ON o.call_id=c.id
             WHERE c.ts >= ?1 GROUP BY c.tool, outcome, o.error_class
             ORDER BY c.tool, outcome, COUNT(*) DESC, o.error_class",
        )?;
        let rows = stmt.query_map([hour.saturating_mul(HOUR_MS)], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, i64>(3)?.max(0) as u64,
            ))
        })?;
        for row in rows {
            let (tool, status, class, count) = row?;
            if let Some(group) = tools.iter_mut().find(|g| g.tool == tool) {
                if status == "error" {
                    let breakdown = &mut group.error_breakdown;
                    let bucket = match class.as_deref() {
                        Some("nonzero_exit" | "check_failed") => &mut breakdown.command_or_check,
                        Some("bad_args" | "unknown_tool") => &mut breakdown.bad_args,
                        Some(
                            "edit_source_changed"
                            | "edit_target_not_found"
                            | "edit_refused"
                            | "verify_refused"
                            | "command_not_found"
                            | "not_executable"
                            | "signalled"
                            | "not_started"
                            | "resource_exhausted"
                            | "capture_incomplete"
                            | "integration",
                        ) => &mut breakdown.execution_failure,
                        _ => &mut breakdown.unclassified,
                    };
                    *bucket += count;
                    if let Some(name) = class {
                        group.error_classes.push(NamedCount { name, count });
                    }
                }
                if let Some(last) = group.outcomes.last_mut().filter(|row| row.name == status) {
                    last.count += count;
                } else {
                    group.outcomes.push(NamedCount {
                        name: status,
                        count,
                    });
                }
            }
        }
        // `arguments_repaired` is serialized only when true, so a text match is exact.
        let mut stmt = self.conn.prepare(
            "SELECT c.tool, COUNT(*) FROM tool_calls c JOIN tool_facts f ON f.call_id=c.id
             WHERE c.ts >= ?1 AND f.facts LIKE '%\"arguments_repaired\":true%' GROUP BY c.tool",
        )?;
        let rows = stmt.query_map([hour.saturating_mul(HOUR_MS)], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?.max(0) as u64))
        })?;
        for row in rows {
            let (tool, count) = row?;
            if let Some(group) = tools.iter_mut().find(|g| g.tool == tool) {
                group.repaired = count;
            }
        }
        Ok(tools)
    }

    /// Aggregate everything since `since_ms` (rounded down to the hour; None = all time).
    pub fn report(&self, since_ms: Option<i64>, now_ms: i64) -> Result<Report> {
        let hour = since_ms.map_or(i64::MIN, |s| s.div_euclid(HOUR_MS));
        let since = since_ms.unwrap_or(i64::MIN);
        let labels = self.project_labels()?;
        let label = |key: &str| labels.get(key).cloned().unwrap_or_else(|| key.to_owned());
        let totals_sql = TOTALS_SQL;
        let overall = self.conn.query_row(
            &format!("SELECT {totals_sql} FROM request_hourly WHERE hour >= ?1"),
            [hour],
            |r| read_totals(r, 0),
        )?;
        let by_project = self
            .grouped("project", hour)?
            .into_iter()
            .map(|(key, totals)| Group {
                label: label(&key),
                key,
                totals,
            })
            .collect();
        let by_model = self.models(since_ms)?;
        let by_tool = self.tools(since_ms)?;
        let tool_outcomes = {
            let mut stmt = self.conn.prepare("SELECT COALESCE(o.status, CASE WHEN c.error THEN 'error' ELSE 'ok' END) AS status, COUNT(*) FROM tool_calls c LEFT JOIN tool_outcomes o ON o.call_id=c.id WHERE c.ts >= ?1 GROUP BY status ORDER BY status")?;
            stmt.query_map([hour.saturating_mul(HOUR_MS)], |r| {
                Ok(NamedCount {
                    name: r.get(0)?,
                    count: r.get::<_, i64>(1)?.max(0) as u64,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
        };
        let daily = {
            let mut tools_by_day: HashMap<i64, u64> = HashMap::new();
            let mut stmt = self.conn.prepare(
                "SELECT hour / 24 AS day, SUM(calls) FROM tool_hourly WHERE hour >= ?1 GROUP BY day",
            )?;
            for row in stmt.query_map([hour], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))? {
                let (day, calls) = row?;
                tools_by_day.insert(day, calls.max(0) as u64);
            }
            let mut stmt = self.conn.prepare(&format!(
                "SELECT hour / 24 AS day, {totals_sql} FROM request_hourly WHERE hour >= ?1 GROUP BY day ORDER BY day"
            ))?;
            let mut days: BTreeMap<i64, Day> = BTreeMap::new();
            for row in stmt.query_map([hour], |r| Ok((r.get::<_, i64>(0)?, read_totals(r, 1)?)))? {
                let (day, totals) = row?;
                days.insert(
                    day,
                    Day {
                        day: civil_day(day * DAY_MS),
                        start_ms: day * DAY_MS,
                        totals,
                        tool_calls: 0,
                    },
                );
            }
            for (day, calls) in tools_by_day {
                days.entry(day)
                    .or_insert_with(|| Day {
                        day: civil_day(day * DAY_MS),
                        start_ms: day * DAY_MS,
                        totals: Totals::default(),
                        tool_calls: 0,
                    })
                    .tool_calls = calls;
            }
            days.into_values().collect()
        };
        let sessions = self.conn.query_row(
            "SELECT COUNT(*), COUNT(DISTINCT project), SUM(user_msgs), SUM(assistant_msgs), SUM(tool_calls),
                SUM(MAX(last - started, 0)) FROM sessions WHERE last >= ?1",
            [since],
            |r| {
                let n = |i: usize| -> rusqlite::Result<u64> { Ok(r.get::<_, Option<i64>>(i)?.unwrap_or(0).max(0) as u64) };
                let sessions = n(0)?;
                let active_ms = n(5)?;
                Ok(SessionTotals {
                    sessions,
                    projects: n(1)?,
                    user_messages: n(2)?,
                    assistant_messages: n(3)?,
                    tool_calls: n(4)?,
                    active_ms,
                    avg_session_ms: (sessions > 0).then(|| active_ms as f64 / sessions as f64),
                })
            },
        )?;
        let named = |sql: &str| -> Result<Vec<NamedCount>> {
            let mut stmt = self.conn.prepare(sql)?;
            Ok(stmt
                .query_map([since], |r| {
                    Ok(NamedCount {
                        name: r.get(0)?,
                        count: r.get::<_, i64>(1)?.max(0) as u64,
                    })
                })?
                .collect::<rusqlite::Result<_>>()?)
        };
        let transcript_tools = named(
            "SELECT t.tool, SUM(t.calls) FROM session_tools t JOIN sessions s ON s.path = t.path
             WHERE s.last >= ?1 GROUP BY t.tool ORDER BY SUM(t.calls) DESC, t.tool",
        )?;
        let transcript_models = named(
            "SELECT model, COUNT(*) FROM sessions WHERE last >= ?1 AND model != '' GROUP BY model ORDER BY COUNT(*) DESC, model",
        )?;
        Ok(Report {
            generated_ms: now_ms,
            since_ms,
            overall,
            by_model,
            by_project,
            by_tool,
            tool_outcomes,
            turns: self.turn_totals(since_ms.map(|_| hour.saturating_mul(HOUR_MS)))?,
            daily,
            sessions,
            transcript_tools,
            transcript_models,
        })
    }

    /// Project directory name -> working directory recorded in its session headers (`~` for home).
    fn project_labels(&self) -> Result<HashMap<String, String>> {
        let home = crate::config::paths::home_dir()
            .map(|home| home.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut stmt = self
            .conn
            .prepare("SELECT project, MAX(cwd) FROM sessions WHERE cwd != '' GROUP BY project")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        let mut out = HashMap::new();
        for row in rows {
            let (project, cwd) = row?;
            let cwd = match cwd.strip_prefix(&home) {
                Some(rest)
                    if !home.is_empty()
                        && (rest.is_empty() || rest.starts_with(std::path::is_separator)) =>
                {
                    format!("~{rest}")
                }
                _ => cwd,
            };
            out.insert(project, cwd);
        }
        Ok(out)
    }
}

// ---------------------------------------------------------------- session traces

/// One model request recorded for a session (`/api/trace`).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TraceRequest {
    pub ts_ms: i64,
    pub model: String,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub reasoning: u64,
    pub reported: bool,
    pub cost_usd: Option<f64>,
    pub duration_ms: u64,
    pub finish_reason: String,
    pub error: bool,
    /// `api`, `local` or `subscription`; `None` for rows recorded before billing was kept.
    pub billing: Option<String>,
}

/// One runtime tool call recorded for a session (`/api/trace`).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TraceTool {
    pub status: String,
    pub ts_ms: i64,
    pub tool: String,
    pub duration_ms: u64,
    pub error: bool,
}

/// Everything the stats database knows about one session transcript.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Trace {
    pub session_file: String,
    pub session: String,
    pub project: String,
    pub cwd: String,
    pub model: String,
    pub started_ms: i64,
    pub last_ms: i64,
    pub user_messages: i64,
    pub assistant_messages: i64,
    pub transcript_tool_calls: i64,
    pub totals: Totals,
    pub requests: Vec<TraceRequest>,
    pub tools: Vec<TraceTool>,
    /// Tool calls counted from the transcript (includes history from before runtime recording).
    pub transcript_tools: Vec<NamedCount>,
}

impl Db {
    /// Trace of one session whose file is `file` (already validated by [`session_file_in_tree`]).
    /// Requests and tool calls are matched by the session id recorded in the transcript header.
    pub fn trace(&self, user_dir: &Path, project: &str, file: &Path) -> Result<Option<Trace>> {
        use rusqlite::OptionalExtension;
        let listed = crate::config::paths::projects_dir(user_dir)
            .join(project)
            .join("sessions")
            .join(file.file_name().unwrap_or_default());
        let keys = [
            listed.to_string_lossy().into_owned(),
            file.to_string_lossy().into_owned(),
        ];
        let row = self
            .conn
            .query_row(
                "SELECT path, session, cwd, model, started, last, user_msgs, assistant_msgs, tool_calls
                 FROM sessions WHERE path IN (?1, ?2) LIMIT 1",
                params![keys[0], keys[1]],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, i64>(4)?,
                        r.get::<_, i64>(5)?,
                        r.get::<_, i64>(6)?,
                        r.get::<_, i64>(7)?,
                        r.get::<_, i64>(8)?,
                    ))
                },
            )
            .optional()?;
        let Some((
            path,
            session,
            cwd,
            model,
            started_ms,
            last_ms,
            user_messages,
            assistant_messages,
            transcript_tool_calls,
        )) = row
        else {
            return Ok(None);
        };

        let mut totals = Totals::default();
        let mut requests = Vec::new();
        let mut stmt = self.conn.prepare(
            "SELECT ts, model, input, output, cache_read, cache_write, reasoning, reported, cost, duration_ms, finish, error, billing
             FROM requests WHERE session = ?1 ORDER BY ts, id",
        )?;
        let rows = stmt.query_map([&session], |r| {
            Ok(TraceRequest {
                ts_ms: r.get(0)?,
                model: r.get(1)?,
                input: r.get::<_, i64>(2)?.max(0) as u64,
                output: r.get::<_, i64>(3)?.max(0) as u64,
                cache_read: r.get::<_, i64>(4)?.max(0) as u64,
                cache_write: r.get::<_, i64>(5)?.max(0) as u64,
                reasoning: r.get::<_, i64>(6)?.max(0) as u64,
                reported: r.get(7)?,
                cost_usd: r
                    .get::<_, Option<f64>>(8)?
                    .filter(|c| c.is_finite() && *c >= 0.0),
                duration_ms: r.get::<_, i64>(9)?.max(0) as u64,
                finish_reason: r.get(10)?,
                error: r.get(11)?,
                billing: r.get(12)?,
            })
        })?;
        for request in rows {
            let request = request?;
            totals.requests += 1;
            totals.errors += u64::from(request.error);
            totals.reported += u64::from(request.reported);
            totals.input += request.input;
            totals.output += request.output;
            totals.cache_read += request.cache_read;
            totals.cache_write += request.cache_write;
            totals.reasoning += request.reasoning;
            if !request.error {
                totals.duration_ms += request.duration_ms;
            }
            if let Some(cost) = request.cost_usd {
                totals.cost_usd += cost;
                totals.priced_requests += 1;
            }
            if request.billing.as_deref() == Some("subscription") {
                totals.subscription_requests += 1;
            }
            requests.push(request);
        }
        drop(stmt);

        let mut tools = Vec::new();
        let mut stmt = self.conn.prepare(
            "SELECT c.ts, c.tool, c.duration_ms, c.error, COALESCE(o.status, CASE WHEN c.error THEN 'error' ELSE 'ok' END) FROM tool_calls c LEFT JOIN tool_outcomes o ON o.call_id=c.id WHERE c.session = ?1 ORDER BY c.ts, c.id",
        )?;
        let rows = stmt.query_map([&session], |r| {
            Ok(TraceTool {
                status: r.get(4)?,
                ts_ms: r.get(0)?,
                tool: r.get(1)?,
                duration_ms: r.get::<_, i64>(2)?.max(0) as u64,
                error: r.get(3)?,
            })
        })?;
        for tool in rows {
            tools.push(tool?);
        }
        drop(stmt);

        let mut stmt = self.conn.prepare(
            "SELECT tool, calls FROM session_tools WHERE path = ?1 ORDER BY calls DESC, tool",
        )?;
        let transcript_tools = stmt
            .query_map([&path], |r| {
                Ok(NamedCount {
                    name: r.get(0)?,
                    count: r.get::<_, i64>(1)?.max(0) as u64,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        Ok(Some(Trace {
            session_file: file.to_string_lossy().into_owned(),
            session,
            project: project.to_owned(),
            cwd,
            model,
            started_ms,
            last_ms,
            user_messages,
            assistant_messages,
            transcript_tool_calls,
            totals: totals.finish(),
            requests,
            tools,
            transcript_tools,
        }))
    }
}

/// Resolves `session_file` through symlinks and accepts it only when it is a `.jsonl` file directly
/// inside `<user_dir>/projects/<project>/sessions/`. Returns the project directory name and the
/// canonical file path; `None` for anything else (including missing files).
pub fn session_file_in_tree(user_dir: &Path, session_file: &Path) -> Option<(String, PathBuf)> {
    use std::path::Component;
    let projects = fs::canonicalize(crate::config::paths::projects_dir(user_dir)).ok()?;
    let file = fs::canonicalize(session_file).ok()?;
    let rel = file.strip_prefix(&projects).ok()?;
    let mut parts = rel.components();
    let (
        Some(Component::Normal(project)),
        Some(Component::Normal(sessions)),
        Some(Component::Normal(name)),
        None,
    ) = (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return None;
    };
    let is_jsonl = Path::new(name).extension().and_then(|e| e.to_str()) == Some("jsonl");
    let accepted = sessions == "sessions" && is_jsonl && file.is_file();
    let project = project.to_string_lossy().into_owned();
    accepted.then_some((project, file))
}

/// Loopback trace server shared by the process: the user directory it serves and its bound port.
static TRACE_SERVER: parking_lot::Mutex<Option<(PathBuf, u16)>> = parking_lot::Mutex::new(None);

/// Starts (once per process and user directory) the loopback stats server on an ephemeral port and
/// returns the dashboard URL that opens `session_file`'s trace.
pub fn trace_url(user_dir: &Path, session_file: &Path) -> Result<String> {
    let port = trace_server_port(user_dir)?;
    let session = std::path::absolute(session_file)
        .with_context(|| format!("resolving {}", session_file.display()))?;
    Ok(format!(
        "http://127.0.0.1:{port}/#/traces?s={}",
        server::percent_encode(&session.to_string_lossy())
    ))
}

fn trace_server_port(user_dir: &Path) -> Result<u16> {
    let mut slot = TRACE_SERVER.lock();
    if let Some((dir, port)) = slot.as_ref()
        && dir == user_dir
    {
        return Ok(*port);
    }
    let listener = server::bind_loopback(0)?;
    let port = listener.local_addr()?.port();
    let dir = user_dir.to_path_buf();
    std::thread::Builder::new()
        .name("dial-stats-trace".into())
        .spawn(move || {
            if let Err(error) = server::serve_listener(listener, dir) {
                eprintln!("stats trace server stopped: {error:#}");
            }
        })
        .context("starting the stats trace server thread")?;
    *slot = Some((user_dir.to_path_buf(), port));
    Ok(port)
}

// ---------------------------------------------------------------- transcripts

#[derive(Debug, Default, PartialEq)]
struct TranscriptSummary {
    session: String,
    cwd: String,
    model: String,
    started_ms: i64,
    last_ms: i64,
    user_msgs: i64,
    assistant_msgs: i64,
    tool_calls: i64,
    tools: BTreeMap<String, i64>,
}

/// Harness-injected user-role messages that the person did not type.
fn injected(message: &Value) -> bool {
    [
        "dial_transient",
        "dial_portable_rules",
        "dial_context_notes",
        "dial_context_rollover",
    ]
    .iter()
    .any(|flag| message[flag] == true)
}

/// Calls `visit` with each parseable JSON record of a transcript, in file order. Lines longer
/// than [`MAX_LINE`] are skipped whole, so one hostile line cannot exhaust memory.
fn for_each_record(path: &Path, mut visit: impl FnMut(Value)) -> Result<()> {
    let file = fs::File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let mut reader = BufReader::new(file);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        let read = std::io::Read::by_ref(&mut reader)
            .take(MAX_LINE as u64 + 1)
            .read_until(b'\n', &mut buf)?;
        if read == 0 {
            break;
        }
        if buf.len() > MAX_LINE && !buf.ends_with(b"\n") {
            // Oversized line: skip the rest of it.
            let mut sink = Vec::new();
            reader.read_until(b'\n', &mut sink)?;
            continue;
        }
        if let Ok(value) = serde_json::from_slice::<Value>(&buf) {
            visit(value);
        }
    }
    Ok(())
}

fn summarize_transcript(path: &Path) -> Result<TranscriptSummary> {
    let mut summary = TranscriptSummary::default();
    for_each_record(path, |value| summarize_record(&mut summary, &value))?;
    if summary.session.is_empty() {
        bail!("{} has no session header", path.display());
    }
    Ok(summary)
}

fn summarize_record(summary: &mut TranscriptSummary, value: &Value) {
    if value["type"] == "session" {
        summary.session = value["id"].as_str().unwrap_or("").to_owned();
        summary.cwd = value["cwd"].as_str().unwrap_or("").to_owned();
        summary.model = value["model"].as_str().unwrap_or("").to_owned();
        summary.started_ms = value["started"]
            .as_str()
            .and_then(parse_iso_ms)
            .unwrap_or(0);
        summary.last_ms = summary.last_ms.max(summary.started_ms);
        return;
    }
    if let Some(ts) = value["ts"].as_str().and_then(parse_iso_ms) {
        summary.last_ms = summary.last_ms.max(ts);
        if summary.started_ms == 0 {
            summary.started_ms = ts;
        }
    }
    if value["type"] != "message" {
        return;
    }
    let message = &value["message"];
    match message["role"].as_str() {
        Some("user") if !injected(message) => summary.user_msgs += 1,
        Some("assistant") => {
            summary.assistant_msgs += 1;
            for call in message["tool_calls"].as_array().into_iter().flatten() {
                if let Some(name) = call.pointer("/function/name").and_then(Value::as_str) {
                    summary.tool_calls += 1;
                    *summary.tools.entry(name.to_owned()).or_insert(0) += 1;
                }
            }
        }
        _ => {}
    }
}

/// `YYYY-MM-DDTHH:MM:SS[.fff]Z` (the format Dial writes) -> Unix milliseconds.
pub fn parse_iso_ms(text: &str) -> Option<i64> {
    let text = text.strip_suffix('Z')?;
    let (date, time) = text.split_once('T')?;
    let mut date = date.splitn(3, '-').map(|p| p.parse::<i64>().ok());
    let (y, m, d) = (date.next()??, date.next()??, date.next()??);
    let (clock, frac) = time.split_once('.').unwrap_or((time, ""));
    let mut clock = clock.splitn(3, ':').map(|p| p.parse::<i64>().ok());
    let (h, min, s) = (clock.next()??, clock.next()??, clock.next()??);
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || h > 23 || min > 59 || s > 60 {
        return None;
    }
    let millis = if frac.is_empty() {
        0
    } else {
        let digits: String = frac.chars().take(3).collect();
        digits.parse::<i64>().ok()? * 10_i64.pow(3 - digits.len() as u32)
    };
    let clock = (h * 3600 + min * 60 + s) * 1000 + millis;
    days_from_civil(y, m, d)?
        .checked_mul(DAY_MS)?
        .checked_add(clock)
}

/// Unix milliseconds -> `YYYY-MM-DD` (UTC).
pub fn civil_day(ms: i64) -> String {
    civil_from_days(ms.div_euclid(DAY_MS)).to_string()
}

/// `24h`, `7d`, `30d`, `2w`, `all` -> a lookback window in milliseconds (None = all time).
pub fn parse_range(text: &str) -> Result<Option<i64>> {
    let text = text.trim().to_ascii_lowercase();
    if text.is_empty() || text == "all" {
        return Ok(None);
    }
    let (number, unit) = text.split_at(
        text.find(|c: char| !c.is_ascii_digit())
            .unwrap_or(text.len()),
    );
    let count: i64 = number
        .parse()
        .with_context(|| format!("range {text:?}: expected e.g. 24h, 7d, 4w or all"))?;
    let unit_ms = match unit {
        "h" => HOUR_MS,
        "d" | "" => DAY_MS,
        "w" => 7 * DAY_MS,
        _ => bail!("range {text:?}: unit must be h, d or w"),
    };
    if count <= 0 {
        bail!("range {text:?} must be positive");
    }
    Ok(Some(count.saturating_mul(unit_ms)))
}

/// A relative report range, never an absolute database timestamp.
#[derive(Clone, Copy)]
pub struct ReportRange(Option<i64>);

impl ReportRange {
    pub fn parse(text: &str) -> Result<Self> {
        parse_range(text).map(Self)
    }

    fn since(self, now: i64) -> Option<i64> {
        self.0.map(|window| now.saturating_sub(window))
    }

    /// Synchronize recorded sessions and query the same cutoff on every frontend.
    pub fn report(self, user_dir: &Path) -> Result<Report> {
        let db = Db::open_synced(user_dir)?;
        self.report_at(&db, now_ms())
    }

    /// Read only the active project's aggregate runtime counters; never sync journals or open
    /// the stats server. The cutoff uses the ledger's hourly buckets, like the full report.
    pub fn cached_project_totals(self, layout: &crate::config::paths::Layout) -> Result<Totals> {
        let project = layout
            .state_dir
            .strip_prefix(crate::config::paths::projects_dir(&layout.user_dir))
            .ok()
            .and_then(|path| path.components().next())
            .and_then(|name| name.as_os_str().to_str())
            .filter(|name| !name.is_empty())
            .context("project has no stats key")?;
        let conn = crate::storage::sqlite::open_private_read_only(
            &db_path(&layout.user_dir),
            Duration::from_millis(200),
        )?;
        let hour = self
            .since(now_ms())
            .map_or(i64::MIN, |s| s.div_euclid(HOUR_MS));
        Ok(conn.query_row(
            &format!("SELECT {TOTALS_SQL} FROM request_hourly WHERE project = ?1 AND hour >= ?2"),
            rusqlite::params![project, hour],
            |row| read_totals(row, 0),
        )?)
    }

    fn report_at(self, db: &Db, now: i64) -> Result<Report> {
        db.report(self.since(now), now)
    }
}

// ---------------------------------------------------------------- text output

pub fn tokens(n: u64) -> String {
    match n {
        n if n >= 1_000_000_000 => format!("{:.2}B", n as f64 / 1e9),
        n if n >= 1_000_000 => format!("{:.2}M", n as f64 / 1e6),
        n if n >= 10_000 => format!("{:.1}k", n as f64 / 1e3),
        n => n.to_string(),
    }
}

pub fn percent(value: Option<f64>) -> String {
    value.map_or("-".into(), |v| format!("{v:.1}%"))
}

/// Subscription requests are reported as such: they have no per-request cost, which is different
/// from an API request whose price is unknown.
pub fn cost_text(totals: &Totals) -> String {
    let billable = totals.requests - totals.errors.min(totals.requests);
    let subscription = totals.subscription_requests;
    let priced = totals.priced_requests;
    if priced == 0 {
        match subscription {
            0 => "unpriced".into(),
            s if s >= billable => "subscription".into(),
            s => format!("unpriced ({s} subscription)"),
        }
    } else if subscription * 2 > billable {
        // Leading with the few priced requests would read as the whole bill.
        format!(
            "mostly subscription, ${:.4} for {priced} priced",
            totals.cost_usd
        )
    } else if priced + subscription < billable {
        let mut text = format!(
            "${:.4} ({} of {} priced",
            totals.cost_usd, priced, totals.requests
        );
        if subscription > 0 {
            text.push_str(&format!(", {subscription} subscription"));
        }
        text.push(')');
        text
    } else if subscription > 0 {
        format!("${:.4} + {subscription} subscription", totals.cost_usd)
    } else {
        format!("${:.4}", totals.cost_usd)
    }
}

pub fn duration_text(ms: u64) -> String {
    let secs = ms / 1000;
    match secs {
        s if s >= 3600 => format!("{}h{:02}m", s / 3600, s % 3600 / 60),
        s if s >= 60 => format!("{}m{:02}s", s / 60, s % 60),
        _ => format!("{:.1}s", ms as f64 / 1000.0),
    }
}

pub fn render_text(report: &Report) -> String {
    let mut out = String::new();
    let o = &report.overall;
    let range = report.since_ms.map_or("all time".to_owned(), |since| {
        format!("since {}", civil_day(since))
    });
    out.push_str(&format!("Dial usage ({range})\n\n"));
    out.push_str(&format!(
        "Requests {} · errors {} ({}) · input {} · output {} · cache read {} ({} hit) · cache write {} · reasoning {}\n",
        o.requests, o.errors, percent(o.error_rate), tokens(o.input), tokens(o.output),
        tokens(o.cache_read), percent(o.cache_rate), tokens(o.cache_write), tokens(o.reasoning)
    ));
    out.push_str(&format!(
        "Cost {} · model time {} · avg latency {} · {} tok/s end-to-end\n",
        cost_text(o),
        duration_text(o.duration_ms),
        o.avg_latency_ms
            .map_or("-".into(), |ms| format!("{:.0}ms", ms)),
        o.tokens_per_second
            .map_or("-".into(), |t| format!("{t:.1}")),
    ));
    let s = &report.sessions;
    out.push_str(&format!(
        "Sessions {} in {} project{} · {} user / {} assistant messages · {} tool calls · active {} (avg {})\n",
        s.sessions, s.projects, if s.projects == 1 { "" } else { "s" }, s.user_messages, s.assistant_messages, s.tool_calls,
        duration_text(s.active_ms), s.avg_session_ms.map_or("-".into(), |ms| duration_text(ms as u64)),
    ));
    let t = &report.turns;
    if t.turns > 0 {
        let list = |rows: &[NamedCount]| {
            rows.iter()
                .map(|row| format!("{} {}", row.count, row.name))
                .collect::<Vec<_>>()
                .join(" · ")
        };
        let mut parts = vec![
            format!("Turns {}", t.turns),
            format!("settled {}", percent(t.settled_rate)),
        ];
        let outcomes = list(&t.outcomes);
        if !outcomes.is_empty() {
            parts.push(outcomes);
        }
        // The outcome list already counts interrupted turns when it names them.
        if !t.outcomes.iter().any(|row| row.name == "interrupted") {
            parts.push(format!("{} interrupted", t.interrupted));
        }
        parts.push(format!("{} undone", t.undone_turns));
        parts.push(format!("rated {} good / {} bad", t.rated_good, t.rated_bad));
        out.push_str(&parts.join(" · "));
        out.push('\n');
        out.push_str(&format!(
            "Turn time p50 {} · p90 {} · median steps {} · {} changed files\n",
            t.duration_p50_ms.map_or("-".into(), duration_text),
            t.duration_p90_ms.map_or("-".into(), duration_text),
            t.median_steps
                .map_or("-".into(), |steps| format!("{steps:.0}")),
            t.changed_files_turns,
        ));
        if !t.error_classes.is_empty() {
            out.push_str(&format!(
                "Failed turns by cause: {}\n",
                list(&t.error_classes)
            ));
        }
    }
    let groups = |title: &str, rows: &[Group], out: &mut String| {
        if rows.is_empty() {
            return;
        }
        out.push_str(&format!("\n{title}\n"));
        for row in rows {
            let t = &row.totals;
            out.push_str(&format!(
                "  {:<40} {:>6} req  {:>8} in  {:>8} out  cache {:>6}  {:>7} tok/s e2e  {}\n",
                row.label,
                t.requests,
                tokens(t.input),
                tokens(t.output),
                percent(t.cache_rate),
                t.tokens_per_second
                    .map_or("-".into(), |v| format!("{v:.1}")),
                cost_text(t),
            ));
        }
    };
    groups("By model", &report.by_model, &mut out);
    groups("By project", &report.by_project, &mut out);
    if !report.by_tool.is_empty() {
        out.push_str("\nTools (timed at runtime)\n");
        for tool in &report.by_tool {
            out.push_str(&format!(
                "  {:<28} {:>7} calls  {}  avg {}{}{}\n",
                tool.tool,
                tool.calls,
                tool.error_breakdown,
                tool.avg_ms.map_or("-".into(), |ms| format!("{ms:.0}ms")),
                if tool.repaired == 0 {
                    String::new()
                } else {
                    format!("  {} repaired", tool.repaired)
                },
                if tool.error_classes.is_empty() {
                    String::new()
                } else {
                    format!(
                        "  [{}]",
                        tool.error_classes
                            .iter()
                            .map(|row| format!("{} {}", row.count, row.name))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                },
            ));
        }
    }
    if !report.tool_outcomes.is_empty() {
        out.push_str(&format!(
            "\nTool outcomes: {}\n",
            report
                .tool_outcomes
                .iter()
                .map(|row| format!("{} {}", row.count, row.name))
                .collect::<Vec<_>>()
                .join(" · ")
        ));
    }
    if !report.transcript_tools.is_empty() {
        out.push_str("\nTool calls in transcripts\n");
        for tool in report.transcript_tools.iter().take(20) {
            out.push_str(&format!("  {:<28} {:>7}\n", tool.name, tool.count));
        }
    }
    if !report.daily.is_empty() {
        out.push_str("\nDaily\n");
        for day in report
            .daily
            .iter()
            .rev()
            .take(14)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
        {
            out.push_str(&format!(
                "  {}  {:>6} req  {:>8} tokens  {:>6} tools  {}\n",
                day.day,
                day.totals.requests,
                tokens(day.totals.input + day.totals.output),
                day.tool_calls,
                cost_text(&day.totals),
            ));
        }
    }
    if o.requests == 0 {
        out.push_str("\nNo recorded model requests yet; usage is recorded while Dial runs with [stats] enabled = true.\n");
    }
    out
}

#[cfg(test)]
mod tests;
