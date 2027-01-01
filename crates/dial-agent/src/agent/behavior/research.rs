//! Gives long observation runs a concrete next-step cue without stopping the turn.
use crate::{llm::ToolCall, runtime::tool_output::ToolOutput};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    hash::{DefaultHasher, Hash, Hasher},
    time::Duration,
};

// Count model rounds, not individual calls. Lean routes get an earlier advisory cue;
// observation pacing never stops a turn.
const LEAN_CUE_ROUNDS: u32 = 24;
const ADVISORY_ROUNDS: u32 = 60;
// A few expensive observation rounds can warrant the same advice as many fast ones.
const SLOW_CUE_MIN_ROUNDS: u32 = 2;
const SLOW_CUE_MODEL_TIME: Duration = Duration::from_secs(60);
const CUE_MARKER: &str = "dial_research_cue";
const WEB_MARKER: &str = "dial_web_cue";

/// A turn preference, not a grant. Direct search attempts are bounded separately
/// from advisory pacing; a parallel research call counts as one attempt.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::agent) enum WebMode {
    #[default]
    Auto,
    Quick,
    Deep,
    Build,
    Follow,
}

impl WebMode {
    pub(in crate::agent) fn requested(text: &str) -> Option<Self> {
        let (label, instructions) = text
            .trim_start()
            .strip_prefix("[Dial Research: ")?
            .split_once(']')?;
        let mode = match label {
            "Quick" => Self::Quick,
            "Auto" => Self::Auto,
            "Deep Research" => Self::Deep,
            "Research & Build" => Self::Build,
            "Follow" => Self::Follow,
            _ => return None,
        };
        // Desktop can narrow any draft to one quick lookup. Never suggest a
        // parallel expansion in that case, even for an otherwise deep task.
        if instructions
            .lines()
            .next()
            .is_some_and(|line| line.contains("At most one web_search call"))
        {
            Some(Self::Quick)
        } else {
            Some(mode)
        }
    }

    fn limit(self) -> u8 {
        match self {
            Self::Quick | Self::Follow => 1,
            Self::Auto => 2,
            Self::Build => 3,
            Self::Deep => 4,
        }
    }
}

/// Charge before dispatch, including denied attempts. Steering, edits and
/// compaction do not refill the parent turn's allowance. This is not a USD cap.
pub(in crate::agent) struct SearchBudget {
    mode: WebMode,
    remaining: u8,
    pub ask_first: bool,
}

impl SearchBudget {
    pub fn requested(text: &str) -> Option<Self> {
        let mode = WebMode::requested(text)?;
        Some(Self {
            mode,
            remaining: mode.limit(),
            ask_first: text.trim_start().lines().next().is_some_and(|line| {
                line.ends_with("Ask me before sharing any query or URL externally.")
            }),
        })
    }

    pub fn refuse(&mut self, call: &ToolCall) -> Option<&'static str> {
        let narrow = matches!(self.mode, WebMode::Quick | WebMode::Follow);
        if narrow && call.name == "web_fetch" {
            return Some("This research mode does not allow separate page fetches.");
        }
        if call.name != "web_search" {
            return None;
        }
        if self.remaining == 0 {
            return Some("Search limit reached. Summarize available evidence and gaps.");
        }
        let args = &call.arguments;
        if narrow
            && (args["intent"] == "research"
                || args["per_domain"] == true
                || args["fetch_top"].as_u64().unwrap_or(0) > 0)
        {
            return Some("Use a single search without parallel queries or page fetches.");
        }
        if self.mode == WebMode::Follow && (args["cache"] == true || args.get("package").is_some())
        {
            return Some("Follow requires a fresh lookup without project context.");
        }
        self.remaining -= 1;
        None
    }
}

#[derive(Default, PartialEq)]
enum WebPhase {
    #[default]
    Idle,
    FailedCheck,
    Pivot,
    PivotDelivered,
    Synthesize,
    Synthesized,
    Stop,
    Stopped,
}

#[derive(Default)]
struct WebEvidence {
    branches: BTreeSet<u64>,
    calls: u8,
    project: bool,
    cached: bool,
    failed: bool,
    hosts: BTreeSet<u64>,
    pages: BTreeSet<u64>,
}

// Ephemeral fingerprints for comparing leads, never a claim of independent support.
// Do not retain private queries, result URLs or excerpts in the pacing state.
fn fingerprint(value: &str) -> u64 {
    let mut hash = DefaultHasher::new();
    value.hash(&mut hash);
    hash.finish()
}

