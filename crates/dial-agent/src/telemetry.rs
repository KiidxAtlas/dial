//! Usage events from the agent loop, fanned out off the agent thread to the local stats ledger
//! (`crate::stats`) and, when enabled, to an OpenTelemetry collector over OTLP/HTTP JSON
//! (traces, metrics and logs).
//!
//! Events carry counts, names and durations only — never prompts, replies, tool arguments or
//! tool output — so neither sink can leak conversation content. Recording never blocks or fails a
//! turn: events go over a channel to one background thread, which batches OTLP records (flushed
//! when a batch fills, every `flush_interval_secs`, and on `shutdown`).
mod error_class;
mod facts;
use crate::config::telemetry::TelemetryConfig;
pub use error_class::{ToolErrorClass, error_class};
pub use facts::ExecutionFacts;

use crate::config::types::Config;
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

// ---------------------------------------------------------------- events

#[derive(Debug, Clone)]
pub struct Request {
    pub session: String,
    pub project: String,
    pub model: String,
    pub input: Option<u64>,
    pub output: Option<u64>,
    pub cache_read: Option<u64>,
    pub cache_write: Option<u64>,
    pub reasoning: Option<u64>,
    pub cost_usd: Option<f64>,
    pub duration: Duration,
    pub finish_reason: String,
    pub tool_calls: usize,
    pub error: bool,
    pub end: SystemTime,
    /// Final-wire fingerprint: separates client prompt changes from provider cache misses.
    pub wire: Option<crate::llm::wire::Observation>,
    /// How the reply was billed; subscription requests have no cost by design, not by omission.
    pub billing: Option<crate::llm::usage::Billing>,
    /// Time from the final attempt's dispatch to its first streamed output.
    pub first_output: Option<Duration>,
    /// Reasoning effort the request asked for; `None` keeps the provider default.
    pub effort: Option<String>,
    /// Content-free failure kind of a failed request (see `llm::errors::failure_kind`).
    pub failure: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Tool {
    pub facts: ExecutionFacts,
    pub status: crate::tools::ToolStatus,
    pub effects: crate::tools::surface::outcome::Effects,
    pub session: String,
    pub project: String,
    pub tool: String,
    pub duration: Duration,
    pub error: bool,
    /// Why an errored call failed, from typed result data only (see [`error_class`]).
    pub error_class: Option<&'static str>,
    pub end: SystemTime,
}

#[derive(Debug, Clone)]
pub struct Turn {
    pub session: String,
    pub project: String,
    pub outcome: String,
    pub steps: u64,
    pub duration: Duration,
    /// The user stopped the turn before it settled.
    pub interrupted: bool,
    /// Provider error class of a failed turn ([`crate::llm::errors`] label), when one ended it.
    pub error_class: Option<String>,
    /// Files with checkpointed changes when the turn ended.
    pub changed_files: u64,
    pub end: SystemTime,
}

/// How one user turn ended; the caller-supplied part of a [`Turn`] event.
#[derive(Debug, Clone, Copy)]
pub struct TurnEnd<'a> {
    pub outcome: &'a str,
    pub steps: u64,
    pub elapsed: Duration,
    pub interrupted: bool,
    pub error_class: Option<&'a str>,
    pub changed_files: usize,
}

/// An explicit user verdict on finished turns. Recorded as a count only: no message text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeedbackKind {
    /// `/undo` rewound turns.
    Undo,
    RatedGood,
    RatedBad,
}

impl FeedbackKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Undo => "undo",
            Self::RatedGood => "rated_good",
            Self::RatedBad => "rated_bad",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Feedback {
    pub session: String,
    pub project: String,
    pub kind: FeedbackKind,
    /// Turns the verdict covers (`/undo 3` is 3).
    pub turns: u64,
    pub end: SystemTime,
}

/// A private worker session began. Its usage rows carry this id, so stats can separate worker
/// usage from top-level sessions without a transcript lookup.
#[derive(Debug, Clone)]
pub struct WorkerSession {
    pub session: String,
    pub project: String,
    /// Agent type or preset (`scout`, `worker`, …).
    pub agent: String,
    pub end: SystemTime,
}

#[derive(Debug, Clone)]
pub enum Event {
    Request(Box<Request>),
    Tool(Box<Tool>),
    Turn(Turn),
    Feedback(Feedback),
    WorkerSession(WorkerSession),
}

impl Event {
    fn end(&self) -> SystemTime {
        match self {
            Event::Request(r) => r.end,
            Event::Tool(t) => t.end,
            Event::Turn(t) => t.end,
            Event::Feedback(f) => f.end,
            Event::WorkerSession(s) => s.end,
        }
    }
    fn duration(&self) -> Duration {
        match self {
            Event::Request(r) => r.duration,
            Event::Tool(t) => t.duration,
            Event::Turn(t) => t.duration,
            Event::Feedback(_) | Event::WorkerSession(_) => Duration::ZERO,
        }
    }
}

/// Marks `session` as a worker's private session (see [`WorkerSession`]).
pub fn worker_session(config: &Config, session: &str, agent: &str) {
    emit(
        config,
        Event::WorkerSession(WorkerSession {
            session: session.into(),
            project: project_key(config),
            agent: agent.into(),
            end: SystemTime::now(),
        }),
    );
}

// ---------------------------------------------------------------- agent-facing API

/// One accepted model response.
pub fn request(
    config: &Config,
    hermetic: bool,
    session: &str,
    model: &str,
    reply: &crate::llm::Reply,
    cost_usd: Option<f64>,
    elapsed: Duration,
) {
    if hermetic {
        return;
    }
    emit(
        config,
        Event::Request(Box::new(Request {
            session: session.into(),
            project: project_key(config),
            model: model.into(),
            input: reply.prompt_tokens,
            output: reply.completion_tokens,
            cache_read: reply.cached_prompt_tokens,
            cache_write: reply.cache_creation_tokens,
            reasoning: reply.reasoning_tokens,
            cost_usd: cost_usd.filter(|c| c.is_finite() && *c >= 0.0),
            duration: elapsed,
            finish_reason: reply.finish_reason.clone(),
            tool_calls: reply.tool_calls.len(),
            error: false,
            end: SystemTime::now(),
            wire: reply.wire.clone(),
            billing: reply.billing,
            first_output: reply.first_output,
            effort: reply.requested_effort.clone(),
            failure: None,
        })),
    );
}

