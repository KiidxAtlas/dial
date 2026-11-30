//! Token-delimited tool-call wire formats: Mistral `[TOOL_CALLS]`, Llama JSON objects, and the
//! DeepSeek and Kimi section markers. Each call is written as one canonical block by [`encode`].
//! [`decode`] reads a whole reply as a run of such blocks: canonical blocks joined by whitespace
//! (the form assistant history replays with), a section wrapper, or a bare call. Nothing else is
//! accepted, so prose, truncation, unknown or repeated call fields and malformed JSON all refuse.
//! A key repeated inside the arguments object is ordinary JSON and keeps its last value.
//!
//! JSON values are read by serde's stream deserializer, so a `]`, a fence, or a marker spelled
//! inside a JSON string is data, not a delimiter. Tool names are restricted to ASCII letters,
//! digits, `_`, `-` and `.`, which keeps every name unambiguous against the markers around it.

use super::ToolDialect;
use anyhow::{Result, bail, ensure};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

const MISTRAL_OPEN: &str = "[TOOL_CALLS]";

const LLAMA_TAG: &str = "<|python_tag|>";
const LLAMA_EOM: &str = "<|eom_id|>";
const LLAMA_EOT: &str = "<|eot_id|>";
const MISTRAL_ARGS: &str = "[ARGS]";

const DEEPSEEK_CALLS_OPEN: &str = "<｜tool▁calls▁begin｜>";
const DEEPSEEK_CALLS_CLOSE: &str = "<｜tool▁calls▁end｜>";
const DEEPSEEK_CALL_OPEN: &str = "<｜tool▁call▁begin｜>";
const DEEPSEEK_CALL_CLOSE: &str = "<｜tool▁call▁end｜>";
const DEEPSEEK_SEP: &str = "<｜tool▁sep｜>";
const DEEPSEEK_FENCE_OPEN: &str = "```json\n";
const DEEPSEEK_FENCE_CLOSE: &str = "\n```";

const KIMI_SECTION_OPEN: &str = "<|tool_calls_section_begin|>";
const KIMI_SECTION_CLOSE: &str = "<|tool_calls_section_end|>";
const KIMI_CALL_OPEN: &str = "<|tool_call_begin|>";
const KIMI_CALL_CLOSE: &str = "<|tool_call_end|>";
const KIMI_ARGUMENTS_OPEN: &str = "<|tool_call_argument_begin|>";
const KIMI_PREFIX: &str = "functions.";

/// Longest tool name accepted in either direction.
const MAX_NAME_BYTES: usize = 256;

/// One decoded call: its name and its object of arguments.
type Call = (String, Map<String, Value>);

/// Reads the block that starts a text: its calls and the text after it.
type Block = fn(&str) -> Option<(Vec<Call>, &str)>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MistralCall {
    name: String,
    arguments: Map<String, Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LlamaCall {
    name: String,
    parameters: Map<String, Value>,
}

/// A catalog example in this dialect's call format, with placeholder names. It names the wire
/// form the model is told to produce, and it round-trips through [`decode`].
pub(super) fn example(dialect: ToolDialect) -> &'static str {
    match dialect {
        ToolDialect::Mistral => {
            r#"[TOOL_CALLS][{"name":"example_function_name","arguments":{"example_parameter_1":"value_1"}}]"#
        }
        ToolDialect::LlamaJson => {
            r#"<|python_tag|>{"name":"example_function_name","parameters":{"example_parameter_1":"value_1"}}"#
        }
        ToolDialect::DeepSeek => {
            "<｜tool▁calls▁begin｜><｜tool▁call▁begin｜>function<｜tool▁sep｜>example_function_name\n```json\n{\"example_parameter_1\":\"value_1\"}\n```<｜tool▁call▁end｜><｜tool▁calls▁end｜>"
        }
        ToolDialect::Kimi => {
            "<|tool_calls_section_begin|><|tool_call_begin|>functions.example_function_name:0<|tool_call_argument_begin|>{\"example_parameter_1\":\"value_1\"}<|tool_call_end|><|tool_calls_section_end|>"
        }
        _ => "",
    }
}

