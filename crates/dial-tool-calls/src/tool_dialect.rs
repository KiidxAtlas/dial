//! Explicit text tool protocols for local Chat Completions routes. The catalog, replay,
//! response validation and training projection all follow the selected wire format, never a
//! guessed model family. Only a whole answer consisting of calls to offered tools is lifted.

use crate::{ToolCall, call_id};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

mod addressed;
mod qwen;
mod token;
#[cfg(test)]
use qwen::tojson;

// Keep serde spellings, the model settings picker, and the coverage matrix in lockstep.
macro_rules! dialects {
    ($($variant:ident => $name:literal),+ $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
        pub enum ToolDialect { $(#[serde(rename = $name)] $variant),+ }
        impl ToolDialect {
            pub const NAMES: &'static [&'static str] = &[$($name),+];
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];
        }
    };
}
dialects! {
    Qwen3 => "qwen3", Qwen3Coder => "qwen3-coder", Mistral => "mistral",
    LlamaJson => "llama-json", DeepSeek => "deep-seek", Kimi => "kimi", Inkling => "inkling",
    Harmony => "harmony", Glm => "glm", Pythonic => "pythonic", FencedJson => "fenced-json",
}

const RESULT_OPEN: &str = "<tool_response>";
const RESULT_CLOSE: &str = "</tool_response>";

/// Largest reply text [`ToolDialect::parse_reply`] inspects. Larger replies are left as text.
const MAX_LIFT_BYTES: usize = 1 << 20;
/// Most calls one reply may lift.
const MAX_CALLS: usize = 64;

const ONE_CALL: &str = "\n\nMake at most one function call in this response.";

