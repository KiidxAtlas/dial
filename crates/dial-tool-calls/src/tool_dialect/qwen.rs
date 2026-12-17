//! Qwen tool-call wire formats: Hermes JSON calls (`qwen3`) and Coder XML calls (`qwen3-coder`).
//!
//! Each format writes its catalog, replays a call as the trained text and reads a reply back only
//! when its whole text is a run of complete calls to offered tools. Value typing and the JSON
//! spelling used in prompts (Python `json.dumps` separators) are owned here too.

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

pub(super) const CALL_OPEN: &str = "<tool_call>";
const CALL_CLOSE: &str = "</tool_call>";
const FUNCTION_OPEN: &str = "<function=";
const FUNCTION_CLOSE: &str = "</function>";
const PARAMETER_OPEN: &str = "<parameter=";
const PARAMETER_CLOSE: &str = "</parameter>";
/// Text that would end or start a Coder block inside a value, a name or a key. A string value
/// holding one is refused, because the reply grammar could not read it back unambiguously; inside
/// an object or array value it is written with a JSON escape instead (see [`coder_json`]).
const CODER_DELIMITERS: [&str; 4] = [PARAMETER_CLOSE, PARAMETER_OPEN, FUNCTION_CLOSE, CALL_CLOSE];
/// Most parameters one Coder call may carry.
const MAX_PARAMETERS: usize = 128;

const HERMES_HEAD: &str = "# Tools\n\nYou may call one or more functions to assist with the user query.\n\nYou are provided with function signatures within <tools></tools> XML tags:\n<tools>\n";
const HERMES_TAIL: &str = "\n</tools>\n\nFor each function call, return a json object with function name and arguments within <tool_call></tool_call> XML tags:\n<tool_call>\n{\"name\": <function-name>, \"arguments\": <args-json-object>}\n</tool_call>\n\nIf you call a function, reply with only the call block(s), with no text before or after them. Answer normally, without calling a function, whenever no function is needed.";
const CODER_HEAD: &str = "# Tools\n\nYou have access to the following functions:\n\n<tools>\n";
const CODER_TAIL: &str = "\n</tools>\n\nIf you call a function, reply with only the call block, with no text before or after it, in this format:\n\n<tool_call>\n<function=example_function_name>\n<parameter=example_parameter_1>\nvalue_1\n</parameter>\n</function>\n</tool_call>\n\nRequired parameters MUST be specified. Answer normally, without calling a function, whenever no function is needed.";

/// Which Qwen wire format a dialect uses.
#[derive(Clone, Copy)]
pub(super) enum Format {
    /// `qwen3`: `<tool_call>` wrapping one JSON object with `name` and `arguments`.
    Hermes,
    /// `qwen3-coder`: `<tool_call><function=NAME><parameter=KEY>` XML blocks.
    Coder,
}

/// The tool catalog for `format`. Tool names must already be checked by the caller.
pub(super) fn catalog(format: Format, tools: &[Value]) -> Result<String> {
    match format {
        Format::Hermes => hermes_catalog(tools),
        Format::Coder => coder_catalog(tools),
    }
}

/// One call written as this format's trained text.
pub(super) fn call_block(
    format: Format,
    name: &str,
    arguments: &Map<String, Value>,
) -> Result<String> {
    match format {
        Format::Hermes => Ok(format!(
            "{CALL_OPEN}\n{{\"name\": {}, \"arguments\": {}}}\n{CALL_CLOSE}",
            tojson(name)?,
            tojson(arguments)?
        )),
        Format::Coder => coder_call_block(name, arguments),
    }
}

/// Calls in one reply as `(name, arguments)`, or `None` when the text is not exactly a run of
/// complete calls to offered functions.
pub(super) fn decode(
    format: Format,
    text: &str,
    functions: &BTreeMap<&str, &Value>,
) -> Option<Vec<(String, Value)>> {
    let mut calls = Vec::new();
    let mut rest = text.trim();
    while !rest.is_empty() {
        let body = rest.strip_prefix(CALL_OPEN)?;
        let (call, after) = match format {
            Format::Hermes => hermes_call(body, functions)?,
            Format::Coder => coder_call(body, functions)?,
        };
        calls.push(call);
        rest = after.trim_start().strip_prefix(CALL_CLOSE)?.trim_start();
    }
    Some(calls)
}

