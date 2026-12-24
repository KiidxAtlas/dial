//! Execution-stall and reasoning-loop metrics for one benchmark case, derived only from child RPC
//! events the harness observed (with harness timestamps) and the recorded tool trace. Model
//! statements about progress are never counted as progress. A value the events cannot establish is
//! `None` (unknown), never zero.
//!
//! A *response* is one main-agent `inference` node, from its first `running` `state_node` until
//! the next main-agent inference starts. Tool calls dispatched after the node completes still
//! belong to it, because the engine dispatches a reply's calls before the next request begins.
//! Inference nodes carry a step-group `parent` that is not itself a node; an inference whose parent
//! is an observed `worker` node is a worker request and is excluded.
use super::ToolTrace;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::time::Instant;

/// Shingle width shared with `ReasoningLoopDetector` novelty collapse in dial-agent.
pub const SHINGLE_WORDS: usize = 7;
/// Answer text retained per response, only to detect announced actions. Never reported.
const MAX_RESPONSE_TEXT_BYTES: usize = 16 * 1024;
/// Distinct shingles remembered per response; later shingles are still counted and looked up.
const MAX_SHINGLES_PER_RESPONSE: usize = 1 << 18;
/// Bound on recorded responses per case; beyond it the metrics are marked incomplete.
const MAX_RESPONSES: usize = 4_096;

