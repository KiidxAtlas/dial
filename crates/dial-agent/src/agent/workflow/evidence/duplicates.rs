//! Fold only newly encountered repeats. Never infer freshness from a path, call ID or tool name.
use super::*;
use sha2::{Digest, Sha256};

#[derive(Clone)]
pub(super) struct Projection {
    pub(super) text: String,
    identity: [u8; 32],
    delta: bool,
    pub(super) anchor: String,
    anchor_identity: [u8; 32],
}

// Provider IDs can recur in restored or branched sessions. Bind frozen text to its actual
// call and result, including provenance and failure status, not just the provider's ID.
fn identity(call: &Value, result: &Value) -> [u8; 32] {
    let mut hash = Sha256::new();
    serde_json::to_writer(
        &mut dial_core::runtime::fingerprint::Sha256Writer(&mut hash),
        &(call, result),
    )
    .expect("JSON values serialize");
    hash.finalize().into()
}

fn eligible(message: &Value, call: &Value) -> bool {
    let evidence = &message["dial_evidence"];
    if !successful(message)
        || evidence["is_error"] != false
        || !evidence["artifact"]
            .as_str()
            .is_some_and(|uri| uri.starts_with("artifact://"))
        || !message["dial_result_origin"].is_null()
        || message["dial_execution"]["output"]["presentation"] == "partial"
        || message.get("dial_images").is_some()
        || message.get("dial_media").is_some()
        || message.get("dial_provider_content").is_some()
        || call[1]["fresh"] == true
    {
        return false;
    }
    // Ordinary reads carry a typed snapshot. Keep unstamped, explicitly refreshed and
    // otherwise ambiguous resource reads intact (including batch and most remote reads).
    if !evidence["observation"].is_null() || call[0] == "read" {
        return call[0] == "read"
            && evidence["observation"].is_string()
            && evidence["source"]["path"].is_string()
            && evidence["source"]["sha"]
                .as_str()
                .is_some_and(|sha| sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_hexdigit()));
    }
    true
}

// An exact pointer is useful even on medium results. Keep the higher bar for deltas,
// which require the model to reconstruct rows from the anchor.
const MIN_EXACT_BYTES: usize = 512;
const MIN_DELTA_BYTES: usize = 1024;
const MIN_DELTA_SAVINGS: usize = 512;

// Keep coverage, pagination and edit headers verbatim. Omit only byte-identical
// runs at the same result positions; a new file tag requires all its fresh rows.
fn changed_rows(first: &str, old: &str, text: &str, artifact: &str) -> Option<String> {
    let mut before = old.split_inclusive('\n');
    let mut output =
        format!("[Same grep as {first}; full result: {artifact}; retrieve with read.]\n");
    let mut skipped = 0;
    let mut same_header = true;
    let mut consumed = 0;
    for row in text.split_inclusive('\n') {
        consumed += row.len();
        // A split-inclusive row is never empty. Extra trailing rows therefore pass
        // through verbatim; the final iterator check still rejects shorter pages.
        let prior = before.next().unwrap_or_default();
        if row.starts_with('[') || prior.starts_with('[') {
            same_header = row == prior;
        } else if same_header
            && row == prior
            && let Some((path, rest)) = row.split_once(':')
            && !path.is_empty()
            && let Some((number, _)) = rest.split_once(':')
            && number.parse::<usize>().is_ok()
        {
            skipped += 1;
            continue;
        }
        if skipped != 0 {
            output.push_str(&format!("[{skipped} unchanged rows]\n"));
            skipped = 0;
        }
        output.push_str(row);
        // Stop speculative work after 4 KiB, but don't discard an already profitable
        // delta just because the fresh evidence itself is large.
        if output.len() > 4096 && output.len() + MIN_DELTA_SAVINGS > consumed {
            return None;
        }
    }
    if skipped != 0 {
        output.push_str(&format!("[{skipped} unchanged rows]\n"));
    }
    before.next().is_none().then_some(output)
}

// Different commands can fail with different diagnostics but identical generic coaching.
// Shorten only that fixed suffix on newly appended results, never the execution evidence.
fn project_advice(messages: &mut [Value], memo: &mut Supersession, enabled: bool) {
    use crate::agent::{prompts::recovery::TOOL_FAILURE, run::engine::RETRY_BARRIER_NOTICE};

    let mut seen = false;
    for message in messages {
        if message["role"] == "user" {
            seen = false;
        }
        if message["role"] != "tool"
            || message["dial_evidence"]["error_class"] != "nonzero_exit"
            || message["dial_evidence"]["is_error"] != true
            || message["dial_recovery"]["retry"] != "after_correction"
            || message["dial_recovery"]["status"] != "error"
            || message["dial_recovery"]["committed_paths"] != 0
            || message["dial_effects"] != "known"
            || message["dial_execution"]["effects"] != "known"
            || message["dial_recovery"]["effects"] != "known"
            || !message["dial_result_origin"].is_null()
        {
            continue;
        }
        let Some(id) = message["tool_call_id"].as_str().filter(|s| !s.is_empty()) else {
            continue;
        };
        let Some(text) = message["content"].as_str() else {
            continue;
        };
        let Some(before) = text
            .strip_suffix(RETRY_BARRIER_NOTICE)
            .and_then(|s| s.strip_suffix("</dial-notice>"))
            .and_then(|s| s.strip_suffix(TOOL_FAILURE))
        else {
            continue;
        };
        if !before.lines().next_back().is_some_and(|line| {
            line.starts_with("<dial-notice kind=\"tool_failure\">")
                && !line.contains("</dial-notice>")
        }) {
            continue;
        }
        let fresh = enabled && seen && !memo.seen_results.contains(id);
        if !fresh && !memo.short_advice.contains_key(id) {
            seen = true;
            continue;
        }
        let fingerprint = dial_core::sha256_hex(text.as_bytes());
        if fresh {
            memo.short_advice.insert(id.to_owned(), fingerprint.clone());
        }
        if memo.short_advice.get(id) == Some(&fingerprint) {
            message["content"] = json!(format!(
                "{before}Exact retry withheld until arguments or inputs change.</dial-notice>"
            ));
        } else {
            seen = true;
        }
    }
}

