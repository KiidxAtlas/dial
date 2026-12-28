//! Benchmark child protocol: every turn stays in one process/session, with bounded event capture.
use anyhow::{Context, Result, ensure};
use dial::benchmark::{
    AgentFailure, BenchmarkCase, ChildEvent, InflightProgress, MAX_TOOL_ERROR_DETAILS,
    PostCheckEnd, PostCheckTiming, RunMetrics, ToolErrorDetail, ToolTrace, WorkerCollaboration,
    WorkerExecution, failure_detail, response_sha256,
};
use dial_client::{Client, Message, RequestId};
use serde_json::{Value, json};
use std::{
    io::Read,
    path::Path,
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
struct ChildGuard(Child);
impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = dial::platform::process::kill_group(self.0.id());
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

const MAX_DIAGNOSTIC_BYTES: usize = 8 * 1024;

// Drain stderr without blocking the child or retaining unbounded provider diagnostics.
fn capture_diagnostics(mut stream: impl Read, captured: &Mutex<Vec<u8>>) {
    let mut buffer = [0; 4096];
    loop {
        match stream.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(count) => {
                let mut bytes = captured.lock().expect("diagnostic lock poisoned");
                let keep = count.min(MAX_DIAGNOSTIC_BYTES.saturating_sub(bytes.len()));
                bytes.extend_from_slice(&buffer[..keep]);
            }
        }
    }
}
/// Bounds on one wait. The wall deadline covers the whole case. The optional inactivity bound is
/// measured from the latest dispatch or meaningful progress (`RunMetrics::last_progress_at`), so
/// it applies to the first response as well as later silence. Whichever bound is earlier wins.
#[derive(Clone, Copy)]
struct Guard {
    wall: Option<Instant>,
    inactivity: Option<Duration>,
}

impl Guard {
    fn wall(deadline: Option<Instant>) -> Self {
        Self {
            wall: deadline,
            inactivity: None,
        }
    }

    /// The earliest bound in effect, and whether it is the inactivity bound.
    fn active(self, metrics: &RunMetrics) -> (Option<Instant>, bool) {
        let idle = self
            .inactivity
            .zip(metrics.last_progress_at)
            .map(|(limit, at)| at + limit);
        match (self.wall, idle) {
            (Some(wall), Some(idle)) if idle < wall => (Some(idle), true),
            (None, Some(idle)) => (Some(idle), true),
            (wall, _) => (wall, false),
        }
    }

    fn bound_error(self, inactivity: bool) -> anyhow::Error {
        match (inactivity, self.inactivity) {
            (true, Some(limit)) => anyhow::anyhow!(
                "benchmark RPC inactive: no meaningful progress for {} s",
                limit.as_secs()
            ),
            _ => anyhow::anyhow!("benchmark RPC timed out"),
        }
    }

    fn check(self, metrics: &RunMetrics) -> Result<()> {
        let (deadline, inactivity) = self.active(metrics);
        match deadline {
            Some(deadline) if Instant::now() >= deadline => Err(self.bound_error(inactivity)),
            _ => Ok(()),
        }
    }
}

fn wait_budget(guard: Guard, metrics: &RunMetrics) -> Duration {
    guard.active(metrics).0.map_or(Duration::MAX, |deadline| {
        deadline.saturating_duration_since(Instant::now())
    })
}

fn receive(client: &mut Client, guard: Guard, metrics: &RunMetrics) -> Result<Message> {
    guard.check(metrics)?;
    let message = client.poll(wait_budget(guard, metrics));
    guard.check(metrics)?;
    match message {
        Some(Message::ProtocolError(error)) => Err(error).context("invalid benchmark RPC frame"),
        Some(Message::Disconnected { .. }) | None if client.is_closed() => {
            anyhow::bail!("benchmark RPC closed")
        }
        Some(message) => Ok(message),
        None => Err(guard.bound_error(guard.active(metrics).1)),
    }
}