impl ToolDialect {
    /// Leading markers for a candidate whole-answer call. Both streaming consumers use the
    /// same set: one preserves literal arguments, the other withholds the candidate until parsed.
    pub fn openers(self) -> &'static [&'static str] {
        match self {
            Self::Qwen3 | Self::Qwen3Coder => &[qwen::CALL_OPEN],
            Self::Glm => &["<tool_call>"],
            Self::Mistral => &["[TOOL_CALLS]"],
            Self::LlamaJson => &["<|python_tag|>"],
            Self::DeepSeek => &["<｜tool▁calls▁begin｜>", "<｜tool▁call▁begin｜>"],
            Self::Kimi => &["<|tool_calls_section_begin|>", "<|tool_call_begin|>"],
            Self::Inkling => &super::text_tool_calls::inkling::STARTS,
            Self::Harmony => &["<|start|>", "<|channel|>", "to=functions."],
            Self::Pythonic => &["[", "<|python_start|>"],
            Self::FencedJson => &["```"],
        }
    }

    /// Classify just the leading syntax, without deciding whether to lift a call. Generic
    /// Markdown openers aren't enough: wait for a Python call head or a JSON object body.
    pub fn call_start(self, text: &str) -> Option<bool> {
        if text.is_empty() {
            return None;
        }
        match self {
            Self::Pythonic if text.starts_with('[') => {
                let rest = text[1..].trim_start();
                if rest.is_empty() {
                    return Some(false);
                }
                let end = super::text_tool_calls::pythonic::name_len(rest);
                if end == 0 {
                    return None;
                }
                let tail = rest[end..].trim_start();
                if tail.starts_with('(') {
                    Some(true)
                } else {
                    tail.is_empty().then_some(false)
                }
            }
            Self::FencedJson if text.starts_with("```") => {
                let rest = &text[3..];
                if let Some((info, body)) = rest.split_once('\n') {
                    let info = info.trim();
                    if !info.is_empty() && !info.eq_ignore_ascii_case("json") {
                        return None;
                    }
                    let body = body.trim_start();
                    if body.starts_with('{') {
                        Some(true)
                    } else {
                        body.is_empty().then_some(false)
                    }
                } else {
                    let info = rest.trim_start();
                    let word = info.trim_end();
                    ("json"
                        .get(..word.len())
                        .is_some_and(|p| p.eq_ignore_ascii_case(word))
                        && (word == info || word.eq_ignore_ascii_case("json")))
                    .then_some(false)
                }
            }
            _ if self.openers().iter().any(|marker| text.starts_with(marker)) => Some(true),
            _ if self.openers().iter().any(|marker| marker.starts_with(text)) => Some(false),
            _ => None,
        }
    }

    /// Rewrites `body` (an OpenAI-shaped chat request) into this dialect's text form, in place.
    ///
    /// The `tools` field becomes `[]`. Offered tools (`body["tools"]`) are advertised in the first
    /// system message; with none, no tool prompt is added but history is still rendered. A
    /// `parallel_tool_calls: false` asks for at most one call. `tool_choice` and the legacy
    /// `functions` fields are removed, since no native tool definitions are sent. The caller
    /// decides which tools to pass, including empty for `force_tool_choice_none` or repair.
    ///
    /// Leading `system`/`developer` instructions are merged into one system message, as
    /// [`single_system_prefix`](crate::single_system_prefix) describes.
    ///
    /// Fails, leaving `body` unchanged, when a message cannot be represented without loss, or when
    /// an offered tool could not be called in this dialect.
    pub fn project(self, body: &mut Value) -> Result<()> {
        self.project_with(body, |_| false)
    }

    /// [`Self::project`], where a leading instruction for which `keep_in_place` is true is not
    /// merged into the system prefix (it ends the prefix and is sent as a user message).
    pub fn project_with(
        self,
        body: &mut Value,
        keep_in_place: impl Fn(&Value) -> bool,
    ) -> Result<()> {
        ensure!(
            body.is_object(),
            "tool dialect request must be a JSON object"
        );
        let serial = body["parallel_tool_calls"] == Value::Bool(false);
        let offered: &[Value] = match &body["tools"] {
            Value::Null => &[],
            Value::Array(tools) => tools,
            _ => bail!("tool dialect request tools must be an array"),
        };
        // An unnamed or repeated tool would make the catalog and replay ambiguous.
        named_functions(offered)?;
        let catalog = (!offered.is_empty())
            .then(|| self.catalog(offered, serial))
            .transpose()?;
        let source = body["messages"]
            .as_array()
            .context("tool dialect request needs a messages array")?;
        let mut messages = self.messages(source, &keep_in_place)?;
        if let Some(catalog) = catalog {
            match messages.first_mut() {
                Some(first) if first["role"] == "system" => {
                    let merged = format!(
                        "{}\n\n{catalog}",
                        first["content"]
                            .as_str()
                            .context("tool dialect system prompt must be text")?
                    );
                    first["content"] = Value::String(merged);
                }
                _ => messages.insert(0, json!({"role":"system","content":catalog})),
            }
        }
        let object = body
            .as_object_mut()
            .context("tool dialect request must be an object")?;
        object.insert("messages".into(), Value::Array(messages));
        object.insert("tools".into(), json!([]));
        for field in [
            "tool_choice",
            "parallel_tool_calls",
            "functions",
            "function_call",
        ] {
            object.remove(field);
        }
        Ok(())
    }

    /// Reads `text` (a whole model reply) back as calls, but only when it is a run of complete calls
    /// to the offered `tools` (OpenAI-shaped `{"type":"function","function":{...}}` values). Every
    /// call's arguments must satisfy `accepts(parameters_schema, arguments)`, and must be writable
    /// back as history in this dialect: a call that could not be replayed would fail every later
    /// request. `None` leaves the reply as text. Replies over 1 MiB and runs of more than 64 calls
    /// are never read.
    pub fn parse_reply(
        self,
        text: &str,
        tools: &[Value],
        accepts: impl Fn(&Value, &Value) -> bool,
    ) -> Option<Vec<ToolCall>> {
        if text.len() > MAX_LIFT_BYTES {
            return None;
        }
        let functions = named_functions(tools).ok()?;
        let calls = self.parse_run(text, &functions)?;
        if calls.is_empty()
            || calls.iter().any(|call| {
                functions
                    .get(call.name.as_str())
                    .is_none_or(|function| !accepts(&function["parameters"], &call.arguments))
                    || !call
                        .arguments
                        .as_object()
                        .is_some_and(|arguments| self.encode(&call.name, arguments).is_ok())
            })
        {
            return None;
        }
        Some(calls)
    }

    /// Tool catalog text for this dialect, with the one-call instruction when requested.
    fn catalog(self, tools: &[Value], serial: bool) -> Result<String> {
        let mut text = match self.family() {
            Family::Qwen(format) => qwen::catalog(format, tools)?,
            Family::Token => generic_catalog(tools, token::example(self))?,
            Family::Addressed => {
                addressed::check_offer(self, tools)?;
                generic_catalog(tools, addressed::example(self))?
            }
        };
        if serial {
            text.push_str(ONE_CALL);
        }
        Ok(text)
    }

    /// The conversation as this dialect's plain-text messages. Leading system instructions are
    /// merged by [`crate::single_system_prefix`]. Contiguous tool results share one user turn.
    fn messages(
        self,
        source: &[Value],
        keep_in_place: &dyn Fn(&Value) -> bool,
    ) -> Result<Vec<Value>> {
        let source = crate::single_system_prefix(source, keep_in_place)?;
        let mut out = Vec::with_capacity(source.len());
        let mut messages = source.iter().peekable();
        while let Some(message) = messages.next() {
            out.push(match message["role"].as_str() {
                Some("system" | "user") => {
                    // Preserved as sent; the parts check only refuses what cannot be written.
                    parts_of(&message["content"])?;
                    message.clone()
                }
                Some("assistant") => self.assistant(message)?,
                Some("tool") => bail!("tool result has no preceding assistant call batch"),
                other => bail!(
                    "tool dialect cannot represent a {} message",
                    other.unwrap_or("role-less")
                ),
            });
            // A final assistant target in a training example has no results yet.
            if message["role"] == "assistant"
                && messages.peek().is_some()
                && let Some(calls) = message["tool_calls"].as_array().filter(|c| !c.is_empty())
            {
                let mut results = BTreeMap::new();
                while let Some(result) = messages.next_if(|next| next["role"] == "tool") {
                    let id = result["tool_call_id"]
                        .as_str()
                        .context("tool result needs a call id")?;
                    ensure!(
                        results.insert(id, result).is_none(),
                        "duplicate tool result id {id:?}"
                    );
                }
                let mut parts = Vec::new();
                for call in calls {
                    let id = call["id"]
                        .as_str()
                        .context("replayed tool call needs an id")?;
                    let result = results
                        .remove(id)
                        .with_context(|| format!("missing tool result for call {id:?}"))?;
                    if !parts.is_empty() {
                        parts.push(text_part("\n"));
                    }
                    parts.push(text_part(&format!("{RESULT_OPEN}\n")));
                    parts.extend(result_parts(result)?);
                    parts.push(text_part(&format!("\n{RESULT_CLOSE}")));
                }
                ensure!(
                    results.is_empty(),
                    "tool result does not belong to its assistant call batch"
                );
                out.push(json!({"role":"user","content":join_parts(parts)}));
            }
        }
        Ok(out)
    }

    /// An assistant turn with its calls written as text after its content. The `tool_calls` field
    /// is dropped; a turn without calls is kept as it is.
    fn assistant(self, message: &Value) -> Result<Value> {
        let calls: &[Value] = match &message["tool_calls"] {
            Value::Null => &[],
            Value::Array(calls) => calls.as_slice(),
            _ => bail!("assistant tool_calls must be an array"),
        };
        if calls.is_empty() {
            return Ok(message.clone());
        }
        let mut text = plain_text(&parts_of(&message["content"])?)?;
        let blocks = calls
            .iter()
            .map(|call| self.call_block(call))
            .collect::<Result<Vec<_>>>()?;
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&blocks.join("\n"));
        let mut out = message.clone();
        if let Some(object) = out.as_object_mut() {
            object.remove("tool_calls");
        }
        out["content"] = Value::String(text);
        Ok(out)
    }

    /// One OpenAI-shaped assistant tool call (`{"function": {"name", "arguments"}}`, arguments
    /// as an object or a JSON string) written as this dialect's call text, exactly as history
    /// replays it.
    pub fn call_block(self, call: &Value) -> Result<String> {
        let name = call["function"]["name"]
            .as_str()
            .filter(|name| !name.is_empty())
            .context("assistant tool call needs a function name")?;
        let arguments = match &call["function"]["arguments"] {
            Value::String(text) => serde_json::from_str::<Value>(text)
                .context("assistant tool call arguments are not JSON")?,
            value => value.clone(),
        };
        let Value::Object(arguments) = arguments else {
            bail!("assistant tool call arguments must be a JSON object");
        };
        self.encode(name, &arguments)
    }

    /// One call as this dialect's text, the form history replays and [`Self::parse_reply`] reads back.
    fn encode(self, name: &str, arguments: &Map<String, Value>) -> Result<String> {
        match self.family() {
            Family::Qwen(format) => qwen::call_block(format, name, arguments),
            Family::Token => token::encode(self, name, arguments),
            Family::Addressed => addressed::encode(self, name, arguments),
        }
    }

    /// Calls in one reply, or `None` when the text is not exactly a run of complete calls.
    fn parse_run(self, text: &str, functions: &BTreeMap<&str, &Value>) -> Option<Vec<ToolCall>> {
        let text = text.trim();
        let decoded = match self.family() {
            Family::Qwen(format) => qwen::decode(format, text, functions)?,
            Family::Token => token::decode(self, text)?,
            Family::Addressed => addressed::decode_offered(self, text, functions)?,
        };
        if decoded.len() > MAX_CALLS {
            return None;
        }
        decoded
            .into_iter()
            .enumerate()
            .map(|(index, (name, arguments))| {
                arguments.as_object()?;
                Some(ToolCall {
                    id: call_id(index),
                    name,
                    arguments,
                    malformed_arguments: false,
                })
            })
            .collect()
    }
}