pub(super) fn project_duplicates(messages: &mut [Value], memo: &mut Supersession, enabled: bool) {
    if enabled || !memo.short_advice.is_empty() {
        project_advice(messages, memo, enabled);
    }
    if !enabled && memo.duplicates.is_empty() {
        memo.seen_results.extend(
            messages
                .iter()
                .filter_map(|m| m["tool_call_id"].as_str().map(str::to_owned)),
        );
        return;
    }
    let mut recoveries = HashMap::new();
    let mut calls = observation_calls_with_recovery(messages, |id, uri| {
        recoveries
            .entry(id)
            .or_insert_with(Vec::new)
            .push(uri.to_owned());
    });
    let mut ids = HashSet::new();
    let mut results = HashMap::new();
    for message in messages.iter() {
        for call in message["tool_calls"].as_array().into_iter().flatten() {
            if let Some(id) = call["id"].as_str()
                && (!ids.insert(id)
                    || message["role"] != "assistant"
                    || message.get("dial_provider_content").is_some())
            {
                calls.remove(id);
            }
        }
        if let Some(id) = message["tool_call_id"].as_str()
            && (results.insert(id, message).is_some() || !ids.contains(id))
        {
            calls.remove(id);
        }
    }
    let mut retained: HashMap<&Value, (&str, &Value)> = HashMap::new();
    // A model that fetched a hidden result needed it. Do not make it repay that
    // retrieval cost for the same artifact in this turn. Never thaw a sent pointer.
    let mut recovered = HashSet::new();
    for message in messages.iter() {
        if message["role"] == "user" {
            retained.clear();
            recovered.clear();
        } else if let Some(id) = message["tool_call_id"].as_str()
            && let Some(uris) = recoveries.remove(id)
        {
            recovered.extend(uris);
        }
        let Some(id) = message["tool_call_id"].as_str().filter(|id| !id.is_empty()) else {
            continue;
        };
        let fresh = memo.seen_results.insert(id.to_owned());
        let Some(call) = calls.get(id) else {
            memo.duplicates.remove(id);
            retained.clear();
            continue;
        };
        if let Some(saved) = memo.duplicates.get(id) {
            let anchor = saved.anchor.as_str();
            let valid_anchor = match results.get(anchor) {
                Some(original) => {
                    memo.holds_full(anchor)
                        && calls.get(anchor) == Some(call)
                        && identity(call, original) == saved.anchor_identity
                }
                // Existing plain exact pointers remain independently retrievable after
                // compaction. Never leave a delta or a read witness without its context.
                None => !saved.delta && call[0] != "read",
            };
            if !valid_anchor || saved.identity != identity(call, message) {
                memo.duplicates.remove(id);
            } else {
                // A delta cannot anchor another delta.
                if saved.delta {
                    retained.remove(call);
                }
                continue;
            }
        }
        if !enabled || !memo.holds_full(id) || !eligible(message, call) {
            retained.clear();
            continue;
        }
        let Some(text) = message["content"]
            .as_str()
            .filter(|s| s.len() >= MIN_EXACT_BYTES)
        else {
            retained.remove(call);
            continue;
        };
        let Some((first, prior)) = retained.insert(call, (id, message)) else {
            continue;
        };
        if !fresh
            || prior["dial_evidence"]["source"] != message["dial_evidence"]["source"]
            || prior["dial_evidence"]["observation"] != message["dial_evidence"]["observation"]
        {
            continue;
        }
        let old = prior["content"].as_str().unwrap();
        let artifact = message["dial_evidence"]["artifact"].as_str().unwrap();
        if recovered.contains(artifact) {
            continue;
        }
        let exact = old == text;
        let replacement = if exact {
            format!(
                "[Exact repeat of {first} (same arguments and output; not verification). Read {artifact} for full result.]"
            )
        } else if call[0] == "grep"
            && old.len().min(text.len()) >= MIN_DELTA_BYTES
            && let Some(delta) = changed_rows(first, old, text, artifact)
        {
            delta
        } else {
            continue;
        };
        let min_savings = if exact { 256 } else { MIN_DELTA_SAVINGS };
        if replacement.len() + min_savings <= text.len() {
            memo.duplicates.insert(
                id.to_owned(),
                Projection {
                    text: replacement,
                    delta: !exact,
                    identity: identity(call, message),
                    anchor: first.to_owned(),
                    anchor_identity: identity(call, prior),
                },
            );
            if exact {
                retained.insert(call, (first, prior));
            } else {
                retained.remove(call);
            }
        }
    }
}

#[cfg(test)]
mod tests;