fn request(
    client: &mut Client,
    method: &str,
    params: Value,
    guard: Guard,
    metrics: &mut RunMetrics,
) -> Result<(RequestId, Value)> {
    guard
        .check(metrics)
        .with_context(|| format!("dispatching benchmark RPC {method}"))?;
    let id = client
        .request(method, params)
        .with_context(|| format!("dispatching benchmark RPC {method}"))?;
    let context = || format!("waiting for benchmark RPC {method} (request {})", id.get());
    // The silence window starts at dispatch, so a silent first response is bounded too.
    metrics.last_progress_at = Some(Instant::now());
    if method == "send" {
        metrics.stall_recorder.send_started_now();
    }
    let mut last_pass = None;
    let mut inference_nodes = std::collections::HashSet::new();
    let result = loop {
        let frame = match receive(client, guard, metrics).with_context(context) {
            Ok(Message::Event(event)) => event,
            Ok(Message::Response {
                id: received,
                result,
                ..
            }) if received == id => {
                break result.map_err(anyhow::Error::from).with_context(context);
            }
            Ok(_) => continue,
            Err(error) => break Err(error),
        };
        let event = &frame.body;
        if method == "send" && frame.request_id() == Some(id) {
            if event["event"] == "check_passed" {
                last_pass = Some((
                    Instant::now(),
                    event["open_declared_deliverables"].as_u64(),
                    inference_nodes.len(),
                ));
            } else if event["event"] == "state_node" {
                let node = &event["node"];
                if node["kind"] == "inference"
                    && node["parent"].is_null()
                    && node["result"]["phase"] == "running"
                    && let Some(id) = node["id"].as_str()
                {
                    inference_nodes.insert(id.to_owned());
                }
            }
        }
        observe(metrics, event);
    };
    if method == "send" {
        let outcome = result
            .as_ref()
            .ok()
            .and_then(|value| value["outcome"].as_str())
            // A settled send without an explicit outcome is a completed turn (see completed_turns).
            .or_else(|| result.as_ref().ok().map(|_| "completed"));
        metrics.stall_recorder.send_finished_now(outcome);
    }
    if let Some((mark, open_declared_deliverables, starts_at_pass)) = last_pass {
        metrics.post_check_timings.push(PostCheckTiming {
            send_id: id.get(),
            elapsed_ms: mark.elapsed().as_millis().min(u128::from(u64::MAX)) as u64,
            open_declared_deliverables,
            observed_model_starts_after_pass: Some((inference_nodes.len() - starts_at_pass) as u64),
            end: if result.is_ok() {
                PostCheckEnd::Reply
            } else {
                PostCheckEnd::RpcError
            },
        });
    }
    result.map(|value| (id, value))
}
/// The child's snapshots are cumulative, so the last one covers the case. It is complete only when
/// the run succeeded and every send reported a snapshot; with no snapshot the trace stays unknown.
fn tool_trace_for_run(
    snapshot: Option<&Value>,
    sends: u64,
    snapshots: u64,
    succeeded: bool,
) -> Option<ToolTrace> {
    let complete = succeeded && sends > 0 && snapshots == sends;
    ToolTrace::from_snapshot(snapshot?, complete)
}

/// Journey fixtures require an actual history rewrite, not a successful no-op maintenance call.
fn require_compaction(result: &Value) -> Result<()> {
    ensure!(
        result["compacted"] == true,
        "benchmark requested compaction but history was not compacted: {}",
        result["outcome"]
    );
    Ok(())
}

/// Completed RPC phases of one case, so a whole-case deadline names where its time went.
#[derive(Default)]
struct Phases {
    completed: Vec<(String, Duration)>,
    mark: Option<Instant>,
}

impl Phases {
    fn start(&mut self, now: Instant) {
        self.mark = Some(now);
    }

    fn done(&mut self, name: impl Into<String>, now: Instant) {
        let since = self.mark.map_or(Duration::ZERO, |mark| now - mark);
        self.completed.push((name.into(), since));
        self.mark = Some(now);
    }

