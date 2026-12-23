//! Clean training records built from verified runs. Activation steering reads the preference
//! pairs; the training crate builds its datasets from the same records.

use crate::storage::store::Store;
use anyhow::Result;
use serde_json::{Value, json};
use std::collections::HashSet;

/// Runtime user messages that answer a malformed tool call or a tool call written as text.
pub const CORRECTIONS: [&str; 2] = [
    "Your tool call was unreadable",
    "That looked like a tool call written as plain text",
];

pub fn render(messages: Vec<Value>, tools: &Value, source: String) -> Value {
    let mut record = json!({"messages":messages,"source":source,"verified":true});
    // The worker rejects an empty schema list, so an agent run without tools carries none.
    if tools.as_array().is_some_and(|t| !t.is_empty()) {
        record["tools"] = tools.clone();
    }
    record
}

/// Training templates expect tool-call arguments as objects, while the OpenAI wire format carries strings.
pub fn objectify(message: &Value) -> Option<Value> {
    let mut message = crate::llm::messages::canonical(message);
    // The execution journal carries a typed error flag. Chat training templates consume the
    // tool's content and call id; drop only a valid flag, retaining malformed/unknown fields so
    // the training validator still rejects them rather than silently repairing the example.
    if message["role"] == "tool" && message["is_error"].is_boolean() {
        message.as_object_mut()?.remove("is_error");
    }
    // Chat Completions can retain an explicit null on a prose reply. This is the
    // same as no calls for a training template; leave every non-null shape to validation.
    if message["role"] == "assistant"
        && message.get("tool_calls").is_some_and(Value::is_null)
        && message["content"]
            .as_str()
            .is_some_and(|text| !text.trim().is_empty())
    {
        message.as_object_mut()?.remove("tool_calls");
    }
    if let Some(calls) = message.get_mut("tool_calls") {
        for call in calls.as_array_mut()? {
            let arguments = call.pointer_mut("/function/arguments")?;
            if let Some(text) = arguments.as_str() {
                *arguments = serde_json::from_str::<Value>(text)
                    .ok()
                    .filter(Value::is_object)?;
            }
        }
    }
    Some(message)
}

pub fn build(payload: &Value, trajectory: i64) -> Option<Value> {
    let mut messages = payload.get("context")?.as_array()?.clone();
    messages.push(payload.get("corrected")?.clone());
    let (clean, _) = clean_path(&messages);
    let mut messages = clean
        .into_iter()
        .map(objectify)
        .collect::<Option<Vec<_>>>()?;
    strip_reasoning(&mut messages, true);
    Some(render(
        messages,
        payload.get("tools")?,
        format!("dial:tool-recovery:{trajectory}"),
    ))
}

/// Reasoning is a training target only on a record's final assistant message; earlier assistant
/// turns stay plain context, the way chat templates replay history at inference.
pub fn strip_reasoning(messages: &mut [Value], keep_final: bool) {
    let last = messages
        .iter()
        .rposition(|m| m["role"] == "assistant")
        .filter(|_| keep_final);
    for (i, message) in messages.iter_mut().enumerate() {
        if Some(i) != last
            && message["role"] == "assistant"
            && let Some(object) = message.as_object_mut()
        {
            object.remove("reasoning_content");
        }
    }
}

/// Provenance allowlist: auto steering only consumes train-split pairs matching a
/// recorded successful tool recovery, never arbitrary preference JSON in a data file.
pub fn steering_pairs(store: &Store) -> Result<HashSet<String>> {
    let mut pairs = HashSet::new();
    for (trajectory, payload) in store.tool_recoveries()? {
        if let Some(record) = build(&payload, trajectory) {
            for pair in verified_preference_pairs(&payload, &record) {
                pairs.insert(serde_json::to_string(&pair)?);
            }
        }
    }
    Ok(pairs)
}

