//! Plan and edit calls keep the existing owners for completion, investigation lifecycle,
//! and edit authorization. Rewinding an investigation does not undo external effects.

use super::Route;
use crate::config::tools::selectors::{PLAN_CREATE, PLAN_VIEW, ScopedAction};
use crate::config::types::EditMode;
use crate::tools::edit::editing;
use serde_json::{Value, json};
use std::sync::LazyLock;

const fn scoped_route(scope: ScopedAction) -> Route {
    Route {
        public: scope.public,
        action: scope.action,
        owner: scope.owner,
        owner_action: scope.argument.tag(),
    }
}

const fn plan(action: &'static str, owner: &'static str, op: Option<&'static str>) -> Route {
    Route {
        public: "plan",
        action,
        owner,
        owner_action: match op {
            Some(op) => Some(("op", op)),
            None => None,
        },
    }
}

pub(super) const ROUTES: &[Route] = &[
    scoped_route(PLAN_CREATE),
    Route {
        public: "plan",
        action: "update",
        owner: "todo",
        owner_action: None,
    },
    scoped_route(PLAN_VIEW),
    Route {
        public: "plan",
        action: "finish",
        owner: "finish",
        owner_action: None,
    },
    Route {
        public: "plan",
        action: "checkpoint",
        owner: "checkpoint",
        owner_action: None,
    },
    plan("notes_read", "context_notes", None),
    plan("notes_write", "context_notes", None),
    plan("new_context", "new_context", None),
    plan("goal_create", "goal", Some("create")),
    plan("goal_get", "goal", Some("get")),
    plan("goal_resume", "goal", Some("resume")),
    plan("goal_complete", "goal", Some("complete")),
    plan("goal_drop", "goal", Some("drop")),
    plan("exit_plan", "exit_plan", None),
    Route {
        public: "edit",
        action: "modify",
        owner: "edit",
        owner_action: None,
    },
    Route {
        public: "edit",
        action: "structural",
        owner: "ast_edit",
        owner_action: None,
    },
    Route {
        public: "edit",
        action: "revert",
        owner: "revert_edit",
        owner_action: None,
    },
    Route {
        public: "edit",
        action: "preview",
        owner: "edit_preview",
        owner_action: None,
    },
];

fn is_plan_update(route: &Route) -> bool {
    route.public == "plan" && route.owner == "todo" && route.action == "update"
}

// Only operations not owned by a fixed route can use the explicit update selector.
static UPDATE_OPS: LazyLock<Vec<Value>> = LazyLock::new(|| {
    let schema = crate::agent::workflow::todo::schema();
    schema["function"]["parameters"]["properties"]["op"]["enum"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|op| {
            !ROUTES.iter().any(|route| {
                route.public == "plan"
                    && route.owner == "todo"
                    && route
                        .owner_action
                        .is_some_and(|(key, fixed)| key == "op" && op.as_str() == Some(fixed))
            })
        })
        .cloned()
        .collect()
});

fn edit_parameters(offered: &Value) -> Value {
    let native = |mode| editing::schema(mode)["function"]["parameters"].clone();
    // The input grammars have the same fields. Keep the configured input guidance if offered;
    // the native owner still decides whether the payload is hashline, apply-patch or sloppy.
    let input = if offered["properties"].get("input").is_some() {
        offered.clone()
    } else {
        native(EditMode::Hashline)
    };
    let mut replace = native(EditMode::Replace);
    replace["if"] = json!({"required":["expected_sha256"]});
    replace["then"] =
        json!({"required":["replace_all"],"properties":{"replace_all":{"const":true}}});
    let mut shapes = [input, native(EditMode::Patch), replace];
    for shape in &mut shapes {
        let fields = shape["properties"]
            .as_object_mut()
            .expect("native edit fields");
        // The field constraints are unchanged; the grouped description carries shared advice.
        fields["verify"]["description"] =
            json!("Checks run after the write in this call: test files or file::test names.");
        fields["acceptance"]["description"] = json!(
            "Shell check run after the write in this call; exits non-zero on failure. Approved like a shell command."
        );
        fields["allow_syntax_errors"]
            .as_object_mut()
            .expect("syntax flag")
            .remove("description");
        fields.insert("action".into(), json!({"const":"modify"}));
    }
    let properties = super::factor_properties(&mut shapes);
    json!({"type":"object", "properties":properties, "additionalProperties":false, "anyOf":shapes})
}