    /// `case elapsed 95.2 s; completed: ready 3.1 s, send#1 40.0 s; pending for 52.1 s`.
    fn summary(&self, started: Instant, now: Instant) -> String {
        let completed = if self.completed.is_empty() {
            "none".to_owned()
        } else {
            self.completed
                .iter()
                .map(|(name, took)| format!("{name} {:.1} s", took.as_secs_f64()))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let pending = self.mark.unwrap_or(started);
        format!(
            "case elapsed {:.1} s; completed: {completed}; pending for {:.1} s",
            (now - started).as_secs_f64(),
            (now - pending).as_secs_f64()
        )
    }
}

/// Names where a stalled or timed-out case was last heard from: the last child event and the
/// live counts of any request still in flight. Live counts are a last observation, not totals.
fn activity_summary(metrics: &RunMetrics, now: Instant) -> String {
    let last = match &metrics.last_child_event {
        Some(event) => format!(
            "last child event {} {:.1} s earlier",
            event.kind,
            (now - event.at).as_secs_f64()
        ),
        None => "no child event observed".to_owned(),
    };
    match &metrics.inflight_progress {
        Some(progress) => format!(
            "{last}; in flight: {} phase, output tokens {}",
            progress.phase,
            progress
                .output_tokens
                .map_or_else(|| "unreported".to_owned(), |n| n.to_string())
        ),
        None => last,
    }
}

fn completed_turns(report: &Value, previous: u64) -> Result<u64> {
    let completed = report
        .pointer("/metrics/turns_completed")
        .and_then(Value::as_u64)
        .context("benchmark completion counter unavailable")?;
    let expected = match report["outcome"].as_str() {
        Some("answered") => Some(previous),
        Some("completed") | None => previous.checked_add(1),
        _ => None,
    };
    ensure!(
        expected == Some(completed),
        "agent stopped without completing the benchmark turn: {}",
        report["text"]
            .as_str()
            .unwrap_or("")
            .chars()
            .take(512)
            .collect::<String>()
    );
    Ok(completed)
}

/// Recovery state may describe the previous turn, so retain it separately from send reports.
fn retain_efficiency(metrics: &mut RunMetrics, state: &Value, send: Option<u64>) {
    let Some(report) = state.get("efficiency").filter(|value| !value.is_null()) else {
        return;
    };
    let observations = metrics
        .efficiency
        .get_or_insert_with(|| json!({"turns":[]}));
    if let Some(send) = send {
        observations["turns"]
            .as_array_mut()
            .expect("turn observations")
            .push(json!({"send":send,"report":report}));
    } else {
        observations["recovery_observation"] = report.clone();
    }
}

fn observe(m: &mut RunMetrics, event: &Value) {
    m.stall_recorder.observe_now(event);
    if let Some(kind) = event["event"].as_str() {
        m.last_child_event = Some(ChildEvent {
            kind: kind.to_owned(),
            at: Instant::now(),
        });
    }
    // Meaningful progress restarts the inactivity window. Keep-alives, notices and repeated
    // identical progress reports do not, so a hung child cannot reset its own bound.
    let progressed = match event["event"].as_str() {
        Some("text" | "reasoning") => event["delta"]
            .as_str()
            .is_some_and(|delta| !delta.is_empty()),
        Some("tool_call" | "tool_result" | "tool_output" | "usage" | "check_passed") => true,
        _ => false,
    };
    if progressed {
        m.last_progress_at = Some(Instant::now());
    }
    match event["event"].as_str() {
        Some("usage") => {
            // A usage report closes the in-flight request, so its live counts no longer apply.
            m.inflight_progress = None;
            if let (Some(prompt), Some(output)) = (
                event["prompt_tokens"].as_u64(),
                event["output_tokens"].as_u64(),
            ) {
                m.token_usage_observed = true;
                m.prompt_tokens = m.prompt_tokens.saturating_add(prompt);
                m.output_tokens = m.output_tokens.saturating_add(output);
            } else {
                m.token_usage_incomplete = true;
            }
        }
        Some("model_progress") => {
            // A live observation of the request in flight. Its counts are not usage: they
            // are kept beside the totals, never summed into them.
            let next: Option<InflightProgress> =
                serde_json::from_value(event["progress"].clone()).ok();
            if next.is_some() && next != m.inflight_progress {
                m.last_progress_at = Some(Instant::now());
            }
            m.inflight_progress = next;
        }
        Some("cached_usage") => {
            m.cached_tokens += event["read_tokens"].as_u64().unwrap_or(0);
        }
        Some("reasoning_usage") => m.reasoning_tokens += event["tokens"].as_u64().unwrap_or(0),
        Some("tool_result") => {
            m.tool_calls += 1;
            if event["is_error"] == true {
                m.tool_errors += 1;
                if m.tool_error_details.len() < MAX_TOOL_ERROR_DETAILS
                    && let Some(text) = event["text"].as_str()
                {
                    m.tool_error_details.push(ToolErrorDetail {
                        tool: event["name"].as_str().unwrap_or("unknown").to_owned(),
                        error: failure_detail(text, ""),
                    });
                }
            }
            match event["name"].as_str() {
                Some("artifact_search") => m.artifacts_retrieved += 1,
                Some("read")
                    if event["text"]
                        .as_str()
                        .is_some_and(|text| text.starts_with("[artifact://")) =>
                {
                    m.artifacts_retrieved += 1
                }
                Some("tool_load") => m.dynamic_tools_used += 1,
                _ => {}
            }
            if event["text"]
                .as_str()
                .is_some_and(|t| t.starts_with("invalid tool call"))
            {
                m.tool_contract_errors += 1;
            }
        }
        Some("notice")
            if event["message"]
                .as_str()
                .is_some_and(|t| t.contains("output limit") && t.contains("retry")) =>
        {
            m.truncated_recoveries += 1;
        }
        _ => {}
    }
}

/// Runtime-wide usage from the child's `state` snapshot (`usage.total.all`): the main agent,
/// workers and every purpose. Counters are read by name, so additive snapshot fields are ignored.
struct Ledger {
    input: u64,
    output: u64,
    cache_read: u64,
    reasoning: u64,
    requests: u64,
    reported: u64,
    /// No unreported attempts, and every successful request carried usage.
    complete: bool,
    cost: Option<f64>,
    cost_complete: bool,
    groups: Value,
}

fn read_ledger(state: &Value) -> Option<Ledger> {
    let all = state.pointer("/usage/total/all")?;
    let count = |name: &str| all.get(name).and_then(Value::as_u64);
    let successful = count("successful_requests")?;
    let settled = successful.checked_add(count("failed_requests")?)?;
    let reported = count("reported_responses")?;
    let unreported = count("unreported_attempts")?;
    Some(Ledger {
        input: count("input")?,
        output: count("output")?,
        cache_read: count("cache_read")?,
        reasoning: count("reasoning")?,
        requests: count("requests")?,
        reported,
        complete: unreported == 0 && reported >= successful && settled == count("requests")?,
        cost: all.get("observed_cost_usd").and_then(Value::as_f64),
        cost_complete: all.get("cost_coverage").and_then(Value::as_str) == Some("observed_priced"),
        groups: state.pointer("/usage/total")?.clone(),
    })
}

/// Replaces the per-case counters with the runtime ledger, so main-agent usage events are never
/// added to it. A missing ledger leaves coverage unknown instead of keeping a main-only lower bound.
fn apply_ledger(metrics: &mut RunMetrics, ledger: Option<Ledger>) {
    let Some(ledger) = ledger else {
        metrics.token_usage_incomplete = true;
        return;
    };
    metrics.prompt_tokens = ledger.input;
    metrics.output_tokens = ledger.output;
    metrics.cached_tokens = ledger.cache_read;
    metrics.reasoning_tokens = ledger.reasoning;
    metrics.requests = ledger.requests;
    metrics.runtime_usage = Some(ledger.groups);
    metrics.observed_cost_usd = ledger.cost;
    metrics.observed_cost_complete = ledger.cost_complete;
    metrics.token_usage_observed = ledger.reported > 0;
    metrics.token_usage_incomplete = !ledger.complete;
}

/// The canonical terminal phases serialized by the runtime. Any other value, including a missing or
/// corrupt phase, is not terminal, so it can never certify a worker as complete.
fn terminal_phase(phase: &str) -> bool {
    matches!(
        phase,
        "completed"
            | "answered"
            | "blocked"
            | "needs_input"
            | "incomplete"
            | "failed"
            | "interrupted"
    )
}

/// Sums worker counters from the child's `state.tree` (`kind == "worker"`). A node without a
/// counter, or a terminal node without elapsed time, makes that total unknown instead of zero. A
/// node without a terminal phase counts as running, so partial counters never look complete.
fn read_worker_execution(state: &Value) -> Option<WorkerExecution> {
    fn add(total: &mut Option<u64>, value: Option<u64>) {
        *total = total
            .zip(value)
            .map(|(sum, value)| sum.saturating_add(value));
    }
    let nodes = state.get("tree")?.as_array()?;
    let mut execution = WorkerExecution {
        workers: 0,
        running: 0,
        tool_starts: Some(0),
        model_steps: Some(0),
        elapsed_ms: Some(0),
        collaboration: None,
    };
    for node in nodes.iter().filter(|node| node["kind"] == "worker") {
        execution.workers += 1;
        let data = &node["result"]["data"];
        let terminal = node["result"]["phase"].as_str().is_some_and(terminal_phase);
        if !terminal {
            execution.running += 1;
        }
        add(&mut execution.tool_starts, data["tools"].as_u64());
        add(&mut execution.model_steps, data["steps"].as_u64());
        add(
            &mut execution.elapsed_ms,
            terminal.then(|| data["elapsed_ms"].as_u64()).flatten(),
        );
        let counters = &data["collaboration"];
        if terminal && counters.is_object() {
            let total = execution
                .collaboration
                .get_or_insert_with(WorkerCollaboration::default);
            let field = |name: &str| counters[name].as_u64().unwrap_or(0);
            total.workers += 1;
            total.checks_run += field("checks_run");
            total.checks_reused += field("checks_reused");
            total.duplicate_checks += field("duplicate_checks");
            total.claim_overlaps += field("claim_overlaps");
            total.posts += field("posts");
            total.relayed += field("relayed");
            total.input_wait_ms += data["input_wait_ms"].as_u64().unwrap_or(0);
        }
    }
    Some(execution)
}

fn configure_subscription_auth(command: &mut Command, auth_home: Option<&Path>) -> Result<()> {
    // An ambient override must never opt a benchmark into shared credentials implicitly.
    let key = dial::config::paths::SUBSCRIPTION_AUTH_HOME;
    command.env_remove(key);
    if let Some(home) = auth_home {
        let home = std::fs::canonicalize(home)
            .context("opening benchmark subscription authentication store")?;
        command.env(key, home);
    }
    Ok(())
}

pub fn run(
    executable: &Path,
    user_home: &Path,
    case: &BenchmarkCase,
    workspace: &Path,
    auth_home: Option<&Path>,
) -> Result<RunMetrics> {
    run_configured(
        executable,
        user_home,
        case,
        workspace,
        CaseLimits {
            wall_secs: 600,
            inactivity_secs: 0,
        },
        None,
        auth_home,
    )
}

/// Wall and inactivity bounds for one case. Zero disables a bound; wall 0 means unlimited.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CaseLimits {
    pub wall_secs: u64,
    pub inactivity_secs: u64,
}