impl ToolDialect {
    /// The wire family of this dialect. Generic paths dispatch on it once, so every dialect in a
    /// family shares one encoder and one decoder.
    fn family(self) -> Family {
        match self {
            Self::Qwen3 => Family::Qwen(qwen::Format::Hermes),
            Self::Qwen3Coder => Family::Qwen(qwen::Format::Coder),
            Self::Mistral | Self::LlamaJson | Self::DeepSeek | Self::Kimi => Family::Token,
            _ => Family::Addressed,
        }
    }
}

/// The three wire families. Qwen formats live in [`qwen`]; token and addressed forms in their modules.
#[derive(Clone, Copy)]
enum Family {
    Qwen(qwen::Format),
    Token,
    Addressed,
}

/// Catalog for the token and addressed families: the offered schemas and one example call.
fn generic_catalog(tools: &[Value], example: &str) -> Result<String> {
    Ok(format!(
        "# Tools\n\nAvailable functions (JSON Schema):\n{}\n\nWhen calling a function, reply only with complete calls in this format:\n{example}\nResults follow in <tool_response> blocks, in call order. Answer normally when no call is needed.",
        serde_json::to_string(tools)?
    ))
}

/// Offered functions by name. Each name must be non-empty and unique; the catalog and lifting both
/// rely on it. What a name may hold beyond that is each wire format's own check.
fn named_functions(tools: &[Value]) -> Result<BTreeMap<&str, &Value>> {
    let mut functions = BTreeMap::new();
    for tool in tools {
        let name = tool["function"]["name"]
            .as_str()
            .filter(|name| !name.is_empty())
            .context("tool definitions need a function name")?;
        ensure!(
            functions.insert(name, &tool["function"]).is_none(),
            "tool name {name:?} is offered more than once"
        );
    }
    Ok(functions)
}

