//! Addressed whole-answer call forms: Inkling message frames, gpt-oss harmony commentary calls, GLM
//! `<arg_key>`/`<arg_value>` blocks, Llama 4 style Python lists and strict fenced JSON.
//!
//! Each form has one encoder, which writes the single call the model is shown, and one decoder that
//! reads a reply only when its whole text is a run of complete calls separated by whitespace. Prose,
//! a truncated or malformed frame, or a stray tag anywhere makes the reply not a call at all, so
//! nothing in it runs. [`encode`] returns only text that [`decode`] reads back as the same call, so
//! a value or a name is never changed on replay.
//!
//! GLM values are always JSON when they are written (`<arg_value>"Paris"</arg_value>`, `<arg_value>3`,
//! `<arg_value>{"a":1}`), so a value keeps its type. On read, a value that is not JSON is a string,
//! and a parameter the offered schema declares as a string takes any value that is not a JSON
//! string as its literal text (see [`glm_value`]).

use super::ToolDialect;
use crate::llm::text_tool_calls::{inkling, pythonic};
use anyhow::{Result, bail, ensure};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

const INKLING_MESSAGE: &str = "<|message_model|>";
const INKLING_INVOKE: &str = "<|content_invoke_tool_json|>";
const INKLING_END: &str = "<|end_message|>";
const HARMONY_START: &str = "<|start|>assistant";
const HARMONY_CHANNEL: &str = "<|channel|>";
const HARMONY_MESSAGE: &str = "<|message|>";
const HARMONY_CALL_END: &str = "<|call|>";
const HARMONY_TO: &str = "to=functions.";
const GLM_CALL: &str = "<tool_call>";
const GLM_CALL_END: &str = "</tool_call>";
const GLM_KEY: &str = "<arg_key>";
const GLM_KEY_END: &str = "</arg_key>";
const GLM_VALUE: &str = "<arg_value>";
const GLM_VALUE_END: &str = "</arg_value>";
const PYTHON_START: &str = "<|python_start|>";
const PYTHON_END: &str = "<|python_end|>";
const FENCE: &str = "```";
/// Longest tool name any addressed form accepts (the Inkling header bound).
const MAX_NAME: usize = 256;

/// One complete call as a model should write it, shown in the tool catalog.
pub(super) fn example(d: ToolDialect) -> &'static str {
    match d {
        ToolDialect::Inkling => concat!(
            "<|message_model|>get_weather<|content_invoke_tool_json|>",
            "{\"args\":{\"city\":\"Paris\"},\"name\":\"get_weather\"}<|end_message|>"
        ),
        ToolDialect::Harmony => concat!(
            "<|channel|>commentary to=functions.get_weather <|constrain|>json<|message|>",
            "{\"city\":\"Paris\"}<|call|>"
        ),
        ToolDialect::Glm => concat!(
            "<tool_call>get_weather\n<arg_key>city</arg_key>\n",
            "<arg_value>\"Paris\"</arg_value>\n</tool_call>"
        ),
        ToolDialect::Pythonic => "[get_weather(city=\"Paris\")]",
        ToolDialect::FencedJson => {
            "```json\n{\"arguments\":{\"city\":\"Paris\"},\"name\":\"get_weather\"}\n```"
        }
        _ => "",
    }
}

/// `text` as one call frame of `d`, for `name` with `args`. The frame is checked by reading it back:
/// a call the reader would not return unchanged is refused rather than written with altered data.
pub(super) fn encode(d: ToolDialect, name: &str, args: &Map<String, Value>) -> Result<String> {
    ensure!(
        valid_name(name),
        "tool name {name:?} cannot be written as a {d:?} call"
    );
    let text = match d {
        ToolDialect::Inkling => format!(
            "{INKLING_MESSAGE}{name}{INKLING_INVOKE}{}{INKLING_END}",
            json!({"name": name, "args": args})
        ),
        ToolDialect::Harmony => format!(
            "{HARMONY_CHANNEL}commentary {HARMONY_TO}{name} <|constrain|>json{HARMONY_MESSAGE}{}{HARMONY_CALL_END}",
            Value::Object(args.clone())
        ),
        ToolDialect::Glm => glm_frame(name, args),
        ToolDialect::Pythonic => python_frame(name, args)?,
        ToolDialect::FencedJson => format!(
            "{FENCE}json\n{}\n{FENCE}",
            json!({"name": name, "arguments": args})
        ),
        other => bail!("{other:?} is not an addressed tool dialect"),
    };
    ensure!(
        decode(d, &text) == Some(vec![(name.to_owned(), Value::Object(args.clone()))]),
        "{d:?} cannot write this call without changing it"
    );
    Ok(text)
}

