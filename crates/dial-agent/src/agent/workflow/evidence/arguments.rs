//! Artifact-backed projection of plain-history arguments. Durable history is untouched.
use super::*;
use crate::storage::artifact::ArtifactStore;

// A compact draft pointer is well below this size, even for regex-heavy drafts.
const MIN_DRAFT_BYTES: usize = 1024;

#[derive(Clone)]
pub(super) struct ProjectedArgument {
    value: Value,
    draft_saved_bytes: Option<u64>,
}

/// Per prepared request, including reused placeholders. Count decoded content bytes
/// minus the replacement text, not JSON escaping, billed tokens or unique writes.
#[derive(Clone, Copy, Debug, Default, serde::Serialize)]
pub(in crate::agent) struct DraftProjection {
    pub superseded_draft_projections: u64,
    pub superseded_draft_saved_bytes: u64,
}

impl DraftProjection {
    fn record(&mut self, saved: Option<u64>) {
        if let Some(bytes) = saved {
            self.superseded_draft_projections += 1;
            self.superseded_draft_saved_bytes += bytes;
        }
    }
}

/// Require a unique call followed by a unique, positively successful receipt.
fn settled_calls(messages: &[Value]) -> HashSet<String> {
    let mut calls = HashSet::new();
    let mut results = HashSet::new();
    let mut eligible = HashSet::new();
    for message in messages {
        for call in message["tool_calls"].as_array().into_iter().flatten() {
            if let Some(id) = call["id"].as_str().filter(|id| !id.is_empty())
                && !calls.insert(id)
            {
                eligible.remove(id);
                results.insert(id);
            }
        }
        if let Some(id) = message["tool_call_id"].as_str() {
            if results.insert(id)
                && calls.contains(id)
                && successful(message)
                && (message["dial_execution_status"] == "ok"
                    || message["dial_execution"]["status"] == "ok"
                    || message["dial_evidence"]["is_error"] == false
                    || message["is_error"] == false)
            {
                eligible.insert(id.to_owned());
            } else {
                eligible.remove(id);
            }
        }
    }
    eligible
}

pub(in crate::agent) fn project_arguments(
    messages: &mut [Value],
    memo: &mut Supersession,
    artifacts: &ArtifactStore,
    threshold: u32,
    raw_tokens: u64,
    supersede_drafts: bool,
) -> DraftProjection {
    let mut projection = DraftProjection::default();
    if threshold == 0 && !supersede_drafts {
        return projection;
    }
    let eligible = settled_calls(messages);
    let boundary = threshold != 0 && raw_tokens >= memo.argument_boundary.max(u64::from(threshold));
    let mut written = HashSet::new();
    let mut following = 0;
    for message in messages.iter_mut().rev() {
        let old_enough = following >= 8000;
        if boundary {
            following += estimate(message);
        }
        // Opaque provider replay (including signed thinking) is not editable generic history.
        if message["role"] != "assistant" || message.get("dial_provider_content").is_some() {
            continue;
        }
        let Some(calls) = message["tool_calls"].as_array_mut() else {
            continue;
        };
        // Parallel calls do not establish a reliable overwrite order.
        let single = calls.len() == 1;
        for call in calls {
            let Some(id) = call["id"].as_str().filter(|id| eligible.contains(*id)) else {
                continue;
            };
            let saved = memo.arguments.get(id);
            let settled = threshold != 0 && ((boundary && old_enough) || saved.is_some());
            let draft = supersede_drafts && single && call["function"]["name"] == "write";
            if !settled && !draft {
                continue;
            }
            let Some(mut args) = observation_arguments(call) else {
                continue;
            };
            // Even a short replacement supersedes a large draft. Match exact paths only,
            // never inferred aliases, batch writes, or artifact-backed source arguments.
            let superseded = draft
                && args["content"].is_string()
                && args.get("files").is_none()
                && args.get("source").is_none()
                && args["path"]
                    .as_str()
                    .is_some_and(|path| !path.is_empty() && !written.insert(path.to_owned()));
            if !settled && !superseded {
                continue;
            }
            if let Some(saved) = saved {
                projection.record(saved.draft_saved_bytes);
                call["function"]["arguments"] = saved.value.clone();
                continue;
            }
            let field = match call["function"]["name"].as_str() {
                Some("write") => "content",
                Some("bash") => "command",
                _ => continue,
            };
            let min_bytes = if superseded { MIN_DRAFT_BYTES } else { 8192 };
            let encoded = call["function"]["arguments"].is_string();
            let Some(body) = args[field].as_str().filter(|body| body.len() >= min_bytes) else {
                continue;
            };
            let bytes = body.len();
            let Ok(reference) = artifacts.retain(&args.to_string()) else {
                continue;
            };
            let mut draft_saved_bytes = None;
            args[field] = if superseded {
                let pointer = format!(
                    "[Superseded draft, {bytes} bytes; original arguments: {reference}. See later write and receipts. Not executed as shown.]"
                );
                draft_saved_bytes = Some(bytes.saturating_sub(pointer.len()) as u64);
                Value::String(pointer)
            } else {
                let digest = dial_core::sha256_hex(body.as_bytes());
                json!(format!(
                    "[Historical argument body elided: {bytes} bytes, SHA256 {digest}. Exact original arguments: {reference}. This placeholder was never executed; the paired tool result records the actual effects.]"
                ))
            };
            let projected = if encoded {
                json!(args.to_string())
            } else {
                args
            };
            projection.record(draft_saved_bytes);
            memo.arguments.insert(
                id.to_owned(),
                ProjectedArgument {
                    value: projected.clone(),
                    draft_saved_bytes,
                },
            );
            call["function"]["arguments"] = projected;
        }
    }
    if boundary {
        memo.argument_boundary = raw_tokens.saturating_add(u64::from(threshold));
    }
    projection
}

/// Reapply only already-frozen argument projections without creating new ones or advancing
/// the boundary. Used while preserving a cached prompt prefix or snapshotting it for compaction.
pub(in crate::agent) fn replay_projected_arguments(
    messages: &mut [Value],
    memo: &Supersession,
) -> DraftProjection {
    let mut projection = DraftProjection::default();
    if memo.arguments.is_empty() {
        return projection;
    }
    for message in messages.iter_mut() {
        if message["role"] != "assistant" || message.get("dial_provider_content").is_some() {
            continue;
        }
        let Some(calls) = message["tool_calls"].as_array_mut() else {
            continue;
        };
        for call in calls {
            let Some(saved) = call["id"].as_str().and_then(|id| memo.arguments.get(id)) else {
                continue;
            };
            projection.record(saved.draft_saved_bytes);
            call["function"]["arguments"] = saved.value.clone();
        }
    }
    projection
}

#[cfg(test)]
mod tests;