/// Message content as parts. Only text and image parts are representable.
fn parts_of(content: &Value) -> Result<Vec<Value>> {
    match content {
        Value::Null => Ok(Vec::new()),
        Value::String(text) if text.is_empty() => Ok(Vec::new()),
        Value::String(text) => Ok(vec![text_part(text)]),
        Value::Array(parts) => parts
            .iter()
            .map(|part| match part["type"].as_str() {
                Some("text") if part["text"].is_string() => Ok(part.clone()),
                Some("image_url") if part["image_url"]["url"].is_string() => Ok(part.clone()),
                other => bail!(
                    "tool dialect cannot represent {} content parts without loss",
                    other.unwrap_or("untyped")
                ),
            })
            .collect(),
        _ => bail!("message content must be text or content parts"),
    }
}

/// A tool result's parts, between wrappers. Raw wrapper delimiters in its text are written as HTML
/// entities (see [`escape_result_delimiters`]), so the only raw `<tool_response>` tags in the
/// prompt are the ones this module writes around each result.
fn result_parts(message: &Value) -> Result<Vec<Value>> {
    let mut parts = parts_of(&message["content"]).context("tool result content")?;
    for part in &mut parts {
        if part["type"] == "text" {
            let escaped = part["text"].as_str().map(escape_result_delimiters);
            if let Some(escaped) = escaped {
                part["text"] = Value::String(escaped);
            }
        }
    }
    Ok(parts)
}

/// Escape the escape character first, so literal entities and escaped delimiters remain distinct.
fn escape_result_delimiters(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace(RESULT_OPEN, "&lt;tool_response&gt;")
        .replace(RESULT_CLOSE, "&lt;/tool_response&gt;")
}

fn plain_text(parts: &[Value]) -> Result<String> {
    let mut text = String::new();
    for part in parts {
        match part["text"].as_str() {
            Some(piece) if part["type"] == "text" => text.push_str(piece),
            _ => bail!("assistant images cannot be merged into a text tool call"),
        }
    }
    Ok(text)
}

/// One message content: a string when every part is text, otherwise the parts themselves.
fn join_parts(parts: Vec<Value>) -> Value {
    match plain_text(&parts) {
        Ok(text) => Value::String(text),
        Err(_) => Value::Array(parts),
    }
}

fn text_part(text: &str) -> Value {
    json!({"type":"text","text":text})
}

#[cfg(test)]
mod tests;
