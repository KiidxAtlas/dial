//! One constrained retry after a malformed local tool call. The retry asks the endpoint for JSON
//! naming an offered tool (`llm::tool_repair`); the converted call still passes runtime validation
//! and approvals like any other call.

use crate::agent::{call_form_error, looks_like_text_call};
use crate::config::types::AssistanceConfig;
use crate::llm::Reply;
use crate::llm::profiles::{
    ModelCapabilities, ModelProfile, StructuredOutput, resolve_structured_output,
};
use crate::llm::tool_repair;
use serde_json::Value;

/// Whether a retry may be requested: the config is on, the session is not hermetic, and the
/// effective endpoint enforces structured output. `endpoint` is the mechanism detected on the live
/// endpoint (`Backend::endpoint_structured_output`); a declared profile still wins.
pub(in crate::agent) fn enabled(
    config: &AssistanceConfig,
    hermetic: bool,
    provider: &str,
    model: &str,
    profile: Option<&ModelProfile>,
    endpoint: Option<StructuredOutput>,
) -> bool {
    // Don't replace a text dialect with a native structured retry that changes the call's origin.
    if profile.is_some_and(|p| p.tool_dialect.is_some()) {
        return false;
    }
    let default = ModelCapabilities::default();
    let (provider, model, capabilities) = match profile {
        Some(profile) => (
            profile.provider.as_str(),
            profile.model.as_str(),
            &profile.capabilities,
        ),
        None => (provider, model, &default),
    };
    let endpoint = endpoint.or(profile.and_then(|profile| profile.endpoint_structured_output));
    let mechanism = resolve_structured_output(provider, model, capabilities, endpoint);
    config.constrained_repair && !hermetic && mechanism != StructuredOutput::Disabled
}

#[derive(Debug, Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Idle,
    /// The next request is the constrained retry.
    Requested,
    /// The retry was sent. Further malformed replies take the ordinary nudge path until a clean reply.
    Spent,
}

/// Per-turn repair state; allows at most one retry per malformed sequence.
#[derive(Debug, Default)]
pub(in crate::agent) struct Repair {
    phase: Phase,
    /// The endpoint failed the constrained request itself (for example a local server that cannot
    /// compile the `oneOf` tool schema into a grammar). No further retries are offered this turn.
    unsupported: bool,
    /// Concise validation reason from the discarded reply, surfaced if the endpoint rejects the
    /// constrained grammar so the next generation does not retry blind.
    last_reason: Option<String>,
}

impl Repair {
    /// The form kind (and optional validation detail) that justifies a retry for this reply.
    pub(in crate::agent) fn trigger_detail(
        &self,
        enabled: bool,
        reply: &Reply,
        schemas: &[Value],
        names: &[String],
    ) -> Option<(&'static str, Option<String>)> {
        if !enabled || self.unsupported || self.phase != Phase::Idle {
            return None;
        }
        if reply.dropped_tool_call() {
            return Some((
                "dropped_call",
                Some("The previous tool call was dropped or truncated before completion; resend one complete valid tool call.".into()),
            ));
        }
        if reply.tool_calls.is_empty() {
            return looks_like_text_call(&reply.text, names).then(|| {
                (
                    "text_call",
                    Some(
                        "Tool calls must be sent as structured tool calls, not plain text.".into(),
                    ),
                )
            });
        }
        reply
            .tool_calls
            .iter()
            .filter(|call| names.contains(&call.name))
            .find_map(|call| match call_form_error(call, schemas, names) {
                Some((kind @ ("malformed_arguments" | "schema"), detail)) => Some((
                    kind,
                    Some(format!(
                        "Previous `{}` call failed validation: {detail}",
                        call.name
                    )),
                )),
                _ => None,
            })
    }

    #[cfg(test)]
    pub(in crate::agent) fn trigger(
        &self,
        enabled: bool,
        reply: &Reply,
        schemas: &[Value],
        names: &[String],
    ) -> Option<&'static str> {
        self.trigger_detail(enabled, reply, schemas, names)
            .map(|(kind, _)| kind)
    }

    pub(in crate::agent) fn request(&mut self, reason: Option<String>) {
        self.phase = Phase::Requested;
        self.last_reason = reason;
    }

    /// The constrained request failed at the provider. The turn continues with ordinary requests,
    /// returns the discarded validation reason so the model does not retry blind, and does not
    /// offer the constrained retry again.
    pub(in crate::agent) fn reject(&mut self) -> Option<String> {
        self.phase = Phase::Idle;
        self.unsupported = true;
        self.last_reason.take()
    }

    /// True when the request about to be sent is the constrained retry. Consumes the request.
    pub(in crate::agent) fn take_request(&mut self) -> bool {
        let requested = self.phase == Phase::Requested;
        if requested {
            self.phase = Phase::Spent;
        }
        requested
    }

    /// A clean reply ends the malformed sequence.
    pub(in crate::agent) fn settle(&mut self) {
        if self.phase == Phase::Spent {
            self.phase = Phase::Idle;
        }
        self.last_reason = None;
    }
}

/// Converts the constrained retry's reply into a tool call. Native calls the endpoint still
/// produced are kept. On error the reason is returned; the model text is not echoed.
pub(in crate::agent) fn finish(
    reply: &mut Reply,
    offered: &[String],
    id: String,
) -> Result<&'static str, String> {
    if !reply.tool_calls.is_empty() {
        return Ok("native");
    }
    let call = tool_repair::call_from_reply(&reply.text, offered, id)?;
    reply.tool_calls = vec![call];
    reply.text.clear();
    reply.finish_reason = "tool_calls".into();
    Ok("converted")
}

#[cfg(test)]
mod tests;