/// One call as this dialect's canonical block. Fails when the name cannot be written unambiguously.
pub(super) fn encode(
    dialect: ToolDialect,
    name: &str,
    arguments: &Map<String, Value>,
) -> Result<String> {
    ensure!(
        valid_name(name),
        "tool name {name:?} cannot be written in a token tool format"
    );
    let arguments = serde_json::to_string(arguments)?;
    Ok(match dialect {
        ToolDialect::Mistral => {
            format!("{MISTRAL_OPEN}[{{\"name\":\"{name}\",\"arguments\":{arguments}}}]")
        }
        ToolDialect::LlamaJson => {
            format!("{LLAMA_TAG}{{\"name\":\"{name}\",\"parameters\":{arguments}}}")
        }
        ToolDialect::DeepSeek => format!(
            "{DEEPSEEK_CALLS_OPEN}{DEEPSEEK_CALL_OPEN}function{DEEPSEEK_SEP}{name}\n{DEEPSEEK_FENCE_OPEN}{arguments}{DEEPSEEK_FENCE_CLOSE}{DEEPSEEK_CALL_CLOSE}{DEEPSEEK_CALLS_CLOSE}"
        ),
        ToolDialect::Kimi => format!(
            "{KIMI_SECTION_OPEN}{KIMI_CALL_OPEN}{KIMI_PREFIX}{name}:0{KIMI_ARGUMENTS_OPEN}{arguments}{KIMI_CALL_CLOSE}{KIMI_SECTION_CLOSE}"
        ),
        other => bail!("{other:?} is not a token tool format"),
    })
}

/// The calls in `text`, when the whole text is a run of complete blocks for this dialect, with
/// nothing else in it except whitespace between blocks. `None` otherwise, including for empty text.
pub(super) fn decode(dialect: ToolDialect, text: &str) -> Option<Vec<(String, Value)>> {
    let block: Block = match dialect {
        ToolDialect::Mistral => mistral_block,
        ToolDialect::LlamaJson => llama_block,
        ToolDialect::DeepSeek => deepseek_block,
        ToolDialect::Kimi => kimi_block,
        _ => return None,
    };
    let mut calls = Vec::new();
    let mut rest = text.trim_start();
    while !rest.is_empty() {
        let (found, after) = block(rest)?;
        calls.extend(found);
        rest = after.trim_start();
    }
    if calls.is_empty() || calls.iter().any(|(name, _)| !valid_name(name)) {
        return None;
    }
    Some(
        calls
            .into_iter()
            .map(|(name, arguments)| (name, Value::Object(arguments)))
            .collect(),
    )
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME_BYTES
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
}

/// One JSON value at the start of `text`, and the text after it. Strings inside the value are
/// read as JSON, so their contents never end it early.
fn take<T: DeserializeOwned>(text: &str) -> Option<(T, &str)> {
    let mut stream = serde_json::Deserializer::from_str(text).into_iter::<T>();
    let value = stream.next()?.ok()?;
    let offset = stream.byte_offset();
    Some((value, &text[offset..]))
}

/// `[TOOL_CALLS]` followed by either a JSON array of `{name, arguments}` objects, or the
/// `NAME[ARGS]{…}` form with one call per `[TOOL_CALLS]` block. Whitespace may follow the marker
/// (`[TOOL_CALLS] [{…}]`).
fn mistral_block(text: &str) -> Option<(Vec<Call>, &str)> {
    let body = text.strip_prefix(MISTRAL_OPEN)?.trim_start();
    if body.starts_with('[') {
        let (calls, after): (Vec<MistralCall>, _) = take(body)?;
        if calls.is_empty() {
            return None;
        }
        return Some((
            calls
                .into_iter()
                .map(|call| (call.name, call.arguments))
                .collect(),
            after,
        ));
    }
    let (name, body) = body.split_once(MISTRAL_ARGS)?;
    let (arguments, after) = take::<Map<String, Value>>(body)?;
    Some((vec![(name.to_string(), arguments)], after))
}

