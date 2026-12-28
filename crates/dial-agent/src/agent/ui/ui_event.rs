//! Typed controller events for presentation. Each event keeps the exact sentence the plain
//! `notice` channel always carried, so text surfaces (print, RPC, tests) are unchanged, while a
//! rich surface can place it in its own lane: a one-line context fact, a history divider, or an
//! alert, instead of a generic notice panel.
use serde::Serialize;

/// What the controller is reporting. The kind decides the lane and icon; the text stays the
/// authoritative wording.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    /// Live steering reached the model, or the turn replanned around a new instruction.
    Steering,
    /// A skill's instructions were loaded into context.
    Skill,
    /// Tools were enabled for the next model round.
    Tools,
    /// Plan-mode and todo-plan transitions.
    Plan,
    /// Coach / advisor reviews and escalation advice (unverified by definition).
    Coach,
    /// Output from user-configured hooks.
    Hook,
    /// Configured behavioral checks.
    Verification,
    /// Investigation checkpoints and rewinds.
    Investigation,
    /// Model routing: fallbacks, context promotions, lean tool sets.
    Model,
    /// The loop corrected itself: stalls, repeated calls, output-limit retries.
    Recovery,
    /// Saved recipes and learned project knowledge.
    Learning,
    /// Delegated subagent progress and verdicts.
    Subagent,
    /// Automatic continuation of an unfinished turn.
    Continue,
    /// History was summarised into a shorter context.
    Compaction,
    /// A new notes-backed context window replaced the old one.
    ContextReset,
    /// The experimental turn optimizer rewrote a user message before the main model saw it.
    Draft,
    /// The controller parked or resumed a turn at an owned-work boundary.
    Wait,
    /// A failed provider attempt's partial answer was discarded; the next attempt starts fresh.
    Retry,
}

/// Where a surface should place an event.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Lane {
    /// One quiet line beside the work it describes.
    Context,
    /// A boundary across the transcript: what came before is summarised.
    Divider,
    /// Needs the reader's attention.
    Alert,
}

impl EventKind {
    pub fn lane(self) -> Lane {
        match self {
            Self::Compaction | Self::ContextReset => Lane::Divider,
            Self::Recovery => Lane::Alert,
            _ => Lane::Context,
        }
    }

    /// Short lowercase label a surface may print beside the icon. At most seven characters, so
    /// it fits the transcript's tool-verb column.
    pub fn label(self) -> &'static str {
        match self {
            Self::Steering => "steer",
            Self::Skill => "skill",
            Self::Tools => "tools",
            Self::Plan => "plan",
            Self::Coach => "coach",
            Self::Hook => "hook",
            Self::Verification => "check",
            Self::Investigation => "explore",
            Self::Model => "model",
            Self::Recovery => "recover",
            Self::Learning => "learned",
            Self::Subagent => "agent",
            Self::Continue => "resume",
            Self::Compaction => "compacted",
            Self::ContextReset => "new context",
            Self::Draft => "draft",
            Self::Wait => "wait",
            Self::Retry => "retry",
        }
    }
}

/// Observed wait transitions, not a claim that the underlying work succeeded.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum BackgroundWait {
    Started {
        jobs: Vec<String>,
        workers: Vec<String>,
        questions: Vec<String>,
    },
    Ended {
        reason: String,
        elapsed_ms: u64,
    },
}

/// Why the main model route changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SwitchReason {
    /// The primary failed and a configured fallback took over.
    Fallback,
    /// A fallback's cooldown ended and the primary returned.
    Restore,
    /// The context outgrew the window and a larger-window model took over instead of compacting.
    Promotion,
}

/// Structured facts behind an event, so a rich surface can draw a card instead of a sentence.
/// The event's text stays the authoritative wording; this only names its parts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EventDetail {
    /// The main model route changed. `from` is absent when the earlier route is not known.
    ModelSwitch {
        from: Option<String>,
        to: String,
        reason: SwitchReason,
    },
    /// An advisor review: its severity word and its note. Advice, never a verified finding.
    Review { severity: String, note: String },
    /// A reply was stopped for repeating itself. `repeated` is a short redacted excerpt; `record`
    /// is the private file holding the whole stop, when it was saved.
    LoopStop {
        kind: crate::llm::thinking_loop::LoopKind,
        repeated: String,
        stop: u32,
        retrying: bool,
        record: Option<String>,
    },
}

/// One controller event.
#[derive(Clone, Debug, Serialize)]
pub struct UiEvent {
    pub kind: EventKind,
    /// The full sentence, identical to what the plain notice channel shows.
    pub text: String,
    /// Context tokens before and after, for dividers that shrink the window.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tokens: Option<(u64, u64)>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background_wait: Option<BackgroundWait>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<EventDetail>,
}

impl UiEvent {
    pub fn new(kind: EventKind, text: impl Into<String>) -> Self {
        Self {
            kind,
            text: text.into(),
            tokens: None,
            background_wait: None,
            detail: None,
        }
    }

    pub fn with_tokens(mut self, before: u64, after: u64) -> Self {
        self.tokens = Some((before, after));
        self
    }

    pub fn with_background_wait(mut self, wait: BackgroundWait) -> Self {
        self.background_wait = Some(wait);
        self
    }

    pub fn with_detail(mut self, detail: EventDetail) -> Self {
        self.detail = Some(detail);
        self
    }
}

#[cfg(test)]
mod tests;
