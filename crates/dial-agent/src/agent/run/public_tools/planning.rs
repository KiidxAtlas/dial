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

fn normalize_edit_shape(shape: &mut Value) {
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
    if fields.contains_key("expected_sha256") {
        shape["if"] = json!({"required":["expected_sha256"]});
        shape["then"] =
            json!({"required":["replace_all"],"properties":{"replace_all":{"const":true}}});
    }
}

fn offered_edit_parameters(offered: &Value) -> Value {
    let mut shape = offered.clone();
    normalize_edit_shape(&mut shape);
    shape
}

/// Public `edit.modify` accepts every supported edit grammar at runtime even though the offered
/// schema advertises only the selected edit mode.
pub(super) fn accepted_edit_parameters() -> Value {
    let native = |mode| editing::schema(mode)["function"]["parameters"].clone();
    let mut shapes = [
        native(EditMode::Hashline),
        native(EditMode::Patch),
        native(EditMode::Replace),
    ];
    for shape in &mut shapes {
        normalize_edit_shape(shape);
        shape["properties"]
            .as_object_mut()
            .expect("native edit fields")
            .insert("action".into(), json!({"const":"modify"}));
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
            r#"Plan long work once ({"action":"create","tasks":[{"content":"..."}]}). depends_on: 1-based prerequisites within tasks; [] independent, omit for sequential. Keeps completed and linked steps. Empty resets only if requested."#,
        ),
        ("plan", "todo", "view") => Some("Inspect the current plan. Do not pass op."),
        ("plan", "todo", "update") => Some(
            "Pass op. done closes active and starts next ready. Append uses global depends_on numbers. Before acting on late dependencies: record_finding with completed index (1-based), finding, evidence, tasks:[{content: next action}]. Pair updates with work. Final replies never close steps. state_* retains deliverables.",
        ),
        ("plan", "context_notes", "notes_read") => Some("Read the persistent context notebook."),
        ("plan", "context_notes", "notes_write") => {
            Some("Replace the persistent context notebook with text.")
        }
        _ => None,
    }
}

pub(super) fn public_parameters(route: &Route, parameters: &mut Value) {
    if (route.public, route.action) == ("edit", "modify") {
        *parameters = offered_edit_parameters(parameters);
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
        "view" | "notes_read" | "goal_get" | "goal_resume" | "goal_complete" | "goal_drop" => {
            parameters["properties"] = json!({});
        }
        "create" => {
            if let Some(props) = parameters["properties"].as_object_mut() {
                props.retain(|key, _| matches!(key.as_str(), "tasks" | "expected_revision" | "op"));
                if let Some(op) = props.get_mut("op") {
                    *op = json!({"type": "string", "enum": ["set"], "description": "Optional redundant op selector (always 'set' for plan.create)."});
                }
            }
            parameters["required"] = json!(["tasks"]);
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
