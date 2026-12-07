//! Gives long observation runs a concrete next-step cue and bounds lean-route exploration.
use crate::{llm::ToolCall, runtime::tool_output::ToolOutput};
use serde_json::{Value, json};

// Count model rounds, not individual calls. Lean routes get a cue at the old checkpoint,
// then may use its three formerly reserved requests to make real progress instead.
const LEAN_CUE_ROUNDS: u32 = 24;
const LEAN_LIMIT_ROUNDS: u32 = LEAN_CUE_ROUNDS + 3;
const ADVISORY_ROUNDS: u32 = 60;
const CUE_MARKER: &str = "dial_research_cue";

pub(in crate::agent) const LIMIT_REASON: &str = "Stopped with incomplete work: too many observation rounds without progress. Earlier results and effects are kept; provide a new direction to resume.";

/// Match the routes that previously used a tool-free checkpoint. Read-only workers and
/// hosted or full-tier local routes only receive the advisory cue.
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
    observed: bool,
    progressed: bool,
    cued: bool,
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
            Some("recall" | "architecture" | "impact" | "refresh" | "list_guardrails")
        ),
        "peers" => matches!(call.arguments["action"].as_str(), None | Some("list")),
        _ => false,
    }
}

impl Research {
    pub fn observe(&mut self, call: &ToolCall, output: &ToolOutput, progressed: bool) {
        if progressed {
            self.rounds = 0;
            self.cued = false;
            self.progressed = true;
        }
        self.observed |= !output.is_error && is_observation(call);
    }

    /// Count rounds rather than calls. Bookkeeping, failures and unknown tools neither
    /// advance nor erase the window.
    pub fn round(&mut self) {
        if self.observed && !self.progressed {
            self.rounds = self.rounds.saturating_add(1);
        }
        self.observed = false;
        self.progressed = false;
    }

    pub fn exhausted(&self, capped: bool) -> bool {
        capped && self.rounds >= LEAN_LIMIT_ROUNDS
    }

    pub fn cue(&self, capped: bool) -> Option<Value> {
        let threshold = if capped {
            LEAN_CUE_ROUNDS
        } else {
            ADVISORY_ROUNDS
        };
        (!self.cued && self.rounds >= threshold && !self.exhausted(capped)).then(|| {
            json!({"role":"user", "dial_transient":true, (CUE_MARKER):true,
                "content":crate::agent::prompts::recovery::RESEARCH_CUE})
        })
    }

    /// Mark the cue only on a received reply to a request that actually carried it.
    pub fn confirm_cue(&mut self, messages: &[Value]) {
        self.cued |= messages.iter().any(is_cue);
    }
}

pub(in crate::agent) fn is_cue(message: &Value) -> bool {
    message[CUE_MARKER] == true
}

#[cfg(test)]
mod tests;