pub fn verified_preference_pairs(payload: &Value, record: &Value) -> Vec<Value> {
    let Some(tools) = payload
        .get("tools")
        .filter(|v| v.as_array().is_some_and(|a| !a.is_empty()))
    else {
        return Vec::new();
    };
    let Some(context) = payload.get("context").and_then(Value::as_array) else {
        return Vec::new();
    };
    let (clean, _) = clean_path(context);
    let Some(mut context) = clean.into_iter().map(objectify).collect::<Option<Vec<_>>>() else {
        return Vec::new();
    };
    // Pairs contrast completions only; reasoning is stripped from both sides and the context.
    strip_reasoning(&mut context, false);
    if context.is_empty()
        || !context.iter().all(well_formed)
        || !context.iter().any(|m| m["role"] == "user")
    {
        return Vec::new();
    }
    let Some(mut chosen) = record["messages"]
        .as_array()
        .and_then(|m| m.last())
        .cloned()
    else {
        return Vec::new();
    };
    strip_reasoning(std::slice::from_mut(&mut chosen), false);
    if chosen["role"] != "assistant" || !well_formed(&chosen) {
        return Vec::new();
    }
    let Some(rejected) = payload.get("rejected").and_then(Value::as_array) else {
        return Vec::new();
    };
    rejected
        .iter()
        .take(3)
        .filter_map(|message| {
            let mut rejected = objectify(message)?;
            strip_reasoning(std::slice::from_mut(&mut rejected), false);
            (rejected["role"] == "assistant" && well_formed(&rejected)).then(|| {
                json!({
                    "context": context, "tools": tools, "chosen": chosen, "rejected": rejected
                })
            })
        })
        .collect()
}

/// The shape the python worker accepts; anything else would abort a whole training run.
pub fn well_formed(message: &Value) -> bool {
    let Some(object) = message.as_object() else {
        return false;
    };
    let text = |key: &str| object.get(key).and_then(Value::as_str);
    let only = |allowed: &[&str]| object.keys().all(|k| allowed.contains(&k.as_str()));
    let reasoning = || {
        object
            .get("reasoning_content")
            .is_none_or(|r| r.as_str().is_some_and(|r| !r.trim().is_empty()))
    };
    match text("role") {
        Some("assistant") if object.contains_key("tool_calls") => {
            only(&["role", "content", "tool_calls", "reasoning_content"])
                && reasoning()
                && object
                    .get("content")
                    .is_none_or(|c| c.is_null() || c.is_string())
                && object["tool_calls"]
                    .as_array()
                    .is_some_and(|calls| !calls.is_empty() && calls.iter().all(well_formed_call))
        }
        Some("assistant") => {
            only(&["role", "content", "reasoning_content"])
                && reasoning()
                && text("content").is_some_and(|c| !c.trim().is_empty())
        }
        Some("tool") => {
            object.len() == 3
                && only(&["role", "content", "tool_call_id"])
                && text("content").is_some()
                && text("tool_call_id").is_some_and(|id| !id.is_empty())
        }
        Some("system" | "user") => {
            object.len() == 2 && text("content").is_some_and(|c| !c.trim().is_empty())
        }
        _ => false,
    }
}

pub fn well_formed_call(call: &Value) -> bool {
    let (Some(call), Some(function)) = (
        call.as_object(),
        call.get("function").and_then(Value::as_object),
    ) else {
        return false;
    };
    call.len() == 3
        && call
            .get("id")
            .and_then(Value::as_str)
            .is_some_and(|id| !id.is_empty())
        && call.get("type").is_some_and(|t| t == "function")
        && function.len() == 2
        && function
            .get("name")
            .and_then(Value::as_str)
            .is_some_and(|n| !n.is_empty())
        && function.get("arguments").is_some_and(Value::is_object)
}

pub fn is_correction(message: &Value) -> bool {
    message["role"] == "user"
        && message["content"]
            .as_str()
            .is_some_and(|c| CORRECTIONS.iter().any(|p| c.trim_start().starts_with(p)))
}

/// A tool answer that shows the call itself was bad (not merely that the work failed).
pub fn is_rejected_call(message: &Value) -> bool {
    message["role"] == "tool"
        && message["content"].as_str().is_some_and(|c| {
            c.trim_start().starts_with("invalid tool call:") || c.trim_start().starts_with("denied")
        })
}

/// The conversation without form failures: correction messages, the assistant turns they answered,
/// and the tool messages that answered rejected calls (plus the turns issuing them). Returns the
/// clean path and the number of assistant turns removed.
pub fn clean_path(messages: &[Value]) -> (Vec<&Value>, usize) {
    let mut removed: Vec<bool> = messages.iter().map(is_correction).collect();
    let mut skipped = 0;
    for (i, message) in messages.iter().enumerate() {
        if message["role"] != "assistant" {
            continue;
        }
        let answers = messages[i + 1..]
            .iter()
            .take_while(|m| m["role"] == "tool")
            .count();
        let bad = messages.get(i + 1).is_some_and(is_correction)
            || messages[i + 1..i + 1 + answers]
                .iter()
                .any(is_rejected_call);
        if bad {
            removed[i..=i + answers].fill(true);
            skipped += 1;
        }
    }
    (
        messages
            .iter()
            .zip(&removed)
            .filter(|(_, r)| !**r)
            .map(|(m, _)| m)
            .collect(),
        skipped,
    )
}