/// One `{name, parameters}` object behind `<|python_tag|>`, with an optional `<|eom_id|>` or
/// `<|eot_id|>` end token after it.
fn llama_block(text: &str) -> Option<(Vec<Call>, &str)> {
    let body = text.strip_prefix(LLAMA_TAG)?.trim_start();
    let (call, after): (LlamaCall, _) = take(body)?;
    let after = after
        .strip_prefix(LLAMA_EOM)
        .or_else(|| after.strip_prefix(LLAMA_EOT))
        .unwrap_or(after);
    Some((vec![(call.name, call.parameters)], after))
}

/// A DeepSeek section of one or more calls, or one bare call.
fn deepseek_block(text: &str) -> Option<(Vec<Call>, &str)> {
    wrapped(
        text,
        DEEPSEEK_CALLS_OPEN,
        DEEPSEEK_CALLS_CLOSE,
        deepseek_call,
    )
}

/// `<｜tool▁call▁begin｜>function<｜tool▁sep｜>NAME`, a fenced JSON object, then the call end.
fn deepseek_call(text: &str) -> Option<(Call, &str)> {
    let body = text
        .strip_prefix(DEEPSEEK_CALL_OPEN)?
        .strip_prefix("function")?
        .strip_prefix(DEEPSEEK_SEP)?;
    let (name, body) = body.split_once('\n')?;
    let body = body.strip_prefix(DEEPSEEK_FENCE_OPEN)?;
    let (arguments, body) = take::<Map<String, Value>>(body)?;
    let after = body
        .strip_prefix(DEEPSEEK_FENCE_CLOSE)?
        .strip_prefix(DEEPSEEK_CALL_CLOSE)?;
    Some(((name.to_string(), arguments), after))
}

/// A Kimi section of one or more calls, or one bare call.
fn kimi_block(text: &str) -> Option<(Vec<Call>, &str)> {
    wrapped(text, KIMI_SECTION_OPEN, KIMI_SECTION_CLOSE, kimi_call)
}

/// `<|tool_call_begin|>functions.NAME:INDEX<|tool_call_argument_begin|>{…}<|tool_call_end|>`.
fn kimi_call(text: &str) -> Option<(Call, &str)> {
    let body = text.strip_prefix(KIMI_CALL_OPEN)?;
    let (id, body) = body.split_once(KIMI_ARGUMENTS_OPEN)?;
    let (name, index) = id.strip_prefix(KIMI_PREFIX)?.split_once(':')?;
    (!index.is_empty() && index.bytes().all(|byte| byte.is_ascii_digit())).then_some(())?;
    let (arguments, body) = take::<Map<String, Value>>(body)?;
    let after = body.strip_prefix(KIMI_CALL_CLOSE)?;
    Some(((name.to_string(), arguments), after))
}

/// A wrapped section of calls, or one bare call when the text does not open a section. A section
/// must hold at least one call. Whitespace may separate the calls and the wrapper markers, as it
/// may separate bare calls: a model can write each parallel call on its own line.
fn wrapped<'a>(
    text: &'a str,
    open: &str,
    close: &str,
    call: impl Fn(&'a str) -> Option<(Call, &'a str)>,
) -> Option<(Vec<Call>, &'a str)> {
    let Some(mut body) = text.strip_prefix(open) else {
        let (found, after) = call(text)?;
        return Some((vec![found], after));
    };
    let mut calls = Vec::new();
    loop {
        body = body.trim_start();
        if let Some(after) = body.strip_prefix(close) {
            return (!calls.is_empty()).then_some((calls, after));
        }
        let (found, after) = call(body)?;
        calls.push(found);
        body = after;
    }
}

#[cfg(test)]
mod tests;