/// JSON with Python's `json.dumps` separators (`", "` and `": "`), the form Jinja's `tojson` writes in
/// the Qwen templates, so rendered calls and catalogs match the trained text.
pub(super) fn tojson<T: Serialize + ?Sized>(value: &T) -> Result<String> {
    let mut out = Vec::new();
    value.serialize(&mut serde_json::Serializer::with_formatter(
        &mut out,
        PythonStyle,
    ))?;
    Ok(String::from_utf8(out)?)
}

struct PythonStyle;

impl serde_json::ser::Formatter for PythonStyle {
    fn begin_array_value<W: ?Sized + std::io::Write>(
        &mut self,
        writer: &mut W,
        first: bool,
    ) -> std::io::Result<()> {
        if first {
            Ok(())
        } else {
            writer.write_all(b", ")
        }
    }
    fn begin_object_key<W: ?Sized + std::io::Write>(
        &mut self,
        writer: &mut W,
        first: bool,
    ) -> std::io::Result<()> {
        if first {
            Ok(())
        } else {
            writer.write_all(b", ")
        }
    }
    fn begin_object_value<W: ?Sized + std::io::Write>(
        &mut self,
        writer: &mut W,
    ) -> std::io::Result<()> {
        writer.write_all(b": ")
    }
}

fn hermes_catalog(tools: &[Value]) -> Result<String> {
    let lines = tools.iter().map(tojson).collect::<Result<Vec<_>>>()?;
    Ok(format!("{HERMES_HEAD}{}{HERMES_TAIL}", lines.join("\n")))
}

fn coder_catalog(tools: &[Value]) -> Result<String> {
    let mut out = String::from(CODER_HEAD);
    for tool in tools {
        let name = tool["function"]["name"].as_str().unwrap_or_default();
        ensure!(
            !name
                .chars()
                .any(|c| c == '<' || c == '>' || c.is_whitespace()),
            "qwen3-coder tool name {name:?} cannot be written as a function tag"
        );
        let function = &tool["function"];
        let parameters = &function["parameters"];
        out.push_str(&format!("<function>\n<name>{name}</name>\n"));
        if let Some(description) = function["description"].as_str() {
            out.push_str(&format!("<description>{description}</description>\n"));
        }
        out.push_str("<parameters>\n");
        for (key, schema) in parameters["properties"].as_object().into_iter().flatten() {
            out.push_str(&format!(
                "<parameter>\n<name>{key}</name>\n<type>{}</type>\n",
                type_label(schema)
            ));
            if let Some(description) = schema["description"].as_str() {
                out.push_str(&format!("<description>{description}</description>\n"));
            }
            out.push_str("</parameter>\n");
        }
        out.push_str(&format!(
            "<required>{}</required>\n",
            tojson(&json!(required_names(function)))?
        ));
        // The complete parameter schema (enums, item types, nested objects, additionalProperties),
        // so no constraint the tool declared is hidden from the model.
        if !parameters.is_null() {
            out.push_str(&format!(
                "<json_schema>{}</json_schema>\n",
                tojson(parameters)?
            ));
        }
        out.push_str("</parameters>\n</function>\n");
    }
    out.push_str(CODER_TAIL);
    Ok(out)
}

/// The JSON type a schema declares, as written in the catalog.
fn type_label(schema: &Value) -> String {
    match &schema["type"] {
        Value::String(kind) => kind.clone(),
        Value::Array(kinds) => kinds
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join("|"),
        _ => "string".to_string(),
    }
}

fn hermes_call<'a>(
    body: &'a str,
    functions: &BTreeMap<&str, &Value>,
) -> Option<((String, Value), &'a str)> {
    let body = body.trim_start();
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Payload {
        name: String,
        arguments: Map<String, Value>,
    }
    let mut values = serde_json::Deserializer::from_str(body).into_iter::<Payload>();
    let Payload { name, arguments } = values.next()?.ok()?;
    let end = values.byte_offset();
    functions.get(name.as_str())?;
    Some(((name, Value::Object(arguments)), &body[end..]))
}

