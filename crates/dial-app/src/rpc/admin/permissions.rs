//! Session permission rules through the owner `/permissions` uses: list, add and remove rules with
//! the same validation, command-prefix normalisation and `--persist` store as the terminal.
//! Indexes are zero-based positions in the list that `list_permission_rules` returns.
use super::{coded, decode_params_or_empty as request, invalid};
use crate::agent::Agent;
use crate::agent::safety::approval::{Effect, PermissionRule, bash_prefix};
use anyhow::Result;
use dial_protocol::ErrorCode;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const MAX_TOOL_BYTES: usize = 128;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListRequest {
    /// Only the reviewed form exposes whether each rule is saved in the project.
    review_session: Option<String>,
}

/// Keep the published RPC add-rule contract distinct from internal/persisted policy effects.
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum AddEffect {
    Allow,
    Deny,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AddRequest {
    effect: AddEffect,
    tool: String,
    #[serde(default)]
    command_prefix: Vec<String>,
    #[serde(default)]
    paths: Vec<String>,
    #[serde(default)]
    persist: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RemoveRequest {
    index: usize,
    #[serde(default)]
    persist: bool,
    expected: Option<ReviewedRule>,
}

/// A compare-and-remove precondition, not a grant or a substitute for controller admission.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ReviewedRule {
    pub(crate) session_id: String,
    pub(crate) rule: PermissionRule,
    pub(crate) saved: bool,
}

fn stale() -> anyhow::Error {
    coded(
        ErrorCode::Conflict,
        "Permission rule or session changed; reopen /permissions. Nothing was removed.",
    )
}

fn saved_rules(agent: &Agent<'_>) -> Result<Vec<PermissionRule>> {
    agent.layout().map_or_else(|| Ok(Vec::new()), load_saved)
}

fn load_saved(layout: &crate::config::paths::Layout) -> Result<Vec<PermissionRule>> {
    crate::agent::safety::approval::load(&layout.state_dir.join("permissions.toml"))
}

/// One rule as the wire shows it: its zero-based index, the persisted fields and the `/permissions` wording.
fn rule_json(index: usize, rule: &PermissionRule) -> Value {
    json!({
        "index": index,
        "effect": rule.effect,
        "tool": rule.tool,
        "command_prefix": rule.command_prefix,
        "paths": rule.paths,
        "scope": rule.scope(),
    })
}

/// Every session rule, in evaluation order. Result: `{rules:[{index, effect, tool, command_prefix, paths, scope}]}`.
pub(in crate::rpc) fn list(agent: &Agent<'_>, params: &Value) -> Result<Value> {
    rules_reply(
        agent.session().id(),
        agent.permission_rules(),
        || saved_rules(agent),
        params,
    )
}

/// The same reply from a published copy of the rules, so it also answers during a turn.
pub(in crate::rpc) fn list_rules(
    session: &str,
    rules: &[PermissionRule],
    layout: &crate::config::paths::Layout,
    params: &Value,
) -> Result<Value> {
    rules_reply(session, rules, || load_saved(layout), params)
}

fn rules_reply(
    session: &str,
    rules: &[PermissionRule],
    saved: impl FnOnce() -> Result<Vec<PermissionRule>>,
    params: &Value,
) -> Result<Value> {
    let params: ListRequest = request(params)?;
    let saved = match &params.review_session {
        Some(reviewed) if reviewed != session => return Err(stale()),
        Some(_) => Some(saved()?),
        None => None,
    };
    let rules: Vec<Value> = rules
        .iter()
        .enumerate()
        .map(|(index, rule)| {
            let mut row = rule_json(index, rule);
            if let Some(saved) = &saved {
                row["saved"] = json!(saved.contains(rule));
            }
            row
        })
        .collect();
    Ok(match params.review_session {
        Some(session) => json!({"session_id": session, "rules": rules}),
        None => json!({"rules": rules}),
    })
}

/// Normalise one requested rule as `/permissions allow|deny` does. A bash prefix is stored as the
/// parsed program and arguments; every rule passes the shared validator before the store sees it,
/// so a bad request is `invalid_params` while a failed save stays `failed`.
fn build_rule(params: AddRequest) -> Result<(PermissionRule, bool)> {
    let tool = params.tool.trim();
    if tool.is_empty() || tool.len() > MAX_TOOL_BYTES || tool.chars().any(char::is_whitespace) {
        return Err(invalid(
            "tool must be a non-empty name without whitespace, at most 128 bytes",
        ));
    }
    let command_prefix = if tool == "bash" {
        if params
            .command_prefix
            .iter()
            .any(|word| word.trim().is_empty())
        {
            return Err(invalid("command_prefix words must not be empty"));
        }
        let words: Vec<String> = params
            .command_prefix
            .iter()
            .map(|word| word.trim().to_owned())
            .collect();
        bash_prefix(&words).map_err(invalid)?
    } else {
        params.command_prefix
    };
    let rule = PermissionRule {
        effect: match params.effect {
            AddEffect::Allow => Effect::Allow,
            AddEffect::Deny => Effect::Deny,
        },
        tool: tool.to_owned(),
        command_prefix,
        paths: params
            .paths
            .into_iter()
            .map(|path| path.trim().to_owned())
            .collect(),
    };
    rule.validate().map_err(invalid)?;
    Ok((rule, params.persist))
}

/// Add a session rule, or save it with the project when `persist` is true.
/// Params: `{effect: allow|deny, tool, command_prefix?: [word], paths?: [glob], persist?: bool}`.
/// Result: `{rule, persisted, count}`, where `rule.index` is the new rule's position.
pub(in crate::rpc) fn add(agent: &mut Agent<'_>, params: &Value) -> Result<Value> {
    let (rule, persist) = build_rule(request(params)?)?;
    let index = agent.permission_rules().len();
    let shown = rule_json(index, &rule);
    agent.add_permission_rule(rule, persist)?;
    Ok(json!({
        "rule": shown,
        "persisted": persist,
        "count": agent.permission_rules().len(),
    }))
}

/// Remove the rule at zero-based `index`, from the session and, when `persist` is true, the saved store.
/// Params: `{index, persist?: bool}`. An index outside the list is `not_found`.
/// Result: `{removed, persisted, count}`.
pub(in crate::rpc) fn remove(agent: &mut Agent<'_>, params: &Value) -> Result<Value> {
    let params: RemoveRequest = request(params)?;
    let Some(rule) = agent.permission_rules().get(params.index) else {
        return Err(if params.expected.is_some() {
            stale()
        } else {
            coded(
                ErrorCode::NotFound,
                format!("no permission rule at index {}", params.index),
            )
        });
    };
    let shown = rule_json(params.index, rule);
    if let Some(expected) = params.expected {
        if agent.session().id() != expected.session_id || rule != &expected.rule {
            return Err(stale());
        }
        if params.persist {
            if !expected.saved || !agent.revoke_reviewed_permission_rule(params.index)? {
                return Err(stale());
            }
        } else {
            if expected.saved != saved_rules(agent)?.contains(rule) {
                return Err(stale());
            }
            agent.remove_permission_rule(params.index, false)?;
        }
    } else {
        agent.remove_permission_rule(params.index, params.persist)?;
    }
    Ok(json!({
        "removed": shown,
        "persisted": params.persist,
        "count": agent.permission_rules().len(),
    }))
}
