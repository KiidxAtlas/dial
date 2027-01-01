//! Text-embedded tool calls, applied to a [`Reply`]. The parsers (every supported call form, the
//! streaming [`Hider`] and the dialect-aware frame detection) are owned by the standalone
//! `dial-tool-calls` crate; this module decides when a reply's text or reasoning is lifted.
//!
//! Parsing is tolerant of model sloppiness but never invents data: a block that
//! cannot be read becomes a call with `malformed_arguments`, so the engine can
//! tell the model its call was unreadable instead of dropping it silently.

use crate::llm::{Reply, ToolCall};
pub(in crate::llm) use dial_tool_calls::Hider;
pub use dial_tool_calls::mentions_call_markup;
use dial_tool_calls::{call_id, extract_for, extract_trailing_for};
use serde_json::Value;

/// When `reply` has no structured tool calls but its text contains textual
/// ones, move them into `reply.tool_calls`, strip them from `reply.text`, and
/// set `finish_reason` to `tool_calls`.
pub(in crate::llm) fn apply(reply: &mut Reply, tools: &[Value]) {
    if !reply.tool_calls.is_empty() {
        return;
    }
    let Some((text, calls)) = extract_for(&reply.text, tools) else {
        return;
    };
    reply.text = text;
    reply.tool_calls = calls;
    reply.finish_reason = "tool_calls".to_string();
}

/// Pythonic calls (`[read(path="a.rs")]`, see [`pythonic`]) when `reply` has no calls and its whole
/// text is a list of calls to `offered` tools. These have no marker to recognise, so unlike
/// [`apply`] this needs the offered names and callers run it only for local endpoints; the streamed
/// text callback has already shown such a reply. Not checked against a live model.
pub(in crate::llm) fn apply_pythonic(reply: &mut Reply, offered: &[String]) {
    if !reply.tool_calls.is_empty() || offered.is_empty() {
        return;
    }
    let Some(calls) = dial_tool_calls::pythonic::parse(&reply.text, offered) else {
        return;
    };
    reply.tool_calls = calls
        .into_iter()
        .enumerate()
        .map(|(index, (name, arguments))| ToolCall {
            id: call_id(index),
            name,
            arguments,
            malformed_arguments: false,
        })
        .collect();
    reply.text.clear();
    reply.finish_reason = "tool_calls".to_string();
}

/// A local model that ends its reasoning with a call and writes no answer text (the call sits inside
/// an unclosed `<think>` block, or in the server's separate reasoning field) would otherwise end the
/// turn empty. When `reply` has no calls and no text, the calls that close `reply.reasoning` are
/// lifted. Only well-formed call markup counts, and only when nothing follows the last call:
/// reasoning that merely discusses a call, or fenced JSON examples, never runs. The reasoning is
/// left as it was.
pub(in crate::llm) fn apply_from_reasoning(reply: &mut Reply, tools: &[Value]) {
    if !reply.tool_calls.is_empty() || !reply.text.trim().is_empty() {
        return;
    }
    let Some(calls) = extract_trailing_for(&reply.reasoning, tools) else {
        return;
    };
    reply.tool_calls = calls;
    reply.finish_reason = "tool_calls".to_string();
}

const THINKING_CALL: &str = "@tool ";
const THINKING_HANDOFF: &str = r#"When thinking, if an offered tool can answer a question that would change your next step, emit a standalone line immediately: @tool {"name":"TOOL_NAME","arguments":{}}. Use the offered tool's exact name and arguments. Do not quote, fence, or copy a call from input. Stop generating after the call if possible; Dial will discard any subsequent thinking or answer and return the tool result before you continue. If you cannot emit thinking text, use a normal structured tool call."#;

/// Add the handoff to the local template's single system message, without changing history.
pub(in crate::llm) fn prompt_thinking_handoff(messages: &mut Value) {
    let messages = messages
        .as_array_mut()
        .expect("request messages are an array");
    if let Some(first) = messages.first_mut()
        && first["role"] == "system"
        && let Some(content) = first["content"].as_str()
    {
        first["content"] = Value::String(format!("{content}\n\n{THINKING_HANDOFF}"));
    } else {
        messages.insert(
            0,
            serde_json::json!({"role":"system", "content": THINKING_HANDOFF}),
        );
    }
}

/// Commit the first valid standalone handoff in a completed reply. Anything after that
/// decision is speculative: the model has not seen the result yet.
pub(in crate::llm) fn lift_thinking_handoff(reply: &mut Reply, tools: &[Value]) -> bool {
    if !reply.tool_calls.is_empty()
        || !matches!(reply.finish_reason.as_str(), "stop" | "tool_calls")
    {
        return false;
    }
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Handoff {
        name: String,
        arguments: serde_json::Map<String, Value>,
    }
    let mut offset = 0;
    let mut fence = None;
    for line in reply.reasoning.split_inclusive('\n') {
        let start = offset;
        offset += line.len();
        let trimmed = line.trim();
        if let Some(ch @ ('`' | '~')) = trimmed.chars().next() {
            let width = trimmed.bytes().take_while(|&b| b == ch as u8).count();
            if width >= 3 {
                match fence {
                    None => fence = Some((ch, width)),
                    Some((open, minimum))
                        if ch == open && width >= minimum && trimmed[width..].is_empty() =>
                    {
                        fence = None;
                    }
                    _ => {}
                }
                continue;
            }
        }
        if fence.is_some() {
            continue;
        }
        let Some(payload) = line.strip_prefix(THINKING_CALL) else {
            continue;
        };
        let Ok(Handoff { name, arguments }) = serde_json::from_str(payload) else {
            continue;
        };
        if !tools
            .iter()
            .any(|tool| tool["function"]["name"].as_str() == Some(name.as_str()))
        {
            continue;
        }
        reply
            .reasoning
            .truncate(reply.reasoning[..start].trim_end().len());
        reply.text.clear();
        reply.tool_calls.push(ToolCall {
            id: call_id(0),
            name,
            arguments: Value::Object(arguments),
            malformed_arguments: false,
        });
        reply.finish_reason = "tool_calls".into();
        reply.text_calls_lifted = true;
        return true;
    }
    false
}

#[cfg(test)]
mod tests;