pub(super) fn controller_route_available(agent: &crate::agent::Agent<'_>, route: &Route) -> bool {
    match route.owner {
        "context_notes" => {
            agent.experimental_context_owner()
                && agent.tool_eligible(route.owner)
                && (route.action == "notes_read" || !agent.plan_mode)
        }
        "new_context" => agent.experimental_context_owner() && agent.tool_eligible(route.owner),
        "goal" => agent.modes.goal.tool_offered() && agent.tool_eligible(route.owner),
        "exit_plan" => agent.plan_mode && agent.tool_eligible(route.owner),
        _ => true,
    }
}

/// Native todo accepts shorthands; infer their canonical arguments only when the result does
/// not depend on the plan at execution time. History does not carry that prior plan snapshot.
pub(super) fn legacy_todo_arguments(arguments: &Value) -> Option<(Value, bool)> {
    use crate::agent::workflow::todo::TodoList;
    if arguments["op"].is_string() {
        return None;
    }
    let (empty, _) = TodoList::normalize_arguments(arguments, true).ok()?;
    let (existing, _) = TodoList::normalize_arguments(arguments, false).ok()?;
    let state_dependent = empty["op"] != existing["op"];
    Some((empty, state_dependent))
}

pub(super) fn recorded_match(route: &Route, arguments: &Value) -> bool {
    if route.owner == "context_notes" {
        let read = crate::agent::window::context_notes::readonly(route.owner, arguments);
        (route.action == "notes_read") == read
    } else {
        decode_arguments(route, arguments)
    }
}

pub(super) fn action_description(route: &Route) -> Option<&'static str> {
    match (route.public, route.owner, route.action) {
        ("plan", "todo", "create") => Some(
            r#"Plan long work once ({"action":"create","tasks":[{"content":"..."}]}). Do not pass op."#,
        ),
        ("plan", "todo", "view") => Some("Inspect the current plan. Do not pass op."),
        ("plan", "todo", "update") => Some(
            "Pass op. done closes the active step and starts the next. Use 1-based indices. Pair updates with the next real tool call. Final replies never close steps. state_* retains deliverables across compaction.",
        ),
        ("plan", "context_notes", "notes_read") => Some("Read the persistent context notebook."),
        ("plan", "context_notes", "notes_write") => {
            Some("Replace the persistent context notebook with text.")
        }
        _ => None,
    }
}

pub(super) fn edit_description(source_desc: &str) -> String {
    let trimmed = source_desc.trim();
    let compat = if trimmed.contains("edits") && !trimmed.contains("PUT N.=M:") {
        "Also accepts input (hashline/patch) or path + old_string/new_string."
    } else if trimmed.contains("old_string") && !trimmed.contains("PUT N.=M:") {
        "Also accepts input (hashline/patch) or path + edits."
    } else if trimmed.contains("expected_sha256") {
        "Also accepts path + edits or path + old_string/new_string."
    } else {
        "Also accepts path + edits or path + old_string/new_string (guarded replace_all requires replace_all:true and expected_sha256 from raw read receipt)."
    };
    if trimmed.is_empty() {
        compat.to_owned()
    } else {
        format!("{trimmed}\n{compat}")
    }
}

pub(super) fn public_parameters(route: &Route, parameters: &mut Value) {
    if (route.public, route.action) == ("edit", "modify") {
        *parameters = edit_parameters(parameters);
    } else if is_plan_update(route) {
        if let Some(ops) = parameters["properties"]["op"]["enum"].as_array_mut() {
            ops.retain(|op| UPDATE_OPS.contains(op));
        }
        // A native todo call may infer set from tasks when no list exists. Do not infer a
        // different public action: create has the only route to set.
        if let Some(required) = parameters["required"].as_array_mut() {
            if !required.iter().any(|field| field == "op") {
                required.push(json!("op"));
            }
        } else {
            parameters["required"] = json!(["op"]);
        }
    }
    match route.action {
        "notes_read" | "goal_get" | "goal_resume" | "goal_complete" | "goal_drop" => {
            parameters["properties"] = json!({});
        }
        "notes_write" => parameters["required"] = json!(["text"]),
        "goal_create" => {
            parameters["properties"]["objective"]["minLength"] = json!(1);
            parameters["required"] = json!(["objective"]);
        }
        _ => {}
    }
}

pub(super) fn decode_arguments(route: &Route, arguments: &Value) -> bool {
    !is_plan_update(route)
        || arguments
            .get("op")
            .is_some_and(|op| UPDATE_OPS.contains(op))
}

pub(super) fn encode_arguments(route: &Route, arguments: &mut Value) {
    if route.action == "notes_read"
        && let Some(arguments) = arguments.as_object_mut()
    {
        // Native null means absence. A typed public read accepts no text field.
        arguments.remove("text");
    }
}

#[cfg(test)]
mod tests;
