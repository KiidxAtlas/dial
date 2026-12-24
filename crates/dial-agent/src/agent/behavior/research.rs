//! Gives long observation runs a concrete next-step cue without stopping the turn.
use crate::{llm::ToolCall, runtime::tool_output::ToolOutput};
use serde_json::{Value, json};
use std::time::Duration;

// Count model rounds, not individual calls. Lean routes get an earlier advisory cue;
// observation pacing never stops a turn.
const LEAN_CUE_ROUNDS: u32 = 24;
const ADVISORY_ROUNDS: u32 = 60;
// A few expensive observation rounds can warrant the same advice as many fast ones.
const SLOW_CUE_MIN_ROUNDS: u32 = 2;
const SLOW_CUE_MODEL_TIME: Duration = Duration::from_secs(60);
const CUE_MARKER: &str = "dial_research_cue";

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
    pub fn observe(&mut self, call: &ToolCall, output: &ToolOutput, progressed: bool) {
        if progressed {
            self.rounds = 0;
            self.model_time = Duration::ZERO;
            self.cued = false;
            self.progressed = true;
        }
        self.observed |= !output.is_error && is_observation(call);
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
        self.cued |= messages.iter().any(is_cue);
    }
}

pub(in crate::agent) fn is_cue(message: &Value) -> bool {
    message[CUE_MARKER] == true
}

#[cfg(test)]
mod tests;