/// Refuses an offer this form could never call, so a tool is not advertised that the model cannot
/// reach. Only the Python list form restricts names beyond what [`encode`] checks on replay: its
/// callee and its keyword arguments must be names the reader takes.
pub(super) fn check_offer(d: ToolDialect, tools: &[Value]) -> Result<()> {
    if d != ToolDialect::Pythonic {
        return Ok(());
    }
    for tool in tools {
        let function = &tool["function"];
        let name = function["name"].as_str().unwrap_or_default();
        ensure!(
            valid_name(name) && pythonic::is_name(name),
            "pythonic tool name {name:?} cannot be written as a Python call; choose another tool call format or remove the tool"
        );
        for key in function["parameters"]["properties"]
            .as_object()
            .into_iter()
            .flat_map(Map::keys)
        {
            ensure!(
                pythonic::is_name(key),
                "pythonic tool {name:?} parameter {key:?} cannot be written as a keyword argument; choose another tool call format or remove the tool"
            );
        }
    }
    Ok(())
}

/// The calls in `text` as `(name, arguments)`, when its whole text (ignoring surrounding whitespace)
/// is one or more complete frames of `d`. `None` for anything else, including an empty run.
pub(super) fn decode(d: ToolDialect, text: &str) -> Option<Vec<(String, Value)>> {
    decode_typed(d, text, None)
}

/// [`decode`] for a reply to an offer of `functions` (name to function definition). GLM values are
/// typed by the parameter schemas; the other forms carry their own types.
pub(super) fn decode_offered(
    d: ToolDialect,
    text: &str,
    functions: &BTreeMap<&str, &Value>,
) -> Option<Vec<(String, Value)>> {
    decode_typed(d, text, Some(functions))
}

fn decode_typed(
    d: ToolDialect,
    text: &str,
    functions: Option<&BTreeMap<&str, &Value>>,
) -> Option<Vec<(String, Value)>> {
    let text = text.trim();
    let calls = match d {
        ToolDialect::Inkling => inkling_run(text),
        ToolDialect::Harmony => harmony_run(text),
        ToolDialect::Glm => glm_run(text, functions),
        ToolDialect::Pythonic => pythonic_run(text),
        ToolDialect::FencedJson => fenced_run(text),
        _ => None,
    }?;
    (!calls.is_empty()).then_some(calls)
}

/// Tool names are plain words (with `.` and `-` allowed), so each form can read them back exactly.
fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= MAX_NAME && name.chars().all(name_char)
}

fn name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')
}

fn inkling_run(text: &str) -> Option<Vec<(String, Value)>> {
    // The reader scans for frame starts, so any text before the first frame must be empty.
    let (prose, calls) = inkling::extract(text)?;
    if !prose.trim().is_empty() {
        return None;
    }
    Some(
        calls
            .into_iter()
            .map(|call| (call.name, call.arguments))
            .collect(),
    )
}

/// `[<|start|>assistant] HEADER<|message|>{json}<|call|>`. HEADER names the commentary channel and
/// `to=functions.NAME` in either order (see [`harmony_header`]). The call end is required: a frame cut
/// off before it is not a call, so a truncated reply never runs.
fn harmony_run(mut text: &str) -> Option<Vec<(String, Value)>> {
    let mut calls = Vec::new();
    loop {
        let rest = text
            .strip_prefix(HARMONY_START)
            .map_or(text, str::trim_start);
        let (header, body) = rest.split_once(HARMONY_MESSAGE)?;
        let name = harmony_header(header)?;
        let body = body.trim_start();
        let mut values = serde_json::Deserializer::from_str(body).into_iter::<Value>();
        let arguments @ Value::Object(_) = values.next()?.ok()? else {
            return None;
        };
        let rest = body[values.byte_offset()..].trim_start();
        text = rest.strip_prefix(HARMONY_CALL_END)?.trim_start();
        calls.push((name.to_owned(), arguments));
        if text.is_empty() {
            return Some(calls);
        }
    }
}