/// A model request that ended in an error (after transport retries). The row's finish reason is
/// `error:<class>` so stats can separate rate limits and stalls from invalid requests.
pub fn request_failed(
    config: &Config,
    hermetic: bool,
    session: &str,
    model: &str,
    elapsed: Duration,
    error: &anyhow::Error,
) {
    if hermetic {
        return;
    }
    emit(
        config,
        Event::Request(Box::new(Request {
            session: session.into(),
            project: project_key(config),
            model: model.into(),
            input: None,
            output: None,
            cache_read: None,
            cache_write: None,
            reasoning: None,
            cost_usd: None,
            duration: elapsed,
            finish_reason: failure_finish_reason(error),
            tool_calls: 0,
            error: true,
            end: SystemTime::now(),
            wire: None,
            billing: None,
            first_output: None,
            effort: None,
            failure: crate::llm::errors::failure_kind(error),
        })),
    );
}

/// `error:<class>` for a failed request. A user interrupt is recorded as `error:interrupted`: the
/// retry classifier treats it as fatal (never resend), but it is not a provider failure.
fn failure_finish_reason(error: &anyhow::Error) -> String {
    if error
        .chain()
        .any(|cause| cause.downcast_ref::<crate::llm::Interrupted>().is_some())
    {
        return "error:interrupted".into();
    }
    format!("error:{}", crate::llm::errors::classify(error).label())
}

/// One executed tool call.
pub fn tool(
    config: &Config,
    hermetic: bool,
    session: &str,
    name: &str,
    seconds: f64,
    status: crate::tools::ToolStatus,
) {
    tool_with_effects(
        config,
        hermetic,
        session,
        name,
        seconds,
        status,
        crate::tools::surface::outcome::Effects::Known,
    );
}

pub fn tool_with_effects(
    config: &Config,
    hermetic: bool,
    session: &str,
    name: &str,
    seconds: f64,
    status: crate::tools::ToolStatus,
    effects: crate::tools::surface::outcome::Effects,
) {
    if hermetic {
        return;
    }
    emit(
        config,
        Event::Tool(Box::new(Tool {
            facts: ExecutionFacts::default(),
            status,
            effects,
            session: session.into(),
            project: project_key(config),
            tool: name.into(),
            duration: Duration::try_from_secs_f64(seconds).unwrap_or_default(),
            error: status.failed() || effects == crate::tools::surface::outcome::Effects::Unknown,
            error_class: None,
            end: SystemTime::now(),
        })),
    );
}

/// Record only controller-owned execution metadata and a typed error class, never tool payloads.
/// `arguments_repaired` marks a call the dispatcher repaired before validating it.
#[allow(clippy::too_many_arguments)]
pub fn tool_output(
    config: &Config,
    hermetic: bool,
    session: &str,
    name: &str,
    seconds: f64,
    status: crate::tools::ToolStatus,
    output: &crate::runtime::tool_output::ToolOutput,
    arguments_repaired: bool,
) {
    if hermetic {
        return;
    }
    let execution = &output.execution;
    let mut facts = ExecutionFacts::from(execution);
    facts.arguments_repaired = arguments_repaired;
    emit(
        config,
        Event::Tool(Box::new(Tool {
            facts,
            status,
            effects: execution.effects,
            session: session.into(),
            project: project_key(config),
            tool: name.into(),
            duration: Duration::try_from_secs_f64(seconds).unwrap_or_default(),
            error: status.failed()
                || execution.effects == crate::runtime::execution::Effects::Unknown,
            error_class: error_class(name, status, output),
            end: SystemTime::now(),
        })),
    );
}

/// One finished user turn (closes its trace).
pub fn turn(config: &Config, hermetic: bool, session: &str, end: TurnEnd<'_>) {
    if hermetic {
        return;
    }
    emit(
        config,
        Event::Turn(Turn {
            session: session.into(),
            project: project_key(config),
            outcome: end.outcome.into(),
            steps: end.steps,
            duration: end.elapsed,
            interrupted: end.interrupted,
            error_class: end.error_class.map(str::to_owned),
            changed_files: end.changed_files as u64,
            end: SystemTime::now(),
        }),
    );
}

/// The user undid or rated `turns` finished turns of `session`.
pub fn feedback(config: &Config, hermetic: bool, session: &str, kind: FeedbackKind, turns: u64) {
    if hermetic {
        return;
    }
    emit(
        config,
        Event::Feedback(Feedback {
            session: session.into(),
            project: project_key(config),
            kind,
            turns,
            end: SystemTime::now(),
        }),
    );
}

/// Stats rows are keyed like session directories (`projects/<name>-<hash>`), so runtime usage
/// joins the transcripts of the same project. A loaded config's `state_dir` is the model-specific
/// learning directory beneath that project directory (`projects/<name>-<hash>/models/<digest>`),
/// so the key is the path component directly under `<user_dir>/projects`. A config that was never
/// loaded for a project (such as `Config::default()` in tests) has no key.
fn project_key(config: &Config) -> String {
    config
        .state_dir
        .strip_prefix(crate::config::paths::projects_dir(&config.user_dir))
        .ok()
        .and_then(|rest| rest.components().next())
        .map(|name| name.as_os_str().to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Longest a `flush` or `shutdown` waits for the worker to admit its barrier and acknowledge it.
const CONTROL_DEADLINE: Duration = Duration::from_secs(15);
/// Back-off between admission attempts while the ingress queue is full.
const CONTROL_RETRY: Duration = Duration::from_millis(5);

/// Push buffered records out now (bounded by `CONTROL_DEADLINE`). Failure is reported on stderr;
/// use [`try_flush`] to observe it.
pub fn flush() {
    if let Err(error) = try_flush() {
        eprintln!("dial telemetry: {error:#}");
    }
}

/// Push buffered records out now, reporting a barrier that could not be admitted or acknowledged
/// before the deadline. A full queue is waited on, not skipped, so the barrier is not silently lost.
pub fn try_flush() -> Result<()> {
    let Some(tx) = hub_sender(false) else {
        return Ok(());
    };
    control(&tx, CONTROL_DEADLINE, "flush", Msg::Flush)
}

/// Flush and stop the background thread. Called once before the process exits.
pub fn shutdown() {
    if let Err(error) = try_shutdown() {
        eprintln!("dial telemetry: {error:#}");
    }
}

/// Flush and stop the background thread, reporting a stop that was not admitted or acknowledged.
pub fn try_shutdown() -> Result<()> {
    let hub = HUB.lock().unwrap_or_else(|e| e.into_inner()).take();
    let Some(hub) = hub else {
        return Ok(());
    };
    control(&hub.tx, CONTROL_DEADLINE, "shutdown", Msg::Stop)
}

/// Delivers one control barrier and waits for its acknowledgement, all within `budget`. Control
/// barriers may not be dropped like events, so a full queue is retried until the deadline; each
/// failure is counted in [`LossCounters::control`] and returned.
fn control(
    tx: &mpsc::SyncSender<Msg>,
    budget: Duration,
    what: &str,
    make: fn(mpsc::Sender<()>) -> Msg,
) -> Result<()> {
    let deadline = Instant::now() + budget;
    let (done, wait) = mpsc::channel();
    let mut msg = make(done);
    loop {
        match tx.try_send(msg) {
            Ok(()) => break,
            Err(mpsc::TrySendError::Disconnected(_)) => {
                CONTROL_LOSS.fetch_add(1, Ordering::Relaxed);
                bail!("telemetry worker is not running; {what} was not delivered");
            }
            Err(mpsc::TrySendError::Full(back)) => {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    CONTROL_LOSS.fetch_add(1, Ordering::Relaxed);
                    bail!("telemetry queue stayed full for {budget:?}; {what} was not delivered");
                }
                msg = back;
                thread::sleep(CONTROL_RETRY.min(left));
            }
        }
    }
    match wait.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        Ok(()) => Ok(()),
        Err(_) => {
            CONTROL_LOSS.fetch_add(1, Ordering::Relaxed);
            bail!("telemetry {what} was not acknowledged within {budget:?}");
        }
    }
}