/// Runs one case in a persistent child. A failed run returns [`AgentFailure`], carrying the
/// metrics observed before the failure and a redacted, bounded reason with child diagnostics.
pub fn run_configured(
    executable: &Path,
    user_home: &Path,
    case: &BenchmarkCase,
    workspace: &Path,
    limits: CaseLimits,
    adapter: Option<&Path>,
    auth_home: Option<&Path>,
) -> Result<RunMetrics> {
    let CaseLimits {
        wall_secs: timeout_secs,
        inactivity_secs,
    } = limits;
    ensure!(
        timeout_secs <= 600,
        "benchmark timeout must be 0 (unlimited) or 1..=600 seconds"
    );
    ensure!(
        inactivity_secs <= 600 && (timeout_secs == 0 || inactivity_secs <= timeout_secs),
        "benchmark inactivity limit must be 0 (off) or 1..=600 seconds, no longer than the timeout"
    );
    let started = Instant::now();
    let deadline = (timeout_secs != 0).then(|| started + Duration::from_secs(timeout_secs));
    // Opt-in silence bound, separate from the wall deadline. It stays off unless configured.
    let guard = Guard {
        wall: deadline,
        inactivity: (inactivity_secs != 0).then(|| Duration::from_secs(inactivity_secs)),
    };
    let mut command = Command::new(executable);
    command
        .args(["rpc", "--yes", "--sandbox", "dev"])
        .arg("--dir")
        .arg(workspace)
        .env("DIAL_HOME", user_home)
        .env("HF_HUB_OFFLINE", "1")
        .env("TRANSFORMERS_OFFLINE", "1")
        // Integration benchmarks must not attach to an ambient operator browser via env overrides.
        .env("DIAL_BROWSER_CMUX", "0")
        .env("DIAL_BROWSER_RELAY", "0")
        .env_remove("DIAL_BENCHMARK_ADAPTER")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    configure_subscription_auth(&mut command, auth_home)?;
    if let Some(adapter) = adapter {
        command.env("DIAL_BENCHMARK_ADAPTER", adapter);
    }
    // One launch deadline covers every turn in this child. The parent's monotonic
    // deadline remains authoritative, including time spent starting the process.
    if let Some(deadline) = deadline {
        let remaining = deadline.saturating_duration_since(Instant::now());
        ensure!(
            !remaining.is_zero(),
            "benchmark RPC timed out before launch"
        );
        command
            .arg("--max-time")
            .arg(remaining.as_secs_f64().to_string());
    }
    let mut child = ChildGuard(
        dial::platform::process::spawn_group(&mut command)
            .context("starting persistent benchmark child")?,
    );
    let input = child
        .0
        .stdin
        .take()
        .context("benchmark stdin unavailable")?;
    let stdout = child
        .0
        .stdout
        .take()
        .context("benchmark stdout unavailable")?;
    let stderr = child
        .0
        .stderr
        .take()
        .context("benchmark stderr unavailable")?;
    let diagnostics = Arc::new(Mutex::new(Vec::new()));
    let captured = diagnostics.clone();
    let diagnostic_reader = thread::spawn(move || capture_diagnostics(stderr, &captured));
    // Keep the cumulative per-case wire budget in addition to the client's frame and queue limits.
    let stdout = stdout.take(32 * 1024 * 1024);
    let mut metrics = RunMetrics {
        last_progress_at: Some(started),
        ..RunMetrics::default()
    };
    metrics.stall_recorder.start(started);
    let mut ledger_read = false;
    let mut trace_snapshot: Option<Value> = None;
    let (mut trace_sends, mut trace_snapshots) = (0u64, 0u64);
    let mut phases = Phases::default();
    phases.start(started);
    let mut connection = None;
    let result = (|| -> Result<()> {
        guard.check(&metrics)?;
        let connected = Client::connect_stdio(input, stdout, wait_budget(guard, &metrics));
        guard.check(&metrics)?;
        let client = connection.insert(connected.context("benchmark RPC initialization failed")?);
        phases.done("ready", Instant::now());
        if !case.context_messages.is_empty() {
            let (id, _) = request(
                client,
                "seed_context",
                json!({"messages":case.context_messages}),
                guard,
                &mut metrics,
            )?;
            phases.done(format!("seed_context#{}", id.get()), Instant::now());
        }
        for (prompt, compact) in std::iter::once((case.prompt.as_str(), false)).chain(
            case.turns
                .iter()
                .map(|t| (t.prompt.as_str(), t.compact_before)),
        ) {
            if compact {
                let (id, compacted) = request(
                    client,
                    "compact",
                    json!({"keep_recent_tokens":0}),
                    guard,
                    &mut metrics,
                )?;
                require_compaction(&compacted)?;
                phases.done(format!("compact#{}", id.get()), Instant::now());
            }
            trace_sends += 1;
            let (id, report) =
                request(client, "send", json!({"text":prompt}), guard, &mut metrics)?;
            phases.done(format!("send#{}", id.get()), Instant::now());
            retain_efficiency(&mut metrics, &report, Some(trace_sends));
            ensure!(
                report["interrupted"] != true
                    && report["text"]
                        .as_str()
                        .is_some_and(|t| !t.trim().is_empty()),
                "benchmark turn interrupted or empty"
            );
            metrics.turns_completed = completed_turns(&report, metrics.turns_completed)?;
            metrics.last_turn_completed = report["outcome"]
                .as_str()
                .map(|outcome| outcome == "completed");
            metrics.response_sha256 = report["text"].as_str().map(response_sha256);
            metrics.final_response = report["text"].as_str().map(str::to_owned);
            if let Some(speculation) = report.get("speculation") {
                for (name, target) in [
                    ("started", &mut metrics.speculative_preparations),
                    ("reused", &mut metrics.speculative_reuses),
                    ("discarded", &mut metrics.speculative_discards),
                    ("preparation_ms", &mut metrics.speculative_preparation_ms),
                ] {
                    if let Some(value) = speculation[name].as_u64() {
                        *target = value;
                    }
                }
            }
            if let Some(v) = report.get("metrics") {
                for (name, target) in [
                    ("tool_contract_errors", &mut metrics.tool_contract_errors),
                    ("compactions", &mut metrics.compactions),
                    ("artifacts_retrieved", &mut metrics.artifacts_retrieved),
                    ("dynamic_tools_used", &mut metrics.dynamic_tools_used),
                    ("truncated_recoveries", &mut metrics.truncated_recoveries),
                    ("reasoning_tokens", &mut metrics.reasoning_tokens),
                    ("cached_tokens", &mut metrics.cached_tokens),
                ] {
                    if let Some(n) = v[name].as_u64() {
                        *target = n;
                    }
                }
            }
            if let Some(n) = report
                .pointer("/metrics/repair_attempts")
                .and_then(Value::as_u64)
            {
                metrics.repair_attempts = Some(n);
            }
            if let Some(snapshot) = report.pointer("/metrics/tool_trace") {
                trace_snapshots += 1;
                trace_snapshot = Some(snapshot.clone());
            }
        }
        // Runtime-wide ledger (every purpose and worker), read once after the last turn. It
        // replaces the main-agent usage events above, so the two are never summed.
        let (_, state) = request(client, "state", json!({}), guard, &mut metrics)
            .context("benchmark runtime usage snapshot unavailable")?;
        ledger_read = true;
        apply_ledger(&mut metrics, read_ledger(&state));
        metrics.worker_execution = read_worker_execution(&state);
        request(client, "shutdown", json!({}), guard, &mut metrics)?;
        Ok(())
    })();
    // Attribute a whole-case failure (notably the deadline) to the phase that consumed the time.
    let result = result.map_err(|error| {
        let now = Instant::now();
        error.context(format!(
            "{}; {}",
            phases.summary(started, now),
            activity_summary(&metrics, now)
        ))
    });
    // A turn can fail after paying for inference. When the child still speaks RPC, retain its
    // settled ledger rather than throwing away worker/auxiliary usage on the error path.
    // A dead or busy child gets only one bounded recovery read, never another model request.
    let active_before_snapshot = trace_sends > 0
        || metrics.token_usage_observed
        || metrics.tool_calls > 0
        || metrics.turns_completed > 0
        || metrics.compactions > 0;
    if result.is_err()
        && !ledger_read
        && active_before_snapshot
        && let Some(client) = connection.as_mut()
        && let Ok((_, state)) = request(
            client,
            "state",
            json!({}),
            Guard::wall(Some(Instant::now() + Duration::from_secs(2))),
            &mut metrics,
        )
    {
        ledger_read = true;
        apply_ledger(&mut metrics, read_ledger(&state));
        metrics.worker_execution = read_worker_execution(&state);
        retain_efficiency(&mut metrics, &state, None);
    }
    metrics.elapsed_ms = started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
    metrics.agent_succeeded = result.is_ok();
    metrics.agent_error = result.is_err();
    // Snapshots are cumulative for the child runtime; the last one describes the whole case.
    metrics.tool_trace = tool_trace_for_run(
        trace_snapshot.as_ref(),
        trace_sends,
        trace_snapshots,
        result.is_ok(),
    );
    // A send that was issued may already have reached the model. Without a ledger read its usage
    // is unknown, not zero, even when no usage event arrived before the failure.
    let active = trace_sends > 0
        || metrics.token_usage_observed
        || metrics.tool_calls > 0
        || metrics.turns_completed > 0
        || metrics.compactions > 0;
    if result.is_err() && !ledger_read && active {
        metrics.token_usage_incomplete = true;
    }
    metrics.whole_execution = Some(metrics.derive_whole_execution());
    metrics.stall = metrics
        .stall_recorder
        .finish(dial::benchmark::stall::FinishFacts {
            case_end_ms: metrics.elapsed_ms,
            tool_trace: metrics.tool_trace.as_ref(),
            reasoning_tokens: metrics.reasoning_tokens,
            output_tokens: metrics.output_tokens,
            usage_complete: metrics.token_usage_observed && !metrics.token_usage_incomplete,
            // The child inherits this environment; the shadow applies only on local routes.
            shadow_enabled: std::env::var_os("DIAL_EXPERIMENT_NOVELTY_SHADOW")
                .is_some_and(|value| value == "1"),
        });
    drop(connection);
    drop(child);
    keep_sessions(user_home, &case.id);
    // Not joined: a grandchild that escaped the process group can keep stderr open after the
    // child is killed. The reader exits on its own once the pipe closes.
    drop(diagnostic_reader);
    if let Err(e) = result {
        let bytes = diagnostics.lock().expect("diagnostic lock poisoned");
        let detail = failure_detail(&format!("{e:#}"), &String::from_utf8_lossy(&bytes));
        eprintln!("benchmark case {}: {detail}", case.id);
        return Err(AgentFailure { metrics, detail }.into());
    }
    Ok(metrics)
}