fn coder_call<'a>(
    body: &'a str,
    functions: &BTreeMap<&str, &Value>,
) -> Option<((String, Value), &'a str)> {
    let head = body.trim_start().strip_prefix(FUNCTION_OPEN)?;
    let (name, mut rest) = head.split_once('>')?;
    if name.contains('<') {
        return None;
    }
    let function = functions.get(name)?;
    let mut arguments = Map::new();
    loop {
        let trimmed = rest.trim_start();
        if let Some(after) = trimmed.strip_prefix(FUNCTION_CLOSE) {
            return Some(((name.to_string(), Value::Object(arguments)), after));
        }
        if arguments.len() == MAX_PARAMETERS {
            return None;
        }
        let (key, value_body) = trimmed.strip_prefix(PARAMETER_OPEN)?.split_once('>')?;
        let schema = property(function, key)?;
        // A key the encoder could not write back (see `coder_call_block`) would break replay.
        if arguments.contains_key(key) || !coder_key(key) {
            return None;
        }
        let (raw, after) = value_body.split_once(PARAMETER_CLOSE)?;
        // Exactly one newline on each side; anything else is not the trained layout.
        let text = raw.strip_prefix('\n')?.strip_suffix('\n')?;
        // A value holding a block delimiter would not replay unambiguously (see `coder_call_block`),
        // so it is not accepted either.
        if CODER_DELIMITERS
            .iter()
            .any(|delimiter| text.contains(delimiter))
        {
            return None;
        }
        let value = typed_value(text, schema)?;
        arguments.insert(key.to_string(), value);
        rest = after;
    }
}

/// The value of one Coder parameter, typed by its offered schema. Only a parameter whose type is
/// `string` (or absent) keeps its text literally. Other types must parse as that JSON type.
fn typed_value(text: &str, schema: &Value) -> Option<Value> {
    let json = || serde_json::from_str::<Value>(text.trim()).ok();
    match scalar_kind(schema)? {
        "string" => Some(Value::String(text.to_string())),
        "integer" => json().filter(|value| value.is_i64() || value.is_u64()),
        "number" => json().filter(Value::is_number),
        "boolean" => json().filter(Value::is_boolean),
        "object" => json().filter(Value::is_object),
        "array" => json().filter(Value::is_array),
        _ => None,
    }
}

/// The single JSON type a schema allows, ignoring `null`. Several non-null types are ambiguous, so
/// a value for them is refused.
fn scalar_kind(schema: &Value) -> Option<&str> {
    match &schema["type"] {
        Value::Null => Some("string"),
        Value::String(kind) => Some(kind.as_str()),
        Value::Array(kinds) => {
            let mut named = kinds
                .iter()
                .filter_map(Value::as_str)
                .filter(|kind| *kind != "null");
            match (named.next(), named.next()) {
                (Some(only), None) => Some(only),
                _ => None,
            }
        }
        _ => None,
    }
}

fn required_names(function: &Value) -> Vec<&str> {
    function["parameters"]["required"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

/// The schema of a declared parameter. An undeclared key is refused, as is any key when the tool
/// declares no parameters.
fn property<'a>(function: &'a Value, key: &str) -> Option<&'a Value> {
    function["parameters"]["properties"].as_object()?.get(key)
}

/// Whether `key` can be written as a `<parameter=KEY>` tag and read back unchanged.
fn coder_key(key: &str) -> bool {
    !key.is_empty()
        && !key
            .chars()
            .any(|c| c == '<' || c == '>' || c.is_whitespace())
}

/// A non-string value as JSON for a parameter body. A block delimiter can only occur inside a JSON
/// string, where its `<` is written as `\u003c`: the reader then sees no delimiter and the JSON
/// parser restores the character, so the value replays unchanged.
fn coder_json(value: &Value) -> Result<String> {
    let mut text = tojson(value)?;
    for delimiter in CODER_DELIMITERS {
        if text.contains(delimiter) {
            text = text.replace(delimiter, &format!("\\u003c{}", &delimiter[1..]));
        }
    }
    Ok(text)
}

fn coder_call_block(name: &str, arguments: &Map<String, Value>) -> Result<String> {
    ensure!(
        !name
            .chars()
            .any(|c| c == '<' || c == '>' || c.is_whitespace()),
        "qwen3-coder tool name {name:?} cannot be written as a function tag"
    );
    let mut out = format!("{CALL_OPEN}\n{FUNCTION_OPEN}{name}>\n");
    for (key, value) in arguments {
        ensure!(
            coder_key(key),
            "qwen3-coder parameter name {key:?} cannot be written as a parameter tag"
        );
        let text = match value {
            Value::String(text) => text.clone(),
            other => coder_json(other)?,
        };
        ensure!(
            !CODER_DELIMITERS
                .iter()
                .any(|delimiter| text.contains(delimiter)),
            "qwen3-coder parameter {key:?} contains a block delimiter and cannot be written unambiguously"
        );
        out.push_str(&format!(
            "{PARAMETER_OPEN}{key}>\n{text}\n{PARAMETER_CLOSE}\n"
        ));
    }
    out.push_str(&format!("{FUNCTION_CLOSE}\n{CALL_CLOSE}"));
    Ok(out)
}
