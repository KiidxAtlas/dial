//! How a local model's chat template marks reasoning, learned by rendering the template.
//!
//! A fake conversation with known reasoning and answer text is rendered, and the text around the
//! reasoning gives the markers. No model runs and no weights are read. Rendering, unlike searching
//! the template source, follows its conditions and macros. Anything unexpected (a template that does
//! not render, markers that also appear without reasoning) yields `None`, which leaves the built-in
//! `<think>` and Inkling handling as it is.

use super::{catalog, local_format};
use crate::llm::markup::ReasoningFraming;
use minijinja::value::{Kwargs, Serde, Value};
use minijinja::{Environment, Error, ErrorKind};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::SystemTime;

const REASONING: &str = "DIALREASONINGPROBE";
const ANSWER: &str = "DIALANSWERPROBE";
/// Template instructions one render may execute. Real templates need a few thousand.
const FUEL: u64 = 200_000;
/// Templates and labels beyond these sizes are not used.
const MAX_TEMPLATE_BYTES: usize = 1 << 20;
const MAX_LABEL_BYTES: usize = 64;
/// How special tokens are written: `<|channel>`, `[THINK]`, `◁think▷`.
const TOKEN_BRACKETS: [(char, char); 3] = [('<', '>'), ('[', ']'), ('◁', '▷')];

#[derive(PartialEq, Eq)]
enum Stamp {
    // Avoid scanning a model header on every request.
    Gguf(PathBuf, u64, Option<SystemTime>),
    // Equal-length edits can share a filesystem timestamp.
    Template([u8; 32]),
}
type Known = BTreeMap<PathBuf, (Stamp, Option<Arc<ReasoningFraming>>)>;
/// Derived markers per model, kept until the files holding the template change.
static KNOWN: LazyLock<Mutex<Known>> = LazyLock::new(Default::default);

/// The markers of a model on disk: a checkpoint directory, a GGUF file, or a directory of GGUFs.
pub(crate) fn for_model(path: &Path) -> Option<Arc<ReasoningFraming>> {
    let gguf = if path.is_file() {
        local_format::gguf_file(path)
    } else {
        // Quantizations of one repository carry the same template.
        local_format::snapshot_ggufs(path).into_iter().next()
    };
    let mut template = None;
    let current = if let Some(file) = &gguf {
        let meta = fs::metadata(file).ok()?;
        Stamp::Gguf(file.clone(), meta.len(), meta.modified().ok())
    } else {
        let source = catalog::chat_template(path)?;
        if source.len() > MAX_TEMPLATE_BYTES {
            return None;
        }
        let digest = Sha256::digest(source.as_bytes());
        template = Some(source);
        Stamp::Template(digest.into())
    };
    if let Ok(known) = KNOWN.lock()
        && let Some((stamp, framing)) = known.get(path)
        && *stamp == current
    {
        return framing.clone();
    }
    if let Some(file) = gguf {
        template = local_format::gguf_info(&file).and_then(|info| info.chat_template);
    }
    let framing = template.as_deref().and_then(derive).map(Arc::new);
    if let Ok(mut known) = KNOWN.lock() {
        known.insert(path.to_owned(), (current, framing.clone()));
    }
    framing
}

/// The markers of a model LM Studio downloaded. When several variants are installed the id does not
/// say which one is loaded, so they must agree.
pub(crate) fn for_lm_studio(model: &str) -> Option<Arc<ReasoningFraming>> {
    agreed(&catalog::lmstudio_model_dirs(model))
}

fn agreed(dirs: &[PathBuf]) -> Option<Arc<ReasoningFraming>> {
    let mut framings = dirs.iter().map(|dir| for_model(dir));
    let first = framings.next()??;
    framings
        .all(|other| other.as_ref() == Some(&first))
        .then_some(first)
}

/// The markers `template` writes around reasoning, when they are special tokens it writes nowhere
/// else. `<think>` tags are left to the filter's built-in rules, which also cover unusual replies.
pub(crate) fn derive(template: &str) -> Option<ReasoningFraming> {
    if template.len() > MAX_TEMPLATE_BYTES {
        return None;
    }
    let template = without_generation_tags(template);
    let env = environment(&template)?;
    let plain = render(&env, false, false).filter(|text| text.contains(ANSWER))?;
    // Some templates keep earlier reasoning only next to a tool call.
    let text = [false, true]
        .into_iter()
        .filter_map(|call| render(&env, true, call))
        .find(|text| text.contains(REASONING))?;
    let (before, after) = text.split_once(REASONING)?;
    let (token, words) = last_token(before)?;
    let close = first_token(after)?;
    if ["<think>", "<thinking>"].contains(&token) || plain.contains(token) || plain.contains(close)
    {
        return None;
    }
    // Only a whole line can be told apart from the text that follows it.
    let label = words
        .strip_suffix('\n')
        .filter(|line| {
            !line.trim().is_empty() && !line.contains('\n') && words.len() <= MAX_LABEL_BYTES
        })
        .map(|_| words.to_owned());
    let line = label.as_deref().unwrap_or_default().trim_end();
    Some(ReasoningFraming {
        open: format!("{token}{line}"),
        close: close.to_owned(),
        label,
    })
}

