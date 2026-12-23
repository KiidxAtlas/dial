//! Reply classification for the shared agent loop (`run/turn/step.rs`): the recovery decision
//! and the model-visible correction text.
use crate::agent::run::engine::Engine;
use crate::agent::safety::guard::LengthAction;
use crate::llm::Reply;

/// What a loop knows about the request that produced a truncated reply.
pub(in crate::agent) struct LengthFacts {
    pub requested_tokens: u32,
    pub window: u32,
    pub prompt_tokens: u64,
    /// The model's stated output maximum; `None` when no profile, metadata or catalog states one.
    pub model_max_output: Option<u32>,
}

/// How to recover from a reply cut off at the output limit. Where each message goes (history,
/// request-local note, UI) stays with the loop that applies the decision.
pub(in crate::agent) enum Truncation {
    /// Retry the same request with a larger output limit.
    Raise(u32),
    /// Keep the partial answer and ask for the rest with `message`.
    Continue {
        partial: Option<String>,
        message: String,
    },
    /// Length recovery is exhausted; stop with this reason. Completed work is kept.
    Stop(String),
}

impl Truncation {
    /// Whether this recovery counts against the shared no-progress limit. Partial output that
    /// keeps advancing is new work, not a failed recovery.
    pub fn is_setback(&self, engine: &Engine) -> bool {
        match self {
            Self::Raise(_) => true,
            Self::Continue { .. } => engine.length_stalling(),
            Self::Stop(_) => false,
        }
    }
}

/// Decide how to recover from `reply`, or `None` when it was not cut off at the output limit.
pub(in crate::agent) fn truncation(
    engine: &mut Engine,
    reply: &Reply,
    facts: &LengthFacts,
) -> Option<Truncation> {
    if reply.finish_reason != "length" {
        return None;
    }
    Some(
        match engine.length(
            facts.requested_tokens,
            facts.window,
            facts.prompt_tokens,
            facts.model_max_output,
            reply,
        ) {
            LengthAction::Retry { max_tokens } => Truncation::Raise(max_tokens),
            LengthAction::Nudge { partial, message } => Truncation::Continue { partial, message },
            LengthAction::Incomplete(reason) => Truncation::Stop(reason),
        },
    )
}

/// A reply whose tool call could not be used as one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::agent) enum FormFailure {
    /// The transport dropped a call whose arguments were not valid JSON.
    DroppedCall,
    /// The model wrote a tool call as plain text instead of using the tool-call channel.
    TextCall,
}

impl FormFailure {
    /// Classify `reply` against the offered tool names.
    pub fn of(reply: &Reply, names: &[String]) -> Option<Self> {
        if reply.dropped_tool_call() {
            Some(Self::DroppedCall)
        } else if reply.tool_calls.is_empty()
            && crate::agent::base::helpers::looks_like_text_call(&reply.text, names)
        {
            Some(Self::TextCall)
        } else {
            None
        }
    }

    /// The journal and training-recovery kind.
    pub fn kind(self) -> &'static str {
        match self {
            Self::DroppedCall => "dropped_call",
            Self::TextCall => "text_call",
        }
    }

    /// The correction sent before the next attempt. Both start with prefixes
    /// `learn::harvest` recognizes as corrections.
    pub fn correction(self) -> &'static str {
        match self {
            Self::DroppedCall => crate::agent::prompts::recovery::DROPPED_TOOL_CALL,
            Self::TextCall => crate::agent::prompts::recovery::TEXT_TOOL_CALL,
        }
    }
}

#[cfg(test)]
mod tests;
