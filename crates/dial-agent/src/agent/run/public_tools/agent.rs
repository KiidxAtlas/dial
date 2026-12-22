//! Public worker controls. Their existing owners retain execution and authority.
use super::Route;
use serde_json::Value;

const fn route(
    action: &'static str,
    owner: &'static str,
    operation: Option<&'static str>,
) -> Route {
    Route {
        public: "agent",
        action,
        owner,
        owner_action: match operation {
            Some(value) => Some(("action", value)),
            None => None,
        },
    }
}

const fn task(action: &'static str) -> Route {
    route(action, "task", Some(action))
}

pub(super) const START_DESCRIPTION: &str = "Start background work with role, task, scope, deliverable or a tasks[] batch. Use returned IDs to check status or wait.";

pub(super) fn action_description(route: &Route) -> Option<&'static str> {
    match (route.public, route.action) {
        ("agent", "start") => Some(START_DESCRIPTION),
        ("agent", "question") => Some(
            "Ask a model one read-only question about a session snapshot. No tools. For tool work use run or start.",
        ),
        ("agent", "question_status") => Some("Check one side question by id or list all."),
        ("agent", "question_wait") => Some("Wait for a side question by id."),
        ("agent", "question_cancel") => Some("Cancel a side question by id."),
        _ => None,
    }
}
pub(super) const ROUTES: &[Route] = &[
    task("run"),
    task("start"),
    task("resume"),
    task("status"),
    task("wait"),
    task("cancel"),
    task("create"),
    task("push"),
    task("peek"),
    task("close"),
    task("verify"),
    task("question"),
    task("question_status"),
    task("question_wait"),
    task("question_cancel"),
    route("message", "message", None),
    route("peer_list", "peers", Some("list")),
    route("peer_claim", "peers", Some("claim")),
    route("peer_send", "peers", Some("send")),
    route("peer_clear", "peers", Some("clear")),
    route("solve", "solve", None),
    route("consult", "escalate", None),
];

/// The task schema also hosts side questions; admittance remains with its real operation owner.
pub(super) fn controller_route_available(agent: &crate::agent::Agent<'_>, route: &Route) -> bool {
    match route.owner {
        "task" if route.action.starts_with("question") => {
            agent.controller_operation_available("side_request")
        }
        "task" | "peers" | "solve" | "escalate" => {
            agent.controller_operation_available(route.owner)
        }
        // The parent only attaches message's native schema when task survives the offer.
        // A worker is granted `message` on its own, to reach its owner and siblings.
        "message" => {
            (agent.grant.is_some() || agent.controller_operation_available("task"))
                && agent.tool_eligible("message")
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests;

fn rename(fields: &mut Value, from: &str, to: &str) -> bool {
    let Some(fields) = fields.as_object_mut() else {
        return true;
    };
    if fields.contains_key(to) {
        // Do not let a caller bypass the offered spelling or shadow the selected role.
        return false;
    }
    if let Some(value) = fields.remove(from) {
        fields.insert(to.into(), value);
    }
    true
}

pub(super) fn public_parameters(route: &Route, parameters: &mut Value) {
    if route.owner != "task" {
        return;
    }
    let Some(fields) = parameters.get_mut("properties") else {
        return;
    };
    let batch = fields
        .pointer_mut("/tasks/items/properties")
        .and_then(|fields| {
            rename(fields, "agent", "role");
            fields.get_mut("role")
        });
    if let Some(role) = batch {
        role["description"] = serde_json::json!(
            "Built-in agent type or operator-configured preset; selects its configured model policy."
        );
    }
    if rename(fields, "agent", "role")
        && let Some(role) = fields.get_mut("role")
    {
        role["description"] = serde_json::json!(
            "Built-in or configured worker role; optional for run, required for a single start."
        );
    }
    let fields = fields.as_object_mut().expect("task properties");
    match route.action {
        "start" => {
            fields.remove("solution_space");
            fields.remove("question");
            fields.remove("id");
            fields.remove("message");
            fields.remove("timeout");
            fields.remove("concurrency");
            // Refine the shared task properties inside each alternative. Copying the full
            // tasks schema into the start branch would duplicate it on every provider request.
            parameters["oneOf"] = serde_json::json!([
                {"required":["role","task","scope","deliverable"],"properties":{"role":{"pattern":"\\S"},"task":{"pattern":"\\S"},"tasks":false}},
                {"required":["tasks"],"properties":{"tasks":{"minItems":1},"role":false,"task":false,"scope":false,"deliverable":false,"contract":false,"inputs":false}}
            ]);
        }
        "status" | "cancel" | "verify" => {
            fields.retain(|key, _| key == "id");
        }
        "wait" => {
            fields.retain(|key, _| matches!(key.as_str(), "id" | "timeout"));
        }
        "resume" => {
            fields.retain(|key, _| matches!(key.as_str(), "id" | "message"));
            parameters["required"] = serde_json::json!(["id", "message"]);
        }
        "peek" | "close" => {
            fields.retain(|key, _| key == "id");
            parameters["required"] = serde_json::json!(["id"]);
        }
        "question" => {
            fields.retain(|key, _| matches!(key.as_str(), "question" | "model"));
            parameters["required"] = serde_json::json!(["question"]);
        }
        "question_status" => {
            fields.retain(|key, _| key == "id");
        }
        "question_wait" => {
            fields.retain(|key, _| matches!(key.as_str(), "id" | "timeout"));
            parameters["required"] = serde_json::json!(["id"]);
        }
        "question_cancel" => {
            fields.retain(|key, _| key == "id");
            parameters["required"] = serde_json::json!(["id"]);
        }
        _ => {
            fields.remove("scope");
            fields.remove("deliverable");
            fields.remove("question");
        }
    }
}

fn map_roles(owner: &str, arguments: &mut Value, from: &str, to: &str) -> bool {
    if owner != "task" {
        return true;
    }
    rename(arguments, from, to)
        && arguments
            .get_mut("tasks")
            .and_then(Value::as_array_mut)
            .is_none_or(|items| items.iter_mut().all(|item| rename(item, from, to)))
}

pub(super) fn decode_arguments(owner: &str, arguments: &mut Value) -> bool {
    map_roles(owner, arguments, "role", "agent")
}

pub(super) fn encode_arguments(owner: &str, arguments: &mut Value) {
    map_roles(owner, arguments, "agent", "role");
}
