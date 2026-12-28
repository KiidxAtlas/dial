//! `session_panel`: the private terminal's `/cost`, `/context`, `/tools`, `/session` and `/status`
//! reports, and `/tools schema` (`schemas`), rendered by the authority from the active agent so every client shows the same text.
//! Read-only; `context` may include the caller's unsent queued and draft input in its estimate.
use super::{ErrorCode, coded};
use crate::agent::Agent;
use anyhow::Result;
use serde_json::{Value, json};

/// Bounds for caller-supplied unsent input counted by the `context` estimate.
const MAX_PENDING: usize = 64;
const MAX_PENDING_BYTES: usize = 1024 * 1024;

pub(in crate::rpc) fn pending(params: &Value) -> Result<Vec<Value>> {
    let invalid = || {
        coded(
            ErrorCode::InvalidParams,
            "pending must be at most 64 strings totalling 1 MiB",
        )
    };
    let Some(items) = params.get("pending") else {
        return Ok(Vec::new());
    };
    let items = items
        .as_array()
        .filter(|items| items.len() <= MAX_PENDING)
        .ok_or_else(invalid)?;
    if params["view"] != "context" && !items.is_empty() {
        return Err(coded(
            ErrorCode::InvalidParams,
            "pending applies only to the context view",
        ));
    }
    let mut total = 0;
    items
        .iter()
        .map(|item| {
            let text = item.as_str().ok_or_else(invalid)?;
            total += text.len();
            (total <= MAX_PENDING_BYTES)
                .then(|| json!({"role":"user","content":text}))
                .ok_or_else(invalid)
        })
        .collect()
}

/// The one tool a `schemas` request asks for in full.
pub(in crate::rpc) fn tool(params: &Value) -> Result<Option<&str>> {
    match params.get("tool") {
        None => Ok(None),
        Some(Value::String(name)) if params["view"] == "schemas" && !name.is_empty() => {
            Ok(Some(name))
        }
        Some(_) => Err(coded(
            ErrorCode::InvalidParams,
            "tool must be a tool name and applies only to the schemas view",
        )),
    }
}

/// The report text for `view`, plus the state projection the status view was rendered from.
pub(in crate::rpc) fn render(
    agent: &Agent<'_>,
    view: &str,
    pending: &[Value],
    tool: Option<&str>,
    state: impl FnOnce() -> Value,
) -> Result<(String, Option<Value>)> {
    Ok(match view {
        "cost" => (crate::app::session_cost_text(agent), None),
        "context" => (
            crate::app::render_context(agent, pending).unwrap_or_else(|error| {
                format!("Estimated next request unavailable: {error:#}. Prior usage is not a next-request estimate.")
            }),
            None,
        ),
        "tools" => (crate::app::tools_report(agent), None),
        "schemas" => (
            agent
                .tool_schema_report(tool)
                .map_err(|error| coded(ErrorCode::NotFound, format!("{error:#}")))?,
            None,
        ),
        "session" => (crate::app::session_info_text(agent), None),
        "status" => {
            let state = state();
            (status_text(agent, &state), Some(state))
        }
        _ => return Err(coded(ErrorCode::InvalidParams, "view must be cost, context, tools, schemas, session or status")),
    })
}

pub(in crate::rpc) fn status_text(agent: &Agent<'_>, state: &Value) -> String {
    let model = state["current_model"]["model_id"]
        .as_str()
        .unwrap_or("unknown");
    let approval = state["approval"].as_str().unwrap_or("ask");
    let plan = if state["plan_mode"] == true {
        "on"
    } else {
        "off"
    };
    let config = agent.effective_config();
    format!(
        "Model: {model} · Approval: {} ({approval}) · Plan: {plan}\nConfigured MCP servers: {} · Offered tools: {}\n{}",
        crate::ui::status::approval_label(approval),
        config.mcp.len(),
        agent.tool_names().len(),
        crate::app::session_info_text(agent),
    )
}

#[cfg(test)]
mod tests;