/// The function name in a harmony header, which is either `<|channel|>commentary to=functions.NAME`
/// (the form this module writes) or `to=functions.NAME<|channel|>commentary`, the placement the
/// gpt-oss docs give. The channel must be `commentary`; an optional `json` or `<|constrain|>json`
/// may follow.
fn harmony_header(header: &str) -> Option<&str> {
    let header = header.trim();
    let (name, tail) = match header.strip_prefix(HARMONY_CHANNEL) {
        Some(after) => {
            let after = after
                .trim_start()
                .strip_prefix("commentary")?
                .trim_start()
                .strip_prefix(HARMONY_TO)?;
            split_name(after)
        }
        None => {
            let (name, tail) = split_name(header.strip_prefix(HARMONY_TO)?);
            let tail = tail
                .trim_start()
                .strip_prefix(HARMONY_CHANNEL)?
                .trim_start()
                .strip_prefix("commentary")?;
            (name, tail)
        }
    };
    (!name.is_empty() && matches!(tail.trim(), "" | "json" | "<|constrain|>json")).then_some(name)
}

/// Splits the leading run of name characters from `text`.
fn split_name(text: &str) -> (&str, &str) {
    let end = text.find(|c: char| !name_char(c)).unwrap_or(text.len());
    text.split_at(end)
}

/// One frame with every value as JSON. A value end tag inside a JSON string is written with its `<`
/// as `\u003c`, which the JSON parser restores, so no value can close its own tag early.
fn glm_frame(name: &str, args: &Map<String, Value>) -> String {
    let mut out = format!("{GLM_CALL}{name}\n");
    for (key, value) in args {
        let value = value
            .to_string()
            .replace(GLM_VALUE_END, "\\u003c/arg_value>");
        out.push_str(&format!(
            "{GLM_KEY}{key}{GLM_KEY_END}\n{GLM_VALUE}{value}{GLM_VALUE_END}\n"
        ));
    }
    out.push_str(GLM_CALL_END);
    out
}

/// `<tool_call>NAME` then `<arg_key>K</arg_key><arg_value>V</arg_value>` pairs and `</tool_call>`.
/// With the offered `functions`, each value is typed by its parameter schema (see [`glm_value`]).
fn glm_run(
    mut text: &str,
    functions: Option<&BTreeMap<&str, &Value>>,
) -> Option<Vec<(String, Value)>> {
    let mut calls = Vec::new();
    loop {
        let body = text.strip_prefix(GLM_CALL)?.trim_start();
        let name_len = body.find(|c: char| !name_char(c)).unwrap_or(body.len());
        let (name, rest) = body.split_at(name_len);
        if name.is_empty() {
            return None;
        }
        let properties = functions
            .and_then(|functions| functions.get(name))
            .and_then(|function| function["parameters"]["properties"].as_object());
        let mut rest = rest.trim_start();
        let mut arguments = Map::new();
        loop {
            if let Some(after) = rest.strip_prefix(GLM_CALL_END) {
                rest = after;
                break;
            }
            let (key, after) = rest.strip_prefix(GLM_KEY)?.split_once(GLM_KEY_END)?;
            let key = key.trim();
            if key.is_empty() || key.contains('<') {
                return None;
            }
            let (raw, after) = after
                .trim_start()
                .strip_prefix(GLM_VALUE)?
                .split_once(GLM_VALUE_END)?;
            let value = glm_value(raw, properties.and_then(|properties| properties.get(key)));
            if arguments.insert(key.to_owned(), value).is_some() {
                return None;
            }
            rest = after.trim_start();
        }
        calls.push((name.to_owned(), Value::Object(arguments)));
        text = rest.trim_start();
        if text.is_empty() {
            return Some(calls);
        }
    }
}

/// A GLM value. A JSON string is always that string, the form this module writes. Otherwise a
/// parameter whose `schema` declares a string keeps the raw text exactly, so `42`, `true`, a JSON
/// document or indented code written unquoted is not retyped or trimmed. Any other value is JSON
/// when it parses as JSON, and its trimmed text as a string when it does not.
fn glm_value(raw: &str, schema: Option<&Value>) -> Value {
    let text = raw.trim();
    let (string, nullable) = schema.map_or((false, false), declared_string);
    match serde_json::from_str::<Value>(text) {
        Ok(Value::String(value)) => Value::String(value),
        Ok(Value::Null) if nullable => Value::Null,
        _ if string => Value::String(raw.to_owned()),
        Ok(value) => value,
        Err(_) => Value::String(text.to_owned()),
    }
}