/// The last special token in `text` and the plain text after it.
fn last_token(text: &str) -> Option<(&str, &str)> {
    let (end, open, close) = TOKEN_BRACKETS
        .iter()
        .filter_map(|&(open, close)| Some((text.rfind(close)?, open, close)))
        .max_by_key(|&(end, _, _)| end)?;
    let (head, rest) = text.split_at(end + close.len_utf8());
    let token = &head[head.rfind(open)?..];
    is_token(token).then_some((token, rest))
}

/// The special token `text` starts with, after any whitespace.
fn first_token(text: &str) -> Option<&str> {
    let text = text.trim_start();
    let (_, close) = TOKEN_BRACKETS
        .iter()
        .find(|(open, _)| text.starts_with(*open))?;
    let token = &text[..text.find(*close)? + close.len_utf8()];
    is_token(token).then_some(token)
}

fn is_token(text: &str) -> bool {
    text.chars().count() > 2 && !text.contains(char::is_whitespace)
}

/// `{% generation %}` marks training spans for Transformers and prints nothing. A condition that
/// always holds behaves the same and keeps the tag's whitespace control.
fn without_generation_tags(template: &str) -> String {
    static TAG: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"\{%([-+]?)\s*(end)?generation\s*([-+]?)%\}")
            .expect("the pattern is a constant")
    });
    TAG.replace_all(template, |tag: &regex::Captures<'_>| {
        let keyword = if tag.get(2).is_some() {
            "endif"
        } else {
            "if true"
        };
        format!("{{%{} {keyword} {}%}}", &tag[1], &tag[3])
    })
    .into_owned()
}

/// The names and settings Transformers and llama.cpp give a chat template. It can reach no files,
/// clock or network.
fn environment(template: &str) -> Option<Environment<'_>> {
    let mut env = Environment::new();
    env.set_syntax(
        minijinja::syntax::SyntaxConfig::builder()
            .trim_blocks(true)
            .lstrip_blocks(true)
            .build()
            .ok()?,
    );
    env.set_fuel(Some(FUEL));
    env.set_unknown_method_callback(minijinja_contrib::pycompat::unknown_method_callback);
    env.add_function("raise_exception", |message: String| {
        Err::<String, _>(Error::new(ErrorKind::InvalidOperation, message))
    });
    env.add_function("strftime_now", |_format: String| "2026-01-01".to_owned());
    // Transformers' `tojson` takes options such as `ensure_ascii`; none matters to the markers.
    env.add_filter("tojson", |value: Value, _options: Kwargs| {
        serde_json::to_string(&value).unwrap_or_default()
    });
    env.add_template("chat", template).ok()?;
    Some(env)
}

/// One finished exchange; `call` makes the assistant call a tool instead of answering.
fn render(env: &Environment<'_>, reasoning: bool, call: bool) -> Option<String> {
    let mut assistant = json!({"role": "assistant", "content": if call { "" } else { ANSWER }});
    if reasoning {
        // Templates disagree on the name; each reads its own.
        for name in ["reasoning_content", "reasoning", "thinking"] {
            assistant[name] = json!(REASONING);
        }
    }
    let mut messages = vec![json!({"role": "user", "content": "hi"})];
    if call {
        assistant["tool_calls"] = json!([{"id": "call00001", "type": "function",
            "function": {"name": "probe", "arguments": {"a": "b"}}}]);
        messages.push(assistant);
        messages.push(
            json!({"role": "tool", "tool_call_id": "call00001", "name": "probe",
            "content": "ok"}),
        );
    } else {
        messages.push(assistant);
    }
    let context = json!({
        "messages": messages,
        "add_generation_prompt": false,
        "enable_thinking": true,
        "preserve_thinking": true,
        "bos_token": "",
        "eos_token": "",
    });
    env.get_template("chat").ok()?.render(Serde(context)).ok()
}

#[cfg(test)]
mod tests;