impl WebEvidence {
    fn observe(&mut self, call: &ToolCall, output: &ToolOutput) -> bool {
        self.calls = self.calls.saturating_add(1);
        self.project |= call.arguments["package"].is_string();
        self.failed |= output.is_error;
        if output.is_error {
            return false;
        }
        let Some(data) = &output.data else {
            return false;
        };
        self.cached |= data["cached"] == true;
        self.project |= data["locked"].is_string();
        let Some(rows) = data["results"].as_array() else {
            return false;
        };
        let before = self.pages.len();
        for row in rows {
            self.cached |= row["origin"]["cached"] == true;
            if row["snippet"].as_str().is_none_or(|s| s.trim().is_empty()) {
                continue;
            }
            let Some(mut url) = row["url"].as_str().and_then(|s| url::Url::parse(s).ok()) else {
                continue;
            };
            if !matches!(url.scheme(), "http" | "https") {
                continue;
            }
            let Some(host) = url.domain() else { continue };
            let host = host.trim_end_matches('.');
            self.hosts
                .insert(fingerprint(host.strip_prefix("www.").unwrap_or(host)));
            url.set_fragment(None);
            if call.arguments["intent"] == "research"
                && let Some(branch) = row["origin"]["branch"].as_str()
            {
                self.branches.insert(fingerprint(branch));
            }
            self.pages.insert(fingerprint(url.as_str()));
        }
        before == self.pages.len()
    }
}

/// Match the routes that receive the earlier lean advisory cue. Read-only workers and
/// hosted or full-tier local routes use the longer advisory threshold.
pub(in crate::agent) fn worker_is_capped(
    route: &crate::config::types::Config,
    read_only: bool,
) -> bool {
    !read_only
        && route.local_main_model()
        && route.assistance.lean_local != crate::config::types::LeanLocal::Off
}

#[derive(Default)]
pub(in crate::agent) struct Research {
    rounds: u32,
    model_time: Duration,
    reply_time: Duration,
    observed: bool,
    progressed: bool,
    cued: bool,
    web: WebPhase,
    mode: Option<WebMode>,
    evidence: WebEvidence,
}

/// Calls whose successful result can supply evidence, shared with execution progress accounting.
pub(in crate::agent) fn is_observation(call: &ToolCall) -> bool {
    match call.name.as_str() {
        "read" | "grep" | "glob" | "find" | "ast_search" | "dep_source" | "web_search"
        | "web_fetch" | "lsp" | "bash" | "skill" | "tool_search" => true,
        "memory" => matches!(
            call.arguments["action"].as_str(),
            Some("recall" | "reflect" | "history")
        ),
        "codebase_memory" => matches!(
            call.arguments["action"].as_str(),
            Some("recall" | "architecture" | "impact" | "unused" | "refresh" | "list_guardrails")
        ),
        "peers" => matches!(call.arguments["action"].as_str(), None | Some("list")),
        _ => false,
    }
}

impl Research {
    pub fn set_web_mode(&mut self, mode: Option<WebMode>) {
        self.mode = mode;
    }

    /// Verification failures are advisory evidence only, never a retry or stall counter.
    pub fn failed_check(&mut self) {
        self.web = match self.web {
            WebPhase::Idle | WebPhase::Synthesized => WebPhase::FailedCheck,
            WebPhase::FailedCheck => WebPhase::Pivot,
            _ => return,
        };
    }

    pub fn web_cue(&self, available: impl FnOnce() -> bool) -> Option<Value> {
        use crate::agent::prompts::recovery as policy;
        let body = match self.web {
            WebPhase::Pivot => {
                if !available() {
                    return None;
                }
                format!("{} {}", policy::WEB_PIVOT, policy::UPSTREAM_CHECK)
            }
            WebPhase::Synthesize | WebPhase::Stop => {
                let evidence = &self.evidence;
                let mut parts = vec![policy::WEB_SYNTHESIS];
                if evidence.project || self.mode == Some(WebMode::Build) {
                    parts.push(policy::WEB_PROJECT);
                }
                if evidence.cached {
                    parts.push(policy::WEB_CACHED);
                }
                if evidence.failed {
                    parts.push(policy::WEB_FAILED);
                }
                if self.web == WebPhase::Stop {
                    parts.push(policy::WEB_STOP);
                } else if (evidence.hosts.len() < 2 || evidence.branches.len() == 1) && available()
                {
                    parts.push(policy::WEB_COUNTERSEARCH);
                }
                if evidence.hosts.len() >= 2 {
                    parts.push(policy::WEB_CONFLICT);
                }
                parts.join(" ")
            }
            _ => return None,
        };
        use crate::agent::run::guidance::{Priority, note};
        let mut cue = note(Priority::Review, policy::notice("web_research", &body));
        cue[WEB_MARKER] = json!(true);
        Some(cue)
    }