/// Whether `schema` declares a string as its only type besides `null`, and whether it allows `null`.
fn declared_string(schema: &Value) -> (bool, bool) {
    match &schema["type"] {
        Value::String(kind) => (kind == "string", false),
        Value::Array(kinds) => {
            let mut named = kinds.iter().filter(|kind| *kind != "null");
            let string =
                matches!((named.next(), named.next()), (Some(kind), None) if kind == "string");
            (string, kinds.iter().any(|kind| kind == "null"))
        }
        _ => (false, false),
    }
}

fn python_frame(name: &str, args: &Map<String, Value>) -> Result<String> {
    ensure!(
        pythonic::is_name(name),
        "Python call name {name:?} cannot be written as a callee"
    );
    let mut parts = Vec::with_capacity(args.len());
    for (key, value) in args {
        ensure!(
            pythonic::is_name(key),
            "Python argument name {key:?} cannot be written as a keyword"
        );
        parts.push(format!("{key}={}", python_value(value)?));
    }
    Ok(format!("[{name}({})]", parts.join(", ")))
}

/// A Python literal the reader turns back into the same value. Integers beyond `i64` would read as
/// floats, so they are refused.
fn python_value(value: &Value) -> Result<String> {
    Ok(match value {
        Value::Null => "None".into(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        Value::Number(number) if number.is_f64() => number.to_string(),
        Value::Number(number) => match number.as_i64() {
            Some(int) => int.to_string(),
            None => bail!("integer {number} is too large for a Python literal"),
        },
        Value::String(text) => python_string(text),
        Value::Array(items) => {
            let items = items.iter().map(python_value).collect::<Result<Vec<_>>>()?;
            format!("[{}]", items.join(", "))
        }
        Value::Object(map) => {
            let mut pairs = Vec::with_capacity(map.len());
            for (key, value) in map {
                pairs.push(format!("{}: {}", python_string(key), python_value(value)?));
            }
            format!("{{{}}}", pairs.join(", "))
        }
    })
}

/// A double-quoted literal with the escapes the reader understands.
fn python_string(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Calls as a Python list, optionally wrapped in matched Llama 4 `<|python_start|>`/`<|python_end|>`
/// markers. A run is one or more lists, each with at least one call. Nothing is evaluated.
fn pythonic_run(text: &str) -> Option<Vec<(String, Value)>> {
    let mut rest = match text.strip_prefix(PYTHON_START) {
        Some(inner) => inner.trim_end().strip_suffix(PYTHON_END)?,
        None => text,
    };
    let mut calls = Vec::new();
    loop {
        let (frame, after) = pythonic::parse_prefix(rest)?;
        if frame.is_empty() {
            return None;
        }
        calls.extend(frame);
        rest = after.trim_start();
        if rest.is_empty() {
            return Some(calls);
        }
    }
}

/// One or more ```` ```json ```` fenced blocks, each holding an object with exactly `name` and
/// `arguments` (an object). The object is read as a JSON stream, so a fence inside a string argument
/// is data, and the block ends at the fence that follows the object. Other fences are not calls.
fn fenced_run(mut text: &str) -> Option<Vec<(String, Value)>> {
    let mut calls = Vec::new();
    loop {
        let (info, body) = text.strip_prefix(FENCE)?.split_once('\n')?;
        let info = info.trim();
        if !(info.is_empty() || info.eq_ignore_ascii_case("json")) {
            return None;
        }
        let body = body.trim_start();
        let mut values = serde_json::Deserializer::from_str(body).into_iter::<Value>();
        let Value::Object(object) = values.next()?.ok()? else {
            return None;
        };
        let after = body[values.byte_offset()..]
            .trim_start()
            .strip_prefix(FENCE)?;
        if object.len() != 2 {
            return None;
        }
        let name = object
            .get("name")?
            .as_str()
            .filter(|name| !name.is_empty())?;
        let arguments @ Value::Object(_) = object.get("arguments")?.clone() else {
            return None;
        };
        calls.push((name.to_owned(), arguments));
        text = after.trim_start();
        if text.is_empty() {
            return Some(calls);
        }
    }
}

#[cfg(test)]
mod tests;
