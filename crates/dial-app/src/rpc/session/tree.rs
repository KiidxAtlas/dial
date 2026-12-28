//! `session_tree` and `tree_navigate`: the nodes the terminal's `/tree` picker lists for the open
//! session and the leaf move it makes. Both go through the session's own tree owner, so the move
//! is the same appended branch marker: nothing is deleted and the branch being left stays
//! reachable.
use super::coded;
use crate::agent::Agent;
use crate::storage::checkpoint::Checkpoints;
use crate::storage::redact::redact_text;
use crate::storage::session::{Session, TreeNode, TreeNodeKind};
use anyhow::Result;
use dial_protocol::ErrorCode;
use serde::Deserialize;
use serde_json::{Value, json};

fn kind(node: &TreeNode) -> &'static str {
    match node.kind {
        TreeNodeKind::User => "user",
        TreeNodeKind::Assistant => "assistant",
        TreeNodeKind::Summary => "summary",
        TreeNodeKind::Other => "other",
    }
}

/// One row per navigable node, in display (depth-first) order.
pub(in crate::rpc) fn nodes(nodes: &[TreeNode]) -> Value {
    Value::Array(
        nodes
            .iter()
            .map(|node| {
                json!({
                    "id": node.id,
                    "parent": node.parent,
                    "depth": node.depth,
                    "kind": kind(node),
                    "text": node.text,
                    "label": node.label,
                    "ts": node.ts,
                    "on_active_branch": node.on_active_branch,
                    "current": node.current,
                    "children": node.children,
                })
            })
            .collect(),
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TreeRequest {
    compare_entry_id: Option<String>,
}

/// `session_tree`: listing alone never touches workspace files.
pub(in crate::rpc) fn tree(agent: &Agent<'_>, params: &Value) -> Result<Value> {
    let request: TreeRequest = super::decode_params_or_empty(params)?;
    snapshot(
        agent.session(),
        agent.checkpoints().map(|cp| cp.as_ref()),
        request.compare_entry_id.as_deref(),
    )
}

fn snapshot(
    session: &Session,
    checkpoints: Option<&Checkpoints>,
    target: Option<&str>,
) -> Result<Value> {
    let tree = session.tree();
    let mut result = json!({"session_id":session.id(), "nodes":nodes(&tree)});
    let Some(target) = target else {
        return Ok(result);
    };
    if target.trim().is_empty() {
        return Err(super::invalid("compare_entry_id must not be empty"));
    }
    let by_id: std::collections::HashMap<_, _> =
        tree.iter().map(|node| (node.id.as_str(), node)).collect();
    let mut node = *by_id.get(target).ok_or_else(|| {
        coded(
            ErrorCode::NotFound,
            "entry is not a node of this session's tree",
        )
    })?;
    let mut selected_only = 0;
    let common = loop {
        if node.on_active_branch {
            break Some(node.id.as_str());
        }
        selected_only += 1;
        let Some(parent) = node.parent.as_deref() else {
            break None;
        };
        node = by_id[parent];
    };
    let active_only = tree
        .iter()
        .rev()
        .filter(|n| n.on_active_branch)
        .take_while(|n| Some(n.id.as_str()) != common)
        .count();
    let mut comparison = turn_snapshot(session, checkpoints, target);
    comparison["active"] = tree
        .iter()
        .find(|n| n.current)
        .map(|n| {
            if n.id == target {
                comparison.clone()
            } else {
                turn_snapshot(session, checkpoints, &n.id)
            }
        })
        .unwrap_or(Value::Null);
    comparison["common_ancestor_id"] = json!(common);
    comparison["selected_only"] = json!(selected_only);
    comparison["active_only"] = json!(active_only);
    result["comparison"] = comparison;
    Ok(result)
}

fn turn_snapshot(session: &Session, checkpoints: Option<&Checkpoints>, id: &str) -> Value {
    const LIMIT: usize = 12;
    let evidence = session.tree_turn(id);
    let summary = evidence.summary.unwrap_or(&Value::Null);
    let turn = summary["checkpoint_turn"].as_u64();
    let mut truncated = false;
    let files = summary["changed_files"].as_array().map(|raw| {
        let paths: Vec<_> = raw
            .iter()
            .filter_map(Value::as_str)
            .filter(|path| {
                path.len() <= 4096
                    && !path.contains(['\\', ':'])
                    && !path.chars().any(char::is_control)
                    && crate::storage::experience::safe_path(path)
            })
            .take(LIMIT)
            .collect();
        truncated |= raw.len() > paths.len();
        let matches = checkpoints
            .zip(turn)
            .map(|(cp, turn)| cp.conversation_matches(session.id(), turn, &paths))
            .unwrap_or_default();
        paths
            .iter()
            .enumerate()
            .map(|(i, path)| {
                let status = match matches.get(i) {
                    Some(Some(true)) => "matches",
                    Some(Some(false)) => "differs",
                    _ => "unknown",
                };
                json!({"path":path, "workspace":status})
            })
            .collect::<Vec<_>>()
    });
    let checks = summary["recorded_checks"].as_array().map(|raw| {
        let rows = raw
            .iter()
            .filter_map(|row| {
                let name = redact_text(row["name"].as_str()?);
                let status = redact_text(row["status"].as_str()?);
                Some(json!({
                    "name": name.chars().take(200).collect::<String>(),
                    "status": status.chars().take(64).collect::<String>(),
                    "reused": row["reused"] == true,
                }))
            })
            .take(LIMIT)
            .collect::<Vec<_>>();
        truncated |= raw.len() > rows.len();
        rows
    });
    let answer = evidence.answer.map(|(entry_id, text)| {
        json!({"entry_id":entry_id,"text":redact_text(&text),"truncated":evidence.answer_truncated})
    });
    json!({
        "entry_id":id, "turn":turn, "outcome":summary["outcome"], "answer":answer,
        "files":files, "checks":checks, "checks_current":summary["checks_current"].as_bool(),
        "truncated":truncated,
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NavigateRequest {
    entry_id: String,
}

/// `tree_navigate`: continue the open session from node `entry_id`. A user message comes back
/// as `prefill` for the client to put in its composer; it is not sent.
pub(in crate::rpc) fn navigate(agent: &mut Agent<'_>, params: &Value) -> Result<Value> {
    let params: NavigateRequest = super::decode_params(params)?;
    if params.entry_id.trim().is_empty() {
        return Err(coded(
            ErrorCode::InvalidParams,
            "entry_id must not be empty",
        ));
    }
    if !agent
        .session()
        .tree()
        .iter()
        .any(|node| node.id == params.entry_id)
        && !agent.session().is_tree_answer(&params.entry_id)
    {
        return Err(coded(
            ErrorCode::NotFound,
            format!(
                "entry {} is not a node of this session's tree",
                params.entry_id
            ),
        ));
    }
    let navigation = agent
        .navigate_tree(&params.entry_id)
        .map_err(|error| coded(ErrorCode::Refused, format!("{error:#}")))?;
    if navigation.moved {
        crate::collab::room::sync_host(agent.session());
    }
    Ok(json!({
        "session_id": agent.session().id(),
        "moved": navigation.moved,
        "prefill": navigation.prefill,
    }))
}

#[cfg(test)]
mod tests;