// ---------------------------------------------------------------- routing / hub

#[derive(Debug, Clone, PartialEq)]
struct Route {
    stats: Option<PathBuf>,
    otlp: Option<OtlpSettings>,
}

impl Route {
    fn from_config(config: &Config) -> Self {
        // Usage rows without a project cannot belong to a real session: they come from configs
        // that were never loaded for a project, which in practice means tests. Keep them out of
        // the user's private stats database.
        Self {
            stats: (config.stats.enabled
                && config.user_dir.is_absolute()
                && !project_key(config).is_empty())
            .then(|| crate::stats::db_path(&config.user_dir)),
            otlp: OtlpSettings::resolve(&config.telemetry),
        }
    }
}

enum Msg {
    Event(Box<Route>, Event),
    Flush(mpsc::Sender<()>),
    Stop(mpsc::Sender<()>),
}

struct Hub {
    tx: mpsc::SyncSender<Msg>,
}

static HUB: Mutex<Option<Hub>> = Mutex::new(None);

fn hub_sender(spawn: bool) -> Option<mpsc::SyncSender<Msg>> {
    let mut slot = HUB.lock().unwrap_or_else(|e| e.into_inner());
    if slot.is_none() && spawn {
        let (tx, rx) = mpsc::sync_channel(1024);
        thread::Builder::new()
            .name("dial-telemetry".into())
            .spawn(move || run(rx))
            .ok()?;
        *slot = Some(Hub { tx });
    }
    slot.as_ref().map(|hub| hub.tx.clone())
}

fn emit(config: &Config, event: Event) {
    let route = Route::from_config(config);
    if route.stats.is_none() && route.otlp.is_none() {
        return;
    }
    if let Some(tx) = hub_sender(true) {
        enqueue(&tx, Msg::Event(Box::new(route), event));
    } else {
        INGRESS_LOSS.fetch_add(1, Ordering::Relaxed);
    }
}

/// Process-lifetime loss counters, readable even when every sink is unavailable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LossCounters {
    pub ingress: u64,
    pub export: u64,
    pub stats: u64,
    /// Control barriers (flush/shutdown) that were not admitted or acknowledged in time.
    pub control: u64,
}
static INGRESS_LOSS: AtomicU64 = AtomicU64::new(0);
static EXPORT_LOSS: AtomicU64 = AtomicU64::new(0);
static STATS_LOSS: AtomicU64 = AtomicU64::new(0);
static CONTROL_LOSS: AtomicU64 = AtomicU64::new(0);
pub fn loss_counters() -> LossCounters {
    LossCounters {
        ingress: INGRESS_LOSS.load(Ordering::Relaxed),
        export: EXPORT_LOSS.load(Ordering::Relaxed),
        stats: STATS_LOSS.load(Ordering::Relaxed),
        control: CONTROL_LOSS.load(Ordering::Relaxed),
    }
}
fn enqueue(tx: &mpsc::SyncSender<Msg>, msg: Msg) {
    if tx.try_send(msg).is_err() {
        INGRESS_LOSS.fetch_add(1, Ordering::Relaxed);
    }
}

/// Replaces the export target. Turns still open on the old target are closed as `interrupted`
/// and flushed there before it is dropped, so their child spans keep a parent and the old
/// endpoint receives the complete trace. A turn that continues on the new target starts a new
/// trace there.
fn reconfigure_exporter(exporter: &mut Option<Exporter>, otlp: Option<OtlpSettings>) {
    if let Some(mut old) = exporter.take() {
        old.close_open_turns();
        old.flush();
    }
    *exporter = otlp.map(Exporter::new);
}