const TERMINAL_PHASES: [&str; 7] = [
    "completed",
    "answered",
    "blocked",
    "needs_input",
    "incomplete",
    "failed",
    "interrupted",
];

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct StallMetrics {
    pub schema_version: u32,
    /// Every send settled with a reported outcome, every observed response reached a terminal
    /// phase, and no recording bound was hit. Counts from an incomplete case are lower bounds.
    pub complete: bool,
    pub sends: u64,
    /// Top-level main-agent model requests observed. Zero means none was observed.
    pub responses: u64,
    /// From the first send's dispatch to the first `tool_call` event. `None`: no call observed.
    pub first_tool_call_ms: Option<u64>,
    /// From the first send's dispatch to the first `check_passed` event, not a grader verdict.
    pub first_pass_ms: Option<u64>,
    /// Observed `check_passed` events, not the number of commands or checks run.
    pub check_passed_events: Option<u64>,
    /// `tool_call` events named `verify`, including plans; excludes checks via other tools.
    pub verify_tool_calls: Option<u64>,
    /// `tool_result` events named `edit` with `is_error=true`, regardless of cause.
    pub edit_error_results: Option<u64>,
    /// From the first send's dispatch to the first successful `tool_result` with `changed_paths`.
    /// `None`: no file change observed.
    pub first_file_change_ms: Option<u64>,
    /// Settled responses with answer text and no tool call while the task was unfinished: the
    /// same send continued with another request, or the send did not end `completed`/`answered`.
    /// `None` when no response was observed.
    pub text_only_unfinished: Option<u64>,
    /// As `text_only_unfinished`, for responses with neither answer text nor a tool call
    /// (reasoning only, or empty, including generations discarded by the reasoning gate).
    pub silent_unfinished: Option<u64>,
    /// Settled responses whose recorded answer text announces a concrete next action ("I'll run",
    /// "let me check") yet that response emitted no tool call.
    pub announced_not_taken: Option<u64>,
    /// Calls repeating an earlier call's tool and exact input digest (`tool_trace.calls`).
    /// `None` when per-call records are absent or truncated.
    pub duplicate_tool_calls: Option<u64>,
    /// Subset of duplicate calls named `read`, not all accesses to the same path.
    pub duplicate_read_calls: Option<u64>,
    /// True when non-null duplicate counts come from an incomplete trace (lower bounds).
    #[serde(default)]
    pub duplicate_tool_calls_lower_bound: bool,
    /// From the first `check_passed` event to the end of the send it occurred in. `None`: no pass.
    pub post_first_pass_ms: Option<u64>,
    /// Streamed reasoning bytes. Hidden reasoning that is never streamed is not visible here.
    pub reasoning_bytes: u64,
    /// Streamed reasoning, answer text and tool-argument bytes.
    pub output_bytes: u64,
    pub reasoning_byte_share: Option<f64>,
    /// Ledger reasoning tokens over output tokens; `None` when usage is incomplete, no output was
    /// reported, or reasoning was streamed but the provider reported zero reasoning tokens.
    pub reasoning_token_share: Option<f64>,
    /// Per response: first reasoning delta to the first answer/tool-argument delta after it, or
    /// to the end of the request.
    pub reasoning_ms: u64,
    /// Per response: first `running` observation to its terminal phase (or the case end).
    pub model_ms: u64,
    pub reasoning_time_share: Option<f64>,
    /// Replies Dial stopped for repeating themselves. Typed stops cover the main agent only: a
    /// worker forwards its notices as plain text.
    pub loop_hits: LoopHits,
    /// `None` unless the run had `DIAL_EXPERIMENT_NOVELTY_SHADOW=1`. The shadow applies only to
    /// local inference routes.
    pub shadow_novelty: Option<ShadowNovelty>,
    /// Share of 7-word reasoning shingles that already appeared, without overlap, earlier in the
    /// same response's reasoning. `None` when no shingle was observed.
    pub repeated_shingle_share: Option<f64>,
    pub reasoning_shingles: u64,
    /// "Reasoning gate:" recovery notices.
    pub reasoning_recoveries: u64,
    /// Recoveries over sends; `None` when no send was dispatched.
    pub reasoning_recoveries_per_turn: Option<f64>,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct LoopHits {
    pub exact_cycle: u64,
    pub novelty_collapse: u64,
    pub paragraph_replay: u64,
    /// The same code block quoted again and again.
    pub code_block: u64,
    /// The same few sentences restated.
    pub statements: u64,
    /// A run of reasoning headers without a tool call.
    pub header_run: u64,
    /// One phrase returning throughout a long reasoning span.
    pub phrase: u64,
    /// Repeated spaced hesitation pivots in reasoning without acting.
    pub hesitation: u64,
    /// Other reasoning gate cutoffs (byte, time or output-limit budgets).
    pub other: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ShadowNovelty {
    /// Requests in which shadow novelty fired (the guard would have stopped them).
    pub hits: u64,
    /// Request time spent after the shadow hit, summed over hits.
    pub after_hit_ms: u64,
    /// Request outcome after each hit (`tool_call`, `answer`, `empty`, `guard_stop`, ...).
    pub outcomes: BTreeMap<String, u64>,
}

#[derive(Debug, Clone, Default, PartialEq)]
struct SendSpan {
    start_ms: u64,
    end_ms: Option<u64>,
    outcome: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
struct Response {
    send: Option<usize>,
    start_ms: u64,
    end_ms: Option<u64>,
    reasoning_bytes: u64,
    text_bytes: u64,
    argument_bytes: u64,
    first_reasoning_ms: Option<u64>,
    last_reasoning_ms: Option<u64>,
    /// First answer or tool-argument delta after the first reasoning delta.
    action_after_reasoning_ms: Option<u64>,
    tool_calls: u64,
    text: String,
    shingles: Shingles,
}

/// Streaming 7-word shingle counter matching the agent detector's tokenization.
#[derive(Debug, Clone, Default, PartialEq)]
struct Shingles {
    partial: String,
    recent: VecDeque<String>,
    index: usize,
    first_seen: HashMap<u64, usize>,
    total: u64,
    repeated: u64,
}

impl Shingles {
    fn push(&mut self, text: &str) {
        for ch in text.chars() {
            if ch.is_alphanumeric() {
                self.partial.extend(ch.to_lowercase());
            } else {
                self.flush();
            }
        }
    }

    fn flush(&mut self) {
        if self.partial.is_empty() {
            return;
        }
        self.recent.push_back(std::mem::take(&mut self.partial));
        if self.recent.len() > SHINGLE_WORDS {
            self.recent.pop_front();
        }
        if self.recent.len() == SHINGLE_WORDS {
            let hash = fnv(self.recent.iter());
            let at = self.index;
            self.index += 1;
            self.total += 1;
            match self.first_seen.get(&hash) {
                Some(first) if first + SHINGLE_WORDS <= at => self.repeated += 1,
                Some(_) => {}
                None if self.first_seen.len() < MAX_SHINGLES_PER_RESPONSE => {
                    self.first_seen.insert(hash, at);
                }
                None => {}
            }
        }
    }
}

fn fnv<'a>(words: impl Iterator<Item = &'a String>) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for word in words {
        for byte in word.as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
        hash ^= 0xff;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

/// Harness-side accumulator. Feed every child event with its arrival time; `finish` derives
/// [`StallMetrics`]. Holds no reasoning text: only counts, shingle digests and bounded answer text.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StallRecorder {
    origin: Option<Instant>,
    sends: Vec<SendSpan>,
    responses: Vec<Response>,
    node_index: HashMap<String, usize>,
    open: Option<usize>,
    first_tool_call_ms: Option<u64>,
    first_file_change_ms: Option<u64>,
    first_pass: Option<(u64, Option<usize>)>,
    check_passed_events: u64,
    verify_tool_calls: u64,
    edit_error_results: u64,
    loop_hits: LoopHits,
    recoveries: u64,
    shadow: ShadowNovelty,
    overflow: bool,
    workers: HashSet<String>,
}

impl StallRecorder {
    /// Measures later `*_now` calls from `origin`.
    pub fn start(&mut self, origin: Instant) {
        self.origin = Some(origin);
    }

    fn now(&self) -> u64 {
        self.origin.map_or(0, |origin| {
            origin.elapsed().as_millis().min(u128::from(u64::MAX)) as u64
        })
    }

    pub fn send_started_now(&mut self) {
        self.send_started(self.now());
    }

    pub fn send_finished_now(&mut self, outcome: Option<&str>) {
        self.send_finished(self.now(), outcome);
    }

    pub fn observe_now(&mut self, event: &serde_json::Value) {
        self.observe(self.now(), event);
    }

    pub fn send_started(&mut self, at_ms: u64) {
        self.sends.push(SendSpan {
            start_ms: at_ms,
            ..SendSpan::default()
        });
    }

    /// `outcome` is the send report's `outcome`; `None` when the send failed or reported none.
    pub fn send_finished(&mut self, at_ms: u64, outcome: Option<&str>) {
        if let Some(send) = self.sends.last_mut().filter(|send| send.end_ms.is_none()) {
            send.end_ms = Some(at_ms);
            send.outcome = outcome.map(str::to_owned);
        }
    }

    fn current_send(&self) -> Option<usize> {
        self.sends
            .iter()
            .rposition(|send| send.end_ms.is_none())
            .filter(|index| index + 1 == self.sends.len())
    }

    pub fn observe(&mut self, at_ms: u64, event: &serde_json::Value) {
        let delta_len = || event["delta"].as_str().map_or(0, str::len) as u64;
        match event["event"].as_str() {
            Some("state_node") => self.node(at_ms, &event["node"]),
            Some("reasoning") => {
                let delta = event["delta"].as_str().unwrap_or_default();
                if let Some(response) = self.open_response() {
                    if !delta.is_empty() {
                        response.first_reasoning_ms.get_or_insert(at_ms);
                        response.last_reasoning_ms = Some(at_ms);
                    }
                    response.reasoning_bytes += delta.len() as u64;
                    response.shingles.push(delta);
                }
            }
            Some("text") => {
                let delta = event["delta"].as_str().unwrap_or_default();
                if let Some(response) = self.open_response() {
                    response.text_bytes += delta.len() as u64;
                    if !delta.is_empty() && response.first_reasoning_ms.is_some() {
                        response.action_after_reasoning_ms.get_or_insert(at_ms);
                    }
                    let room = MAX_RESPONSE_TEXT_BYTES.saturating_sub(response.text.len());
                    response
                        .text
                        .push_str(dial_core::text::truncate_bytes(delta, room));
                }
            }
            Some("tool_arguments") => {
                let bytes = delta_len();
                if let Some(response) = self.open_response() {
                    response.argument_bytes += bytes;
                    if response.first_reasoning_ms.is_some() {
                        response.action_after_reasoning_ms.get_or_insert(at_ms);
                    }
                }
            }
            Some("tool_call") => {
                self.first_tool_call_ms.get_or_insert(at_ms);
                if event["name"] == "verify" {
                    self.verify_tool_calls += 1;
                }
                if let Some(response) = self.open_response() {
                    response.tool_calls += 1;
                }
            }
            Some("tool_result") => {
                if event["name"] == "edit" && event["is_error"] == true {
                    self.edit_error_results += 1;
                }
                let changed = event["changed_paths"]
                    .as_array()
                    .is_some_and(|paths| !paths.is_empty());
                let ok = event["status"].as_str().is_none_or(|status| status == "ok")
                    && event["is_error"] != true;
                if changed && ok {
                    self.first_file_change_ms.get_or_insert(at_ms);
                }
            }
            Some("check_passed") => {
                self.check_passed_events += 1;
                if self.first_pass.is_none() {
                    self.first_pass = Some((at_ms, self.current_send()));
                }
            }
            Some("notice") => {
                if event["detail"]["type"] == "loop_stop" {
                    self.loop_stop(&event["detail"]);
                } else if let Some(message) = event["message"].as_str() {
                    self.notice(message);
                }
            }
            _ => {}
        }
    }

    fn open_response(&mut self) -> Option<&mut Response> {
        self.open.and_then(|index| self.responses.get_mut(index))
    }

    fn node(&mut self, at_ms: u64, node: &serde_json::Value) {
        if node["kind"] == "worker"
            && let Some(id) = node["id"].as_str()
        {
            self.workers.insert(id.to_owned());
        }
        let worker_child = node["parent"]
            .as_str()
            .is_some_and(|parent| self.workers.contains(parent));
        if node["kind"] != "inference" || worker_child {
            return;
        }
        let (Some(id), Some(phase)) = (node["id"].as_str(), node["result"]["phase"].as_str())
        else {
            return;
        };
        match self.node_index.get(id).copied() {
            None if phase == "running" => {
                if self.responses.len() >= MAX_RESPONSES {
                    self.overflow = true;
                    self.open = None;
                    return;
                }
                let send = self.current_send();
                self.responses.push(Response {
                    send,
                    start_ms: at_ms,
                    ..Response::default()
                });
                let index = self.responses.len() - 1;
                self.node_index.insert(id.to_owned(), index);
                self.open = Some(index);
            }
            Some(index) if TERMINAL_PHASES.contains(&phase) => {
                let response = &mut self.responses[index];
                response.end_ms.get_or_insert(at_ms);
            }
            _ => {}
        }
    }

    /// Counts the typed detail on a loop notice, so rewording the notice cannot hide a stop.
    fn loop_stop(&mut self, stop: &serde_json::Value) {
        use crate::llm::thinking_loop::LoopKind;
        let hits = &mut self.loop_hits;
        match serde_json::from_value::<LoopKind>(stop["kind"].clone()) {
            Ok(LoopKind::ExactCycle) => hits.exact_cycle += 1,
            Ok(LoopKind::CodeBlock) => hits.code_block += 1,
            Ok(LoopKind::Statements) => hits.statements += 1,
            Ok(LoopKind::Paragraphs) => hits.paragraph_replay += 1,
            Ok(LoopKind::HeaderRun) => hits.header_run += 1,
            Ok(LoopKind::Phrase) => hits.phrase += 1,
            Ok(LoopKind::Hesitation) => hits.hesitation += 1,
            Err(_) => hits.other += 1,
        }
        self.recoveries += u64::from(stop["retrying"] == true);
    }

    /// Notices written by executables older than the typed `loop_stop` detail.
    fn notice(&mut self, message: &str) {
        if let Some(reason) = message.strip_prefix("Reasoning gate: ") {
            self.recoveries += 1;
            self.hit(reason);
        } else if let Some(reason) = message.strip_prefix("Stopped: reasoning gate hit again (") {
            self.hit(reason);
        } else if let Some(fields) = message.strip_prefix("Novelty shadow: ") {
            self.shadow.hits += 1;
            for field in fields.split_whitespace() {
                match field.split_once('=') {
                    Some(("after_hit_ms", value)) => {
                        self.shadow.after_hit_ms = self
                            .shadow
                            .after_hit_ms
                            .saturating_add(value.parse().unwrap_or(0));
                    }
                    Some(("outcome", value)) => {
                        *self.shadow.outcomes.entry(value.to_owned()).or_default() += 1;
                    }
                    _ => {}
                }
            }
        }
    }

    fn hit(&mut self, reason: &str) {
        let hits = &mut self.loop_hits;
        if reason.starts_with("stream repeated reasoning in an exact cycle") {
            hits.exact_cycle += 1;
        } else if reason.starts_with("stream repeated reasoning (novelty collapsed") {
            hits.novelty_collapse += 1;
        } else if reason.starts_with("stream repeated reasoning (replayed paragraphs)") {
            hits.paragraph_replay += 1;
        } else {
            hits.other += 1;
        }
    }

    /// Derives the case metrics. `None` when no send was dispatched (nothing was measured).
    pub fn finish(&self, facts: FinishFacts<'_>) -> Option<StallMetrics> {
        let first_send = self.sends.first()?;
        let since_send = |at: u64| at.saturating_sub(first_send.start_ms);
        let end_of = |response: &Response| response.end_ms.unwrap_or(facts.case_end_ms);
        // A response is settled once its request reached a terminal phase.
        let unfinished = |index: usize, response: &Response| -> bool {
            let Some(send) = response.send.and_then(|send| self.sends.get(send)) else {
                return true;
            };
            let last_in_send = self.responses[index + 1..]
                .iter()
                .all(|later| later.send != response.send);
            !last_in_send || !matches!(send.outcome.as_deref(), Some("completed" | "answered"))
        };
        let observed = !self.responses.is_empty();
        let (mut text_only, mut silent, mut announced) = (0u64, 0u64, 0u64);
        let (mut reasoning_bytes, mut output_bytes) = (0u64, 0u64);
        let (mut reasoning_ms, mut model_ms) = (0u64, 0u64);
        let (mut shingles, mut repeated) = (0u64, 0u64);
        for (index, response) in self.responses.iter().enumerate() {
            reasoning_bytes += response.reasoning_bytes;
            output_bytes +=
                response.reasoning_bytes + response.text_bytes + response.argument_bytes;
            let end = end_of(response);
            model_ms += end.saturating_sub(response.start_ms);
            if let Some(first) = response.first_reasoning_ms {
                let stop = response
                    .action_after_reasoning_ms
                    .or(response.end_ms)
                    .or(response.last_reasoning_ms)
                    .unwrap_or(first);
                reasoning_ms += stop.saturating_sub(first);
            }
            let mut counter = response.shingles.clone();
            counter.flush();
            shingles += counter.total;
            repeated += counter.repeated;
            if response.end_ms.is_none() {
                continue;
            }
            let acted = response.tool_calls > 0 || response.argument_bytes > 0;
            if !acted {
                let has_text = !response.text.trim().is_empty() || response.text_bytes > 0;
                if unfinished(index, response) {
                    if has_text {
                        text_only += 1;
                    } else {
                        silent += 1;
                    }
                }
                if announces_action(&response.text) {
                    announced += 1;
                }
            }
        }
        let share = |part: u64, whole: u64| (whole > 0).then(|| part as f64 / whole as f64);
        let (duplicate_tool_calls, duplicate_read_calls, duplicate_tool_calls_lower_bound) =
            duplicate_calls(facts.tool_trace);
        let complete = !self.overflow
            && self
                .sends
                .iter()
                .all(|send| send.end_ms.is_some() && send.outcome.is_some())
            && self
                .responses
                .iter()
                .all(|response| response.end_ms.is_some());
        let sends = self.sends.len() as u64;
        Some(StallMetrics {
            schema_version: 1,
            complete,
            sends,
            responses: self.responses.len() as u64,
            first_tool_call_ms: self.first_tool_call_ms.map(since_send),
            first_pass_ms: self.first_pass.map(|(at, _)| since_send(at)),
            check_passed_events: Some(self.check_passed_events),
            verify_tool_calls: Some(self.verify_tool_calls),
            edit_error_results: Some(self.edit_error_results),
            first_file_change_ms: self.first_file_change_ms.map(since_send),
            text_only_unfinished: observed.then_some(text_only),
            silent_unfinished: observed.then_some(silent),
            announced_not_taken: observed.then_some(announced),
            duplicate_tool_calls,
            duplicate_read_calls,
            duplicate_tool_calls_lower_bound,
            post_first_pass_ms: self.first_pass.and_then(|(at, send)| {
                let end = send.and_then(|send| self.sends.get(send)?.end_ms)?;
                Some(end.saturating_sub(at))
            }),
            reasoning_bytes,
            output_bytes,
            reasoning_byte_share: share(reasoning_bytes, output_bytes),
            reasoning_token_share: (facts.usage_complete
                && !(facts.reasoning_tokens == 0 && reasoning_bytes > 0))
                .then(|| share(facts.reasoning_tokens, facts.output_tokens))
                .flatten(),
            reasoning_ms,
            model_ms,
            reasoning_time_share: share(reasoning_ms, model_ms),
            loop_hits: self.loop_hits,
            shadow_novelty: facts.shadow_enabled.then(|| self.shadow.clone()),
            repeated_shingle_share: share(repeated, shingles),
            reasoning_shingles: shingles,
            reasoning_recoveries: self.recoveries,
            reasoning_recoveries_per_turn: share(self.recoveries, sends),
        })
    }
}

/// Run facts the recorder does not see in the event stream.
#[derive(Debug, Clone, Copy, Default)]
pub struct FinishFacts<'a> {
    pub case_end_ms: u64,
    pub tool_trace: Option<&'a ToolTrace>,
    pub reasoning_tokens: u64,
    pub output_tokens: u64,
    /// Provider usage was observed and the runtime ledger is complete.
    pub usage_complete: bool,
    pub shadow_enabled: bool,
}

fn duplicate_calls(trace: Option<&ToolTrace>) -> (Option<u64>, Option<u64>, bool) {
    let Some(trace) = trace else {
        return (None, None, false);
    };
    let Some(calls) = trace.calls.as_ref().filter(|_| trace.calls_omitted == 0) else {
        return (None, None, false);
    };
    let mut seen = HashSet::new();
    let (mut duplicates, mut reads) = (0, 0);
    for call in calls {
        if !seen.insert((call.tool.as_str(), call.input_sha256.as_str())) {
            duplicates += 1;
            if call.tool == "read" {
                reads += 1;
            }
        }
    }
    // An incomplete trace can show that duplicates happened, never that none did.
    let observed = |count| (trace.complete || count > 0).then_some(count);
    (
        observed(duplicates),
        observed(reads),
        !trace.complete && duplicates > 0,
    )
}

const ANNOUNCERS: [&str; 9] = [
    "i'll ",
    "i will ",
    "let me ",
    "let's ",
    "i'm going to ",
    "i am going to ",
    "i'm now going to ",
    "now i'll ",
    "next i'll ",
];
const ACTION_VERBS: [&str; 40] = [
    "run",
    "rerun",
    "check",
    "read",
    "open",
    "look",
    "inspect",
    "examine",
    "search",
    "find",
    "grep",
    "list",
    "view",
    "fix",
    "edit",
    "update",
    "modify",
    "change",
    "write",
    "create",
    "add",
    "apply",
    "implement",
    "execute",
    "test",
    "verify",
    "call",
    "use",
    "try",
    "start",
    "make",
    "patch",
    "replace",
    "remove",
    "delete",
    "rename",
    "install",
    "load",
    "discover",
    "activate",
];
const FILLERS: [&str; 6] = ["now", "first", "quickly", "then", "also", "just"];

/// True when the text announces a concrete next action ("I'll run the tests", "Let me check
/// calc.py"). Plans described in the past tense or offers ("let me know") do not match.
pub fn announces_action(text: &str) -> bool {
    let lower = text.to_lowercase().replace(['\u{2019}', '\u{2018}'], "'");
    ANNOUNCERS.iter().any(|announcer| {
        lower.match_indices(announcer).any(|(at, _)| {
            let boundary = lower[..at]
                .chars()
                .next_back()
                .is_none_or(|ch| !ch.is_alphanumeric() && ch != '\'');
            boundary && {
                let mut words = lower[at + announcer.len()..]
                    .split(|ch: char| !ch.is_alphanumeric())
                    .filter(|word| !word.is_empty());
                let mut word = words.next();
                for _ in 0..3 {
                    if word.is_some_and(|w| {
                        FILLERS.contains(&w) || w == "go" || w == "ahead" || w == "and"
                    }) {
                        word = words.next();
                    }
                }
                word.is_some_and(|w| ACTION_VERBS.contains(&w))
            }
        })
    })
}

#[cfg(test)]
mod tests;