    pub fn observe(&mut self, call: &ToolCall, output: &ToolOutput, progressed: bool) {
        if progressed {
            self.rounds = 0;
            self.model_time = Duration::ZERO;
            self.cued = false;
            self.progressed = true;
            // A mutation ends a check streak but does not replenish the turn's search budget.
            if self.evidence.calls == 0 {
                self.web = WebPhase::Idle;
                self.evidence = WebEvidence::default();
            } else if matches!(self.web, WebPhase::FailedCheck | WebPhase::Pivot) {
                self.web = WebPhase::Idle;
            }
        } else if call.name == "web_search" {
            self.observe_search(call, output);
        } else if !output.is_error
            && crate::agent::memory::selfplay::is_check_call(call)
            && matches!(self.web, WebPhase::FailedCheck | WebPhase::Pivot)
        {
            self.web = WebPhase::Idle;
        }
        self.observed |= !output.is_error && is_observation(call);
    }

    fn observe_search(&mut self, call: &ToolCall, output: &ToolOutput) {
        if matches!(self.web, WebPhase::Stop | WebPhase::Stopped) {
            return;
        }
        // Leave incidental plain quick lookups alone. Unstructured legacy outputs
        // can prompt synthesis but cannot tell us whether a page was seen before.
        let structured = output
            .data
            .as_ref()
            .is_some_and(|data| data["results"].is_array());
        if self.mode.is_none()
            && self.evidence.calls == 0
            && (output.is_error
                || (!call.arguments["package"].is_string()
                    && !matches!(
                        call.arguments["intent"].as_str(),
                        Some("research" | "debug" | "recent" | "similar" | "docs" | "code")
                    )))
        {
            return;
        }
        if !structured && self.mode.is_none() && !output.is_error {
            if self.web != WebPhase::Synthesized {
                self.evidence.project |= call.arguments["package"].is_string();
                self.web = WebPhase::Synthesize;
            }
            return;
        }
        let no_gain = self.evidence.observe(call, output);
        self.web = if self.evidence.calls >= self.mode.unwrap_or_default().limit()
            || (self.evidence.calls > 1 && no_gain)
            || output.is_error
        {
            WebPhase::Stop
        } else {
            WebPhase::Synthesize
        };
    }

    /// Confirm delivery and hold timing until the tool round settles. A superseding reply
    /// replaces the sample rather than charging a discarded attempt.
    pub fn note_reply(&mut self, messages: &[Value], elapsed: Duration) {
        self.confirm_cue(messages);
        self.reply_time = elapsed;
    }

    /// Bookkeeping, failures and unknown tools neither advance nor erase the window.
    pub fn round(&mut self) {
        let reply_time = std::mem::take(&mut self.reply_time);
        if self.observed && !self.progressed {
            self.rounds = self.rounds.saturating_add(1);
            self.model_time = self.model_time.saturating_add(reply_time);
        }
        self.observed = false;
        self.progressed = false;
    }

    pub fn cue(&self, capped: bool) -> Option<Value> {
        let threshold = if capped {
            LEAN_CUE_ROUNDS
        } else {
            ADVISORY_ROUNDS
        };
        let slow = self.rounds >= SLOW_CUE_MIN_ROUNDS && self.model_time >= SLOW_CUE_MODEL_TIME;
        (!self.cued && (slow || self.rounds >= threshold)).then(|| {
            json!({"role":"user", "dial_transient":true, (CUE_MARKER):true,
                "content":crate::agent::prompts::recovery::RESEARCH_CUE})
        })
    }

    /// Mark the cue only on a received reply to a request that actually carried it.
    pub fn confirm_cue(&mut self, messages: &[Value]) {
        for message in messages.iter().filter(|message| is_cue(message)) {
            if message[WEB_MARKER] == true {
                match self.web {
                    WebPhase::Pivot => self.web = WebPhase::PivotDelivered,
                    WebPhase::Synthesize => self.web = WebPhase::Synthesized,
                    WebPhase::Stop => self.web = WebPhase::Stopped,
                    _ => {}
                }
            } else {
                self.cued = true;
            }
        }
    }
}

pub(in crate::agent) fn is_cue(message: &Value) -> bool {
    message[CUE_MARKER] == true || message[WEB_MARKER] == true
}

#[cfg(test)]
mod tests;