fn run(rx: mpsc::Receiver<Msg>) {
    let mut stats: Option<(PathBuf, crate::stats::Db)> = None;
    let mut failed_open: Option<PathBuf> = None;
    let mut exporter: Option<Exporter> = None;
    loop {
        let wait = exporter
            .as_ref()
            .map(|e| e.next_flush.saturating_duration_since(Instant::now()))
            .unwrap_or(Duration::from_secs(3600));
        match rx.recv_timeout(wait) {
            Ok(Msg::Event(route, event)) => {
                if let Some(path) = &route.stats {
                    if stats.as_ref().is_none_or(|(open, _)| open != path) {
                        match crate::stats::Db::open(path) {
                            Ok(db) => {
                                stats = Some((path.clone(), db));
                                failed_open = None;
                            }
                            Err(error) => {
                                STATS_LOSS.fetch_add(1, Ordering::Relaxed);
                                stats = None;
                                if failed_open.as_ref() != Some(path) {
                                    eprintln!(
                                        "dial: stats database unavailable at {}: {error:#}",
                                        path.display()
                                    );
                                    failed_open = Some(path.clone());
                                }
                            }
                        }
                    }
                    if let Some((_, db)) = &mut stats
                        && record_stats(db, &event).is_err()
                    {
                        STATS_LOSS.fetch_add(1, Ordering::Relaxed);
                    }
                }
                if exporter.as_ref().map(|e| &e.settings) != route.otlp.as_ref() {
                    reconfigure_exporter(&mut exporter, route.otlp.clone());
                }
                if let Some(e) = &mut exporter {
                    e.observe(&event);
                    if e.pending() >= e.settings.max_batch {
                        e.flush();
                    }
                }
            }
            Ok(Msg::Flush(done)) => {
                if let Some(e) = &mut exporter {
                    e.flush();
                }
                let _ = done.send(());
            }
            Ok(Msg::Stop(done)) => {
                if let Some(e) = &mut exporter {
                    e.close_open_turns();
                    e.flush();
                }
                let _ = done.send(());
                return;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if let Some(e) = &mut exporter {
                    e.flush();
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                if let Some(e) = &mut exporter {
                    e.close_open_turns();
                    e.flush();
                }
                return;
            }
        }
    }
}

fn unix_ms(time: SystemTime) -> i64 {
    time.duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn unix_ns(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

fn record_stats(db: &mut crate::stats::Db, event: &Event) -> Result<()> {
    match event {
        Event::Request(r) => db.record_request(&crate::stats::RequestRecord {
            ts_ms: unix_ms(r.end),
            session: r.session.clone(),
            project: r.project.clone(),
            model: r.model.clone(),
            input: r.input.unwrap_or(0),
            output: r.output.unwrap_or(0),
            cache_read: r.cache_read.unwrap_or(0),
            cache_write: r.cache_write.unwrap_or(0),
            reasoning: r.reasoning.unwrap_or(0),
            reported: r.input.is_some() && r.output.is_some(),
            cost_usd: r.cost_usd,
            duration_ms: r.duration.as_millis() as u64,
            finish_reason: r.finish_reason.clone(),
            error: r.error,
            wire: r.wire.as_ref().map(|w| crate::stats::WireRecord {
                transport: if w.chained {
                    format!("{}_chained", w.route.unwrap_or(w.transport))
                } else {
                    w.route.unwrap_or(w.transport).into()
                },
                invalidation: w.invalidation.into(),
                common_prompt_bytes: w.common_prompt_bytes as u64,
                prompt_bytes: w.prompt_bytes as u64,
                changed_part: w.changed_part.map(str::to_owned),
            }),
            billing: r.billing.map(|billing| billing.label().to_owned()),
            first_output_ms: r.first_output.map(|d| d.as_millis() as u64),
            effort: r.effort.clone(),
            failure: r.failure.clone(),
        }),
        Event::Tool(t) => db.record_tool(&crate::stats::ToolRecord {
            facts: t.facts.clone(),
            status: Some(t.status),
            ts_ms: unix_ms(t.end),
            session: t.session.clone(),
            project: t.project.clone(),
            tool: t.tool.clone(),
            duration_ms: t.duration.as_millis() as u64,
            error: t.error,
            error_class: t.error_class.map(str::to_owned),
        }),
        Event::Turn(t) => db.record_turn(&crate::stats::TurnRecord {
            ts_ms: unix_ms(t.end),
            session: t.session.clone(),
            project: t.project.clone(),
            outcome: t.outcome.clone(),
            steps: t.steps,
            duration_ms: t.duration.as_millis() as u64,
            interrupted: t.interrupted,
            error_class: t.error_class.clone(),
            changed_files: t.changed_files,
        }),
        Event::Feedback(f) => db.record_feedback(&crate::stats::FeedbackRecord {
            ts_ms: unix_ms(f.end),
            session: f.session.clone(),
            project: f.project.clone(),
            kind: f.kind.as_str().to_owned(),
            turns: f.turns,
        }),
        Event::WorkerSession(s) => db.record_worker_session(&s.session, &s.agent, unix_ms(s.end)),
    }
}

// ---------------------------------------------------------------- OTLP settings

#[derive(Debug, Clone, PartialEq)]
pub struct OtlpSettings {
    traces_url: Option<String>,
    metrics_url: Option<String>,
    logs_url: Option<String>,
    headers: Vec<(String, String)>,
    resource: Vec<(String, String)>,
    flush: Duration,
    max_batch: usize,
    timeout: Duration,
}

impl OtlpSettings {
    /// None when export is disabled or no usable endpoint is configured.
    pub fn resolve(config: &TelemetryConfig) -> Option<Self> {
        Self::resolve_with(config, |name| {
            std::env::var(name).ok().filter(|v| !v.trim().is_empty())
        })
    }

    fn resolve_with(
        config: &TelemetryConfig,
        env: impl Fn(&str) -> Option<String>,
    ) -> Option<Self> {
        if !config.enabled {
            return None;
        }
        let base = config
            .endpoint
            .clone()
            .or_else(|| env("OTEL_EXPORTER_OTLP_ENDPOINT"))
            .map(|base| base.trim().trim_end_matches('/').to_owned());
        let signal = |on: bool, var: &str, path: &str| -> Option<String> {
            if !on {
                return None;
            }
            let url = env(var).or_else(|| base.as_ref().map(|base| format!("{base}{path}")))?;
            validate_endpoint(&url).ok().map(|_| url)
        };
        let traces_url = signal(
            config.traces,
            "OTEL_EXPORTER_OTLP_TRACES_ENDPOINT",
            "/v1/traces",
        );
        let metrics_url = signal(
            config.metrics,
            "OTEL_EXPORTER_OTLP_METRICS_ENDPOINT",
            "/v1/metrics",
        );
        let logs_url = signal(config.logs, "OTEL_EXPORTER_OTLP_LOGS_ENDPOINT", "/v1/logs");
        if traces_url.is_none() && metrics_url.is_none() && logs_url.is_none() {
            return None;
        }
        let mut headers: Vec<(String, String)> = env("OTEL_EXPORTER_OTLP_HEADERS")
            .map(|raw| parse_pairs(&raw))
            .unwrap_or_default();
        for (name, value) in &config.headers {
            headers.retain(|(existing, _)| !existing.eq_ignore_ascii_case(name));
            headers.push((name.clone(), value.clone()));
        }
        let mut resource = vec![
            (
                "service.name".to_owned(),
                env("OTEL_SERVICE_NAME").unwrap_or_else(|| config.service_name.clone()),
            ),
            (
                "service.version".to_owned(),
                env!("CARGO_PKG_VERSION").to_owned(),
            ),
            ("process.pid".to_owned(), std::process::id().to_string()),
        ];
        for (key, value) in env("OTEL_RESOURCE_ATTRIBUTES")
            .map(|raw| parse_pairs(&raw))
            .unwrap_or_default()
        {
            if key == "service.name" && env("OTEL_SERVICE_NAME").is_some() {
                continue;
            }
            resource.retain(|(existing, _)| existing != &key);
            resource.push((key, value));
        }
        Some(Self {
            traces_url,
            metrics_url,
            logs_url,
            headers,
            resource,
            flush: Duration::from_secs(config.flush_interval_secs.clamp(1, 86400)),
            max_batch: config.max_batch.max(1),
            timeout: Duration::from_secs(config.timeout_secs.max(1)),
        })
    }
}

/// `OTEL_*` list syntax: `key=value,key2=value2` with percent-encoded values.
fn parse_pairs(raw: &str) -> Vec<(String, String)> {
    raw.split(',')
        .filter_map(|pair| {
            let (key, value) = pair.split_once('=')?;
            let key = key.trim();
            (!key.is_empty()).then(|| {
                (
                    key.to_owned(),
                    crate::stats::server::percent_decode(value.trim()),
                )
            })
        })
        .collect()
}

fn validate_endpoint(url: &str) -> Result<()> {
    let parsed = url::Url::parse(url).with_context(|| format!("invalid OTLP endpoint {url:?}"))?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        bail!("OTLP endpoint must be an http(s) URL with a host");
    }
    Ok(())
}

// ---------------------------------------------------------------- OTLP exporter

const SCOPE: &str = "dial.agent";
const TOKEN_BOUNDS: &[f64] = &[
    1.0, 4.0, 16.0, 64.0, 256.0, 1024.0, 4096.0, 16384.0, 65536.0, 262144.0, 1048576.0, 4194304.0,
    16777216.0, 67108864.0,
];
const SECONDS_BOUNDS: &[f64] = &[
    0.01, 0.02, 0.04, 0.08, 0.16, 0.32, 0.64, 1.28, 2.56, 5.12, 10.24, 20.48, 40.96, 81.92,
];
const MS_BOUNDS: &[f64] = &[
    1.0, 5.0, 10.0, 25.0, 50.0, 100.0, 250.0, 500.0, 1000.0, 2500.0, 5000.0, 10000.0, 30000.0,
    60000.0, 300000.0,
];

/// (name, unit, description, histogram bounds or None for a monotonic delta sum, double-valued sum)
type MetricSpec = (
    &'static str,
    &'static str,
    &'static str,
    Option<&'static [f64]>,
    bool,
);

/// Every metric the exporter emits.
const METRICS: &[MetricSpec] = &[
    (
        "dial.agent.execution.facts",
        "{fact}",
        "Independent execution facts observed.",
        None,
        false,
    ),
    (
        "dial.agent.output.bytes",
        "By",
        "Output bytes by accounting dimension.",
        None,
        false,
    ),
    (
        "dial.agent.integration.state_changes",
        "{change}",
        "Integration health transitions during a call.",
        None,
        false,
    ),
    (
        "dial.agent.telemetry.loss",
        "{loss}",
        "Telemetry dropped or failed by sink.",
        None,
        false,
    ),
    (
        "gen_ai.client.token.usage",
        "{token}",
        "Token usage reported by GenAI chat calls.",
        Some(TOKEN_BOUNDS),
        false,
    ),
    (
        "gen_ai.client.operation.duration",
        "s",
        "GenAI chat call duration.",
        Some(SECONDS_BOUNDS),
        false,
    ),
    (
        "dial.agent.chat.cost.usd",
        "USD",
        "Observed API cost for priced chat calls.",
        None,
        true,
    ),
    (
        "dial.agent.chat.calls",
        "{call}",
        "Chat calls completed.",
        None,
        false,
    ),
    (
        "dial.agent.tool.calls",
        "{call}",
        "Tool calls completed.",
        None,
        false,
    ),
    (
        "dial.agent.tool.duration",
        "ms",
        "Tool call latency.",
        Some(MS_BOUNDS),
        false,
    ),
    (
        "dial.agent.runs",
        "{run}",
        "Completed agent turns.",
        None,
        false,
    ),
    (
        "dial.agent.steps",
        "{step}",
        "Agent loop steps completed inside turns.",
        None,
        false,
    ),
    (
        "dial.agent.errors",
        "{error}",
        "Errors observed in chat and tool execution.",
        None,
        false,
    ),
];

type Attrs = Vec<(&'static str, String)>;

#[derive(Debug, Clone)]
struct Hist {
    count: u64,
    sum: f64,
    min: f64,
    max: f64,
    buckets: Vec<u64>,
}

impl Hist {
    fn new(bounds: &[f64]) -> Self {
        Self {
            count: 0,
            sum: 0.0,
            min: f64::INFINITY,
            max: f64::NEG_INFINITY,
            buckets: vec![0; bounds.len() + 1],
        }
    }
    fn record(&mut self, bounds: &[f64], value: f64) {
        self.count += 1;
        self.sum += value;
        self.min = self.min.min(value);
        self.max = self.max.max(value);
        // Bucket i covers (bounds[i-1], bounds[i]]; the last bucket is (bounds[last], +inf).
        let index = bounds
            .iter()
            .position(|bound| value <= *bound)
            .unwrap_or(bounds.len());
        self.buckets[index] += 1;
    }
}

struct TurnSpan {
    trace: u128,
    span: u64,
    start_ns: u64,
}

struct Exporter {
    settings: OtlpSettings,
    agent: ureq::Agent,
    next_flush: Instant,
    spans: Vec<Value>,
    logs: Vec<Value>,
    window_start_ns: u64,
    sums: BTreeMap<(&'static str, Attrs), f64>,
    hists: BTreeMap<(&'static str, Attrs), Hist>,
    turns: HashMap<String, TurnSpan>,
    losses: LossCounters,
    #[cfg(test)]
    last_error: Option<String>,
}

fn nonzero_u128() -> u128 {
    loop {
        let id = rand::random::<u128>();
        if id != 0 {
            return id;
        }
    }
}

fn nonzero_u64() -> u64 {
    loop {
        let id = rand::random::<u64>();
        if id != 0 {
            return id;
        }
    }
}

fn attr_value(value: &Value) -> Value {
    match value {
        Value::Bool(b) => json!({"boolValue": b}),
        Value::Number(n) if n.is_i64() || n.is_u64() => json!({"intValue": n.to_string()}),
        Value::Number(n) => json!({"doubleValue": n.as_f64().unwrap_or(0.0)}),
        Value::String(s) => json!({"stringValue": s}),
        other => json!({"stringValue": other.to_string()}),
    }
}

/// OTLP/JSON `KeyValue` list; nulls are omitted.
fn attributes(pairs: &[(&str, Value)]) -> Value {
    Value::Array(
        pairs
            .iter()
            .filter(|(_, value)| !value.is_null())
            .map(|(key, value)| json!({"key": key, "value": attr_value(value)}))
            .collect(),
    )
}

fn next_flush(interval: Duration) -> Instant {
    let now = Instant::now();
    // Also guard direct callers that did not pass through configuration validation.
    now.checked_add(interval.min(Duration::from_secs(86400)))
        .unwrap_or(now)
}

impl Exporter {
    fn new(settings: OtlpSettings) -> Self {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(settings.timeout))
            .build()
            .into();
        Self {
            next_flush: next_flush(settings.flush),
            settings,
            agent,
            spans: Vec::new(),
            logs: Vec::new(),
            window_start_ns: unix_ns(SystemTime::now()),
            sums: BTreeMap::new(),
            hists: BTreeMap::new(),
            turns: HashMap::new(),
            losses: LossCounters {
                ingress: 0,
                export: 0,
                stats: 0,
                control: 0,
            },
            #[cfg(test)]
            last_error: None,
        }
    }

    fn pending(&self) -> usize {
        self.spans.len() + self.logs.len()
    }

    fn add(&mut self, name: &'static str, attrs: Attrs, value: f64) {
        *self.sums.entry((name, attrs)).or_insert(0.0) += value;
    }

    fn histogram(&mut self, name: &'static str, attrs: Attrs, value: f64) {
        let bounds = METRICS
            .iter()
            .find(|m| m.0 == name)
            .and_then(|m| m.3)
            .unwrap_or(&[]);
        self.hists
            .entry((name, attrs))
            .or_insert_with(|| Hist::new(bounds))
            .record(bounds, value);
    }

    /// The open turn span for this session, created on its first event.
    fn turn_for(&mut self, session: &str, start_ns: u64) -> (u128, u64) {
        let turn = self
            .turns
            .entry(session.to_owned())
            .or_insert_with(|| TurnSpan {
                trace: nonzero_u128(),
                span: nonzero_u64(),
                start_ns,
            });
        turn.start_ns = turn.start_ns.min(start_ns);
        (turn.trace, turn.span)
    }

    fn observe(&mut self, event: &Event) {
        let end_ns = unix_ns(event.end());
        let start_ns =
            end_ns.saturating_sub(u64::try_from(event.duration().as_nanos()).unwrap_or(u64::MAX));
        match event {
            Event::Request(r) => {
                let (trace, parent) = self.turn_for(&r.session, start_ns);
                let span = nonzero_u64();
                let base: Attrs = vec![
                    ("gen_ai.operation.name", "chat".into()),
                    ("gen_ai.request.model", r.model.clone()),
                ];
                if r.error {
                    let mut attrs = base.clone();
                    attrs.push(("error.type", "chat".into()));
                    self.add("dial.agent.errors", attrs.clone(), 1.0);
                    self.histogram(
                        "gen_ai.client.operation.duration",
                        attrs,
                        r.duration.as_secs_f64(),
                    );
                } else {
                    for (kind, value) in [
                        ("input", r.input),
                        ("output", r.output),
                        ("cache_read_input", r.cache_read),
                        ("cache_write_input", r.cache_write),
                        ("reasoning_output", r.reasoning),
                    ] {
                        if let Some(value) = value.filter(|v| *v > 0) {
                            let mut attrs = base.clone();
                            attrs.push(("gen_ai.token.type", kind.into()));
                            self.histogram("gen_ai.client.token.usage", attrs, value as f64);
                        }
                    }
                    self.histogram(
                        "gen_ai.client.operation.duration",
                        base.clone(),
                        r.duration.as_secs_f64(),
                    );
                    if let Some(cost) = r.cost_usd.filter(|c| *c > 0.0) {
                        self.add("dial.agent.chat.cost.usd", base.clone(), cost);
                    }
                    let mut attrs = base;
                    attrs.push(("gen_ai.response.finish_reason", r.finish_reason.clone()));
                    self.add("dial.agent.chat.calls", attrs, 1.0);
                }
                if self.settings.traces_url.is_some() {
                    let attrs = attributes(&[
                        ("gen_ai.operation.name", json!("chat")),
                        ("gen_ai.request.model", json!(r.model)),
                        ("gen_ai.usage.input_tokens", json!(r.input)),
                        ("gen_ai.usage.output_tokens", json!(r.output)),
                        ("gen_ai.usage.cache_read_input_tokens", json!(r.cache_read)),
                        (
                            "gen_ai.usage.cache_creation_input_tokens",
                            json!(r.cache_write),
                        ),
                        ("gen_ai.usage.reasoning_tokens", json!(r.reasoning)),
                        ("gen_ai.response.finish_reasons", json!(r.finish_reason)),
                        ("dial.chat.tool_calls", json!(r.tool_calls)),
                        ("dial.chat.cost_usd", json!(r.cost_usd)),
                        ("session.id", json!(r.session)),
                        (
                            "error.type",
                            if r.error { json!("chat") } else { Value::Null },
                        ),
                    ]);
                    self.spans.push(span_json(SpanRecord {
                        trace,
                        span,
                        parent: Some(parent),
                        name: &format!("chat {}", r.model),
                        kind: 3,
                        start_ns,
                        end_ns,
                        attributes: attrs,
                        error: r.error,
                    }));
                }
                if r.error && self.settings.logs_url.is_some() {
                    self.logs.push(log_json(
                        end_ns,
                        17,
                        "ERROR",
                        "chat request failed",
                        "dial.chat.failed",
                        attributes(&[
                            ("gen_ai.request.model", json!(r.model)),
                            ("session.id", json!(r.session)),
                            ("dial.project", json!(r.project)),
                            (
                                "dial.chat.duration_ms",
                                json!(r.duration.as_millis() as u64),
                            ),
                        ]),
                        Some((trace, span)),
                    ));
                }
            }
            Event::Tool(t) => {
                let (trace, parent) = self.turn_for(&t.session, start_ns);
                let status = t.status.as_str();
                for (key, value) in t.facts.labels() {
                    self.add("dial.agent.execution.facts", vec![(key, value)], 1.0);
                }
                for (dimension, bytes) in [
                    ("original", t.facts.original_bytes),
                    ("retained", t.facts.retained_bytes),
                    ("omitted", t.facts.omitted_bytes),
                    ("presented", t.facts.presented_bytes),
                ] {
                    if let Some(bytes) = bytes {
                        self.add(
                            "dial.agent.output.bytes",
                            vec![("dial.output.dimension", dimension.into())],
                            bytes as f64,
                        );
                    }
                }
                if t.facts.state_changes > 0 {
                    self.add(
                        "dial.agent.integration.state_changes",
                        vec![],
                        t.facts.state_changes as f64,
                    );
                }
                self.add(
                    "dial.agent.tool.calls",
                    vec![
                        ("gen_ai.tool.name", t.tool.clone()),
                        ("dial.tool.status", status.into()),
                    ],
                    1.0,
                );
                self.histogram(
                    "dial.agent.tool.duration",
                    vec![("gen_ai.tool.name", t.tool.clone())],
                    t.duration.as_secs_f64() * 1000.0,
                );
                if t.error {
                    self.add(
                        "dial.agent.errors",
                        vec![("error.type", "tool".into())],
                        1.0,
                    );
                }
                if self.settings.traces_url.is_some() {
                    let mut pairs = vec![
                        ("gen_ai.operation.name", json!("execute_tool")),
                        ("gen_ai.tool.name", json!(t.tool)),
                        ("dial.tool.status", json!(status)),
                        ("dial.tool.effects", json!(t.effects)),
                        ("session.id", json!(t.session)),
                    ];
                    pairs.extend(
                        t.facts
                            .labels()
                            .into_iter()
                            .map(|(key, value)| (key, json!(value))),
                    );
                    pairs.push((
                        "dial.integration.state_changes",
                        json!(t.facts.state_changes),
                    ));
                    pairs.push(("dial.output.omitted_bytes", json!(t.facts.omitted_bytes)));
                    let attrs = attributes(&pairs);
                    self.spans.push(span_json(SpanRecord {
                        trace,
                        span: nonzero_u64(),
                        parent: Some(parent),
                        name: &format!("execute_tool {}", t.tool),
                        kind: 1,
                        start_ns,
                        end_ns,
                        attributes: attrs,
                        error: t.error,
                    }));
                }
            }
            Event::Turn(t) => {
                let (trace, span) = self.turn_for(&t.session, start_ns);
                let opened = self
                    .turns
                    .remove(&t.session)
                    .map_or(start_ns, |turn| turn.start_ns);
                let failed = t.outcome == "failed";
                self.add(
                    "dial.agent.runs",
                    vec![("dial.agent.outcome", t.outcome.clone())],
                    1.0,
                );
                if t.steps > 0 {
                    self.add("dial.agent.steps", Vec::new(), t.steps as f64);
                }
                let pairs = [
                    ("gen_ai.operation.name", json!("invoke_agent")),
                    ("gen_ai.agent.name", json!("dial")),
                    ("dial.agent.outcome", json!(t.outcome)),
                    ("dial.agent.step_count", json!(t.steps)),
                    (
                        "dial.agent.duration_ms",
                        json!(t.duration.as_millis() as u64),
                    ),
                    ("dial.project", json!(t.project)),
                    ("session.id", json!(t.session)),
                ];
                if self.settings.traces_url.is_some() {
                    self.spans.push(span_json(SpanRecord {
                        trace,
                        span,
                        parent: None,
                        name: "invoke_agent dial",
                        kind: 1,
                        start_ns: opened.min(start_ns),
                        end_ns,
                        attributes: attributes(&pairs),
                        error: failed,
                    }));
                }
                if self.settings.logs_url.is_some() {
                    let (severity, text) = if failed { (17, "ERROR") } else { (9, "INFO") };
                    self.logs.push(log_json(
                        end_ns,
                        severity,
                        text,
                        "agent run completed",
                        "dial.agent.run.completed",
                        attributes(&pairs),
                        Some((trace, span)),
                    ));
                }
            }
            // Session attribution and user verdicts live in the stats database; they are not
            // spans or metrics.
            Event::Feedback(_) | Event::WorkerSession(_) => {}
        }
    }

    /// Turns still open at shutdown or export-target replacement are closed as interrupted so
    /// their child spans keep a parent.
    fn close_open_turns(&mut self) {
        let now = SystemTime::now();
        let open: Vec<(String, u64)> = self
            .turns
            .iter()
            .map(|(session, turn)| (session.clone(), turn.start_ns))
            .collect();
        for (session, start_ns) in open {
            let duration = Duration::from_nanos(unix_ns(now).saturating_sub(start_ns));
            self.observe(&Event::Turn(Turn {
                session,
                project: String::new(),
                outcome: "interrupted".into(),
                steps: 0,
                duration,
                interrupted: true,
                error_class: None,
                changed_files: 0,
                end: now,
            }));
        }
    }

    fn resource(&self) -> Value {
        json!({"attributes": Value::Array(self.settings.resource.iter()
            .map(|(key, value)| json!({"key": key, "value": {"stringValue": value}}))
            .collect())})
    }

    fn scope() -> Value {
        json!({"name": SCOPE, "version": env!("CARGO_PKG_VERSION")})
    }

    /// Drain buffered records into OTLP/JSON request bodies, one per enabled signal.
    fn take_payloads(&mut self, now_ns: u64) -> Vec<(String, Value)> {
        let mut out = Vec::new();
        let spans = std::mem::take(&mut self.spans);
        if let Some(url) = &self.settings.traces_url
            && !spans.is_empty()
        {
            out.push((
                url.clone(),
                json!({"resourceSpans": [{
                    "resource": self.resource(),
                    "scopeSpans": [{"scope": Self::scope(), "spans": spans}],
                }]}),
            ));
        }
        let logs = std::mem::take(&mut self.logs);
        if let Some(url) = &self.settings.logs_url
            && !logs.is_empty()
        {
            out.push((
                url.clone(),
                json!({"resourceLogs": [{
                    "resource": self.resource(),
                    "scopeLogs": [{"scope": Self::scope(), "logRecords": logs}],
                }]}),
            ));
        }
        let sums = std::mem::take(&mut self.sums);
        let hists = std::mem::take(&mut self.hists);
        let start = std::mem::replace(&mut self.window_start_ns, now_ns);
        if let Some(url) = &self.settings.metrics_url
            && (!sums.is_empty() || !hists.is_empty())
        {
            let mut metrics = Vec::new();
            for (name, unit, description, bounds, double) in METRICS {
                let point_attrs = |attrs: &Attrs| {
                    attributes(
                        &attrs
                            .iter()
                            .map(|(k, v)| (*k, json!(v)))
                            .collect::<Vec<_>>(),
                    )
                };
                if let Some(bounds) = bounds {
                    let points: Vec<Value> = hists
                        .iter()
                        .filter(|((metric, _), _)| metric == name)
                        .map(|((_, attrs), hist)| json!({
                            "attributes": point_attrs(attrs),
                            "startTimeUnixNano": start.to_string(),
                            "timeUnixNano": now_ns.to_string(),
                            "count": hist.count.to_string(),
                            "sum": hist.sum,
                            "min": hist.min,
                            "max": hist.max,
                            "bucketCounts": hist.buckets.iter().map(u64::to_string).collect::<Vec<_>>(),
                            "explicitBounds": bounds,
                        }))
                        .collect();
                    if !points.is_empty() {
                        metrics.push(
                            json!({"name": name, "unit": unit, "description": description,
                            "histogram": {"dataPoints": points, "aggregationTemporality": 1}}),
                        );
                    }
                } else {
                    let points: Vec<Value> = sums
                        .iter()
                        .filter(|((metric, _), _)| metric == name)
                        .map(|((_, attrs), value)| {
                            let mut point = json!({
                                "attributes": point_attrs(attrs),
                                "startTimeUnixNano": start.to_string(),
                                "timeUnixNano": now_ns.to_string(),
                            });
                            if *double {
                                point["asDouble"] = json!(value);
                            } else {
                                point["asInt"] = json!((value.round() as i64).to_string());
                            }
                            point
                        })
                        .collect();
                    if !points.is_empty() {
                        metrics.push(json!({"name": name, "unit": unit, "description": description,
                            "sum": {"dataPoints": points, "aggregationTemporality": 1, "isMonotonic": true}}));
                    }
                }
            }
            out.push((
                url.clone(),
                json!({"resourceMetrics": [{
                    "resource": self.resource(),
                    "scopeMetrics": [{"scope": Self::scope(), "metrics": metrics}],
                }]}),
            ));
        }
        out
    }

    fn flush(&mut self) {
        self.next_flush = next_flush(self.settings.flush);
        let losses = loss_counters();
        for (sink, now, before) in [
            ("ingress", losses.ingress, self.losses.ingress),
            ("export", losses.export, self.losses.export),
            ("stats", losses.stats, self.losses.stats),
            ("control", losses.control, self.losses.control),
        ] {
            if now > before {
                self.add(
                    "dial.agent.telemetry.loss",
                    vec![("dial.telemetry.sink", sink.into())],
                    (now - before) as f64,
                );
            }
        }
        self.losses = losses;
        for (url, body) in self.take_payloads(unix_ns(SystemTime::now())) {
            // Exports are best effort; a failed batch is dropped rather than growing without bound.
            let _result = self.post(&url, &body);
            if _result.is_err() {
                EXPORT_LOSS.fetch_add(1, Ordering::Relaxed);
            }
            #[cfg(test)]
            if let Err(error) = _result {
                self.last_error = Some(format!("{error:#}"));
            }
        }
    }

    fn post(&self, url: &str, body: &Value) -> Result<()> {
        let mut request = self
            .agent
            .post(url)
            .header("Content-Type", "application/json");
        for (name, value) in &self.settings.headers {
            request = request.header(name.as_str(), value.as_str());
        }
        let response = request
            .send(body.to_string())
            .map_err(|e| anyhow::anyhow!("OTLP export to {url} failed: {e}"))?;
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            bail!("OTLP export to {url} failed: HTTP {status}");
        }
        Ok(())
    }
}

fn hex(value: u128, bytes: usize) -> String {
    format!("{value:0width$x}", width = bytes * 2)
}

/// One OTLP span as recorded: identifiers, the operation, its time range and its outcome.
struct SpanRecord<'a> {
    trace: u128,
    span: u64,
    parent: Option<u64>,
    name: &'a str,
    kind: u8,
    start_ns: u64,
    end_ns: u64,
    attributes: Value,
    error: bool,
}

fn span_json(record: SpanRecord<'_>) -> Value {
    let SpanRecord {
        trace,
        span,
        parent,
        name,
        kind,
        start_ns,
        end_ns,
        attributes,
        error,
    } = record;
    json!({
        "traceId": hex(trace, 16),
        "spanId": hex(span as u128, 8),
        "parentSpanId": parent.map(|p| hex(p as u128, 8)).unwrap_or_default(),
        "name": name,
        "kind": kind,
        "startTimeUnixNano": start_ns.to_string(),
        "endTimeUnixNano": end_ns.max(start_ns).to_string(),
        "attributes": attributes,
        "status": if error { json!({"code": 2}) } else { json!({}) },
    })
}

fn log_json(
    time_ns: u64,
    severity: u8,
    severity_text: &str,
    body: &str,
    event_name: &str,
    attributes: Value,
    context: Option<(u128, u64)>,
) -> Value {
    let mut record = json!({
        "timeUnixNano": time_ns.to_string(),
        "observedTimeUnixNano": unix_ns(SystemTime::now()).to_string(),
        "severityNumber": severity,
        "severityText": severity_text,
        "body": {"stringValue": body},
        "eventName": event_name,
        "attributes": attributes,
    });
    if let Some((trace, span)) = context {
        record["traceId"] = json!(hex(trace, 16));
        record["spanId"] = json!(hex(span as u128, 8));
    }
    record
}

#[cfg(test)]
mod tests;
