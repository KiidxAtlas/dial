//! Inkling's addressed tool message, as distinct from an answer or thinking frame.

use super::{ToolCall, call_id};
use serde::Deserialize;
use serde_json::{Map, Value};
use std::collections::HashSet;

pub(in crate::llm) enum Header<'a> {
    Incomplete,
    Other,
    Call {
        name: &'a str,
        body: &'a str,
        end: &'static str,
    },
}

/// (message start, call content marker, message end), in the token and the rendered spelling.
const FRAMES: [(&str, &str, &str); 2] = [
    (
        "<|message_model|>",
        "<|content_invoke_tool_json|>",
        "<|end_message|>",
    ),
    (
        "◁message_model▷",
        "◁content_invoke_tool_json▷",
        "◁end_message▷",
    ),
];

/// The message-start markers of [`FRAMES`].
pub(in crate::llm) const STARTS: [&str; 2] = [FRAMES[0].0, FRAMES[1].0];

/// Probe only at the start of a message. Bound the undecided part of a streamed header.
pub(in crate::llm) fn header(text: &str) -> Header<'_> {
    for (start, invoke, end) in FRAMES {
        let Some(rest) = text.strip_prefix(start) else {
            if start.starts_with(text) {
                return Header::Incomplete;
            }
            continue;
        };
        let n = rest
            .bytes()
            .take(257)
            .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            .count();
        if n > 256 || (n == 0 && !rest.is_empty()) {
            return Header::Other;
        }
        let (name, tail) = rest.split_at(n);
        if let Some(body) = tail.strip_prefix(invoke) {
            return Header::Call { name, body, end };
        }
        if invoke.starts_with(tail) {
            return Header::Incomplete;
        }
    }
    Header::Other
}

/// Byte offsets of every message-start marker in `text`, ascending.
fn starts(text: &str) -> Vec<usize> {
    let mut starts: Vec<usize> = FRAMES
        .iter()
        .flat_map(|(start, _, _)| text.match_indices(start).map(|(at, _)| at))
        .collect();
    starts.sort_unstable();
    starts
}

/// The first call header in `text`, paired with whether it is complete (`false`: it may still
/// become one as more text streams in). A partial marker at the very end is not reported.
pub(in crate::llm) fn find_call(text: &str) -> Option<(usize, bool)> {
    starts(text)
        .into_iter()
        .find_map(|at| match header(&text[at..]) {
            Header::Call { .. } => Some((at, true)),
            Header::Incomplete => Some((at, false)),
            Header::Other => None,
        })
}

/// The calls that end `text` and the prose before them. Inkling sometimes writes its preamble
/// without a text frame and sends several call frames back to back. Only a run of complete
/// frames, with nothing but whitespace between or after them, counts: a frame quoted mid-prose,
/// a truncated frame or conflicting fields in a payload never become calls.
pub(in crate::llm) fn extract(text: &str) -> Option<(&str, Vec<ToolCall>)> {
    // A run that breaks off breaks off at the same place from every frame it had already read, so
    // those starts are not parsed again: many frames before trailing text stay one pass.
    let mut broken = HashSet::new();
    starts(text).into_iter().find_map(|at| {
        if broken.contains(&at) {
            return None;
        }
        Some((&text[..at], parse_run(text, at, &mut broken)?))
    })
}

/// The run of frames from `at` to the end of `text`. Every frame start it reads is recorded in
/// `broken`, which only matters to the caller when the run fails.
fn parse_run(text: &str, mut at: usize, broken: &mut HashSet<usize>) -> Option<Vec<ToolCall>> {
    let mut calls = Vec::new();
    while at < text.len() {
        broken.insert(at);
        let Header::Call { name, body, end } = header(&text[at..]) else {
            return None;
        };
        let (call, rest) = parse_frame(name, body, end, calls.len())?;
        calls.push(call);
        at = text.len() - rest.trim_start().len();
    }
    (!calls.is_empty()).then_some(calls)
}

/// One frame body: an object with matching recipient and object arguments, then the end marker.
fn parse_frame<'a>(
    name: &str,
    body: &'a str,
    end: &str,
    index: usize,
) -> Option<(ToolCall, &'a str)> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Payload {
        name: String,
        args: Map<String, Value>,
    }
    let mut values = serde_json::Deserializer::from_str(body).into_iter::<Payload>();
    let payload = values.next()?.ok()?;
    let rest = body[values.byte_offset()..]
        .trim_start()
        .strip_prefix(end)?;
    (payload.name == name).then(|| {
        let call = ToolCall {
            id: call_id(index),
            name: payload.name,
            arguments: Value::Object(payload.args),
            malformed_arguments: false,
        };
        (call, rest)
    })
}
