//! Read tool calls that language models write as plain text, and write tool catalogs and call
//! history in each model family's own text format.
//!
//! Inference servers that do not parse a model's tool-call syntax return it as assistant text. This
//! crate turns that text back into structured calls, for the forms open-weight models actually
//! produce: Hermes/Qwen `<tool_call>` JSON, Qwen3-Coder `<function=…>` XML, GLM
//! `<arg_key>`/`<arg_value>` pairs, Mistral `[TOOL_CALLS]`, Llama `<|python_tag|>`, DeepSeek and
//! Kimi K2 special tokens, gpt-oss harmony commentary, Inkling frames, Pythonic call lists and
//! strict fenced JSON.
//!
//! Two levels are offered:
//!
//! * **Lenient recovery** — [`extract`] finds calls embedded anywhere in a reply and returns the
//!   remaining prose. A block that cannot be read becomes a call with
//!   [`ToolCall::malformed_arguments`] set, so the caller can tell the model its call was
//!   unreadable instead of dropping it. [`Hider`] withholds call markup from a stream so a UI never
//!   shows it, and [`Healer`] separates leaked `<think>` reasoning from visible text.
//! * **Explicit dialects** — [`ToolDialect`] renders an OpenAI-shaped chat request into one model
//!   family's text protocol ([`ToolDialect::project`]) and reads a reply back only when its whole
//!   text is a run of complete calls to offered tools ([`ToolDialect::parse_reply`]).
//!
//! ```
//! use dial_tool_calls::extract;
//!
//! let reply = "Checking.\n<tool_call>{\"name\": \"read\", \"arguments\": {\"path\": \"a.rs\"}}</tool_call>";
//! let (prose, calls) = extract(reply).unwrap();
//! assert_eq!(prose, "Checking.");
//! assert_eq!(calls[0].name, "read");
//! assert_eq!(calls[0].arguments["path"], "a.rs");
//! ```
//!
//! Parsing is tolerant of model sloppiness (see `dial-json-repair`) but never invents data.

mod markup;
mod text_tool_calls;
mod tool_dialect;

use serde_json::{Map, Value};

pub use markup::{Healer, ReasoningFraming};
pub use text_tool_calls::{
    Hider, extract, extract_for, extract_trailing, extract_trailing_for, mentions_call_markup,
    pythonic,
};
pub use tool_dialect::ToolDialect;

/// One tool call read from model output.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolCall {
    pub id: String,
    /// Empty when the server omitted the function name.
    pub name: String,
    /// A JSON object when well formed. When `malformed_arguments` is set: the raw argument text as
    /// a `Value::String` if the provider sent text that does not parse to an object (kept so the
    /// refusal can quote it), otherwise `Value::Null`. Replay always sends malformed calls as `{}`.
    pub arguments: Value,
    /// The model produced arguments that are not a JSON object. The engine
    /// should report this back to the model instead of aborting.
    pub malformed_arguments: bool,
}

/// The positional id given to the `index`th call read from text: `call_{index}`.
pub fn call_id(index: usize) -> String {
    format!("call_{index}")
}

/// Tool-call arguments as a JSON object, plus whether they were unusable.
/// Servers send an object, a JSON string holding one, or nothing (no
/// parameters); anything else is malformed.
pub fn normalize_arguments(raw: Option<&Value>) -> (Value, bool) {
    match raw {
        None | Some(Value::Null) => (Value::Object(Map::new()), false),
        Some(Value::Object(object)) => (Value::Object(object.clone()), false),
        Some(Value::String(text)) if text.trim().is_empty() => (Value::Object(Map::new()), false),
        // Strict JSON first (the common case), then the repairs in `dial-json-repair`. What still
        // fails is cut-off or not an object at all, and is reported as malformed rather than guessed.
        Some(Value::String(text)) => match dial_json_repair::parse_arguments(text) {
            Some(value) => (value, false),
            None => (Value::String(text.clone()), true),
        },
        Some(_) => (Value::Null, true),
    }
}

/// Local chat templates commonly accept exactly one initial system message. Leading `system` and
/// `developer` messages are merged (blank-line separated) into one system message; a later
/// instruction, or a leading one for which `keep_in_place` is true, ends the prefix and is sent as
/// a user message at its original position rather than hoisted over history. Other messages are
/// unchanged. Fails when a merged instruction is not plain text.
pub fn single_system_prefix(
    messages: &[Value],
    keep_in_place: impl Fn(&Value) -> bool,
) -> anyhow::Result<Vec<Value>> {
    use anyhow::Context;

    let mut projected: Vec<Value> = Vec::with_capacity(messages.len());
    let mut prefix = true;
    for message in messages {
        let instruction = matches!(message["role"].as_str(), Some("system" | "developer"));
        if prefix && instruction && !keep_in_place(message) {
            let text = message["content"]
                .as_str()
                .context("local system instructions must have text content")?;
            if let Some(first) = projected.first_mut() {
                let content = first["content"].as_str().expect("validated system text");
                first["content"] = Value::String(format!("{content}\n\n{text}"));
            } else {
                let mut first = message.clone();
                first["role"] = Value::String("system".into());
                projected.push(first);
            }
        } else {
            prefix = false;
            let mut message = message.clone();
            if instruction {
                message["role"] = Value::String("user".into());
            }
            projected.push(message);
        }
    }
    Ok(projected)
}

/// The README examples, compiled and run as doctests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
pub struct ReadmeDoctests;

#[cfg(test)]
mod tests;
