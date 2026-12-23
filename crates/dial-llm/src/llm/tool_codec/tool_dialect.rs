//! Explicit text tool protocols for local Chat Completions routes. The catalog, replay,
//! response validation and training projection all follow the selected wire format, never a
//! guessed model family. Only a whole answer consisting of calls to offered tools is lifted.
//!
//! The wire formats are owned by the standalone `dial-tool-calls` crate; this module applies them
//! with Dial's message conventions (transient instructions) and JSON Schema validation.

use crate::llm::Reply;
use anyhow::Result;
pub use dial_tool_calls::ToolDialect;
use serde_json::Value;

/// Rewrites `body` (an OpenAI-shaped chat request) into `dialect`'s text form, in place. Leading
/// system instructions are merged as [`crate::llm::messages::local`] merges them. Fails, leaving `body`
/// unchanged, when a message cannot be represented without loss, or when an offered tool could not
/// be called in this dialect. See [`ToolDialect::project`].
pub(in crate::llm) fn project(dialect: ToolDialect, body: &mut Value) -> Result<()> {
    dialect.project_with(body, crate::llm::messages::is_transient)
}

/// Reads `reply` back as calls, but only when its whole text is a run of complete calls to
/// `tools` that satisfy their schemas. On success the calls become `reply.tool_calls`, the text is
/// cleared, and `finish_reason` is `tool_calls`. Anything else leaves `reply` exactly as it was.
/// Reasoning is never read. A reply that already has structured calls is not touched.
pub(in crate::llm) fn lift(dialect: ToolDialect, reply: &mut Reply, tools: &[Value]) {
    if !reply.tool_calls.is_empty()
        || !matches!(reply.finish_reason.as_str(), "" | "stop" | "tool_calls")
    {
        return;
    }
    let Some(calls) = dialect.parse_reply(&reply.text, tools, |parameters, arguments| {
        crate::runtime::schema::validate(parameters, arguments).is_ok()
    }) else {
        return;
    };
    reply.text.clear();
    reply.tool_calls = calls;
    reply.finish_reason = "tool_calls".into();
    reply.text_calls_lifted = true;
}

#[cfg(test)]
mod tests;
