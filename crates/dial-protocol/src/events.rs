//! Plain-RPC event envelope fields and canonical event names.

/// Fields the engine adds to every plain-RPC event: `seq` (per-connection, gap-free, in stdout
/// order), `session_id` (session being served) and `request_id` (request whose processing produced
/// the event, or null for background work).
pub const ENVELOPE_FIELDS: &[&str] = &["seq", "session_id", "request_id"];

/// Every event name the plain RPC endpoint emits. Clients should ignore names they do not know.
pub const EVENTS: &[&str] = &[
    "ready",
    "text",
    "reasoning",
    "tool_call",
    "tool_card",
    "tool_arguments",
    "edit_preview",
    "tool_output",
    "tool_result",
    "generated_image",
    "tool_image",
    "tool_timing",
    "check_passed",
    "tool_progress",
    "policy_explanation",
    "approval",
    "approval_resolved",
    "question",
    "question_closed",
    "notice",
    "background",
    "panel",
    "todo",
    "usage",
    "cached_usage",
    "context_usage",
    "efficiency",
    "result_review",
    "model_progress",
    "state_node",
    "state_delta",
    "state_reset",
    "inference_done",
    "run_started",
    "prompt_recorded",
    "turn_files",
    "session_review",
    "active_session",
    "replay_message",
    "live_error",
    "live_transcript",
    "live_identity_address",
    "live_speech",
    "live_speech_queue",
    "live_level",
    "live_playback",
    "live_listening",
    "live_wake",
    "live_voice_preview",
    "live_wake_preview",
    "live_hearing",
    "live_utterance",
    "live_queue",
    "live_side_reply",
    "live_turn_done",
    "host_tool_call",
    "host_uri_request",
    "auth_url",
    "auth_progress",
    "auth_prompt",
    "extension_progress",
    "runtime_update_progress",
    "side_state",
    "collaboration_state",
    "collaboration_turn",
    "research_progress",
    "desktop_overlay",
    "fatal",
];

/// Typed plain-RPC event payloads replacing ad-hoc `json!({"event": ...})` construction.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum RpcEvent {
    ModelProgress {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        progress: Option<Option<serde_json::Value>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        compacting: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        background_compacting: Option<bool>,
    },
    ContextUsage {
        tokens: u64,
        estimated: bool,
    },
    Usage {
        prompt_tokens: Option<u64>,
        output_tokens: Option<u64>,
        seconds: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        first_output_ms: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        load_secs: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prefill_tokens_per_second: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        decode_tokens_per_second: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_tokens_per_second: Option<f64>,
    },
    Efficiency {
        report: serde_json::Value,
    },
    /// A finished result review, which runs outside the conversation. Advice, never proof.
    ResultReview {
        review: serde_json::Value,
    },
    SessionReview {
        session_id: String,
        report: serde_json::Value,
    },
    CheckPassed {
        open_declared_deliverables: usize,
    },
}

impl RpcEvent {
    /// Serialize this typed event into its JSON wire object.
    pub fn to_value(&self) -> serde_json::Value {
        serde_json::to_value(self).expect("RpcEvent serialization cannot fail")
    }
}