/// Opt-in measurement aid: with `DIAL_BENCHMARK_KEEP_SESSIONS=<dir>`, copies this case's session
/// journals, and its loop records under `loops/`, out of the temporary home before it is deleted,
/// into `<dir>/<case>-<unix ms>/`. Off by default; agent behavior and reports are unchanged. Copy failures are reported, not fatal.
fn keep_sessions(user_home: &Path, case_id: &str) {
    let Some(root) = std::env::var_os("DIAL_BENCHMARK_KEEP_SESSIONS") else {
        return;
    };
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis());
    let safe: String = case_id
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' {
                ch
            } else {
                '_'
            }
        })
        .collect();
    let target = Path::new(&root).join(format!("{safe}-{stamp}"));
    if let Err(error) = copy_evidence(user_home, &target) {
        eprintln!("benchmark case {case_id}: could not keep session evidence: {error}");
    }
}

fn copy_evidence(user_home: &Path, target: &Path) -> std::io::Result<()> {
    for project in std::fs::read_dir(user_home.join("projects"))? {
        let project = project?.path();
        for (source, target) in [
            (project.join("sessions"), target.to_path_buf()),
            (project.join("loops"), target.join("loops")),
        ] {
            let Ok(entries) = std::fs::read_dir(&source) else {
                continue;
            };
            for entry in entries {
                let path = entry?.path();
                if path.is_file()
                    && let Some(name) = path.file_name()
                {
                    std::fs::create_dir_all(&target)?;
                    std::fs::copy(&path, target.join(name))?;
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
