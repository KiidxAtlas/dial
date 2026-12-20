//! Public execution/lifecycle routes use the existing dispatch owners. In particular, `bg` still
//! owns nested tool-call admission and `git` still owns dispatch to the selected forge.

use super::Route;
use crate::config::tools::selectors::{
    CODE_INTEL_LANGUAGE_SERVER, IMAGE_GENERATE, SHELL_RUN, SPEECH_SPEAK, TOOLS_REPORT_ISSUE,
};
use serde_json::{Value, json};

const fn route(public: &'static str, action: &'static str, owner: &'static str) -> Route {
    Route {
        public,
        action,
        owner,
        owner_action: None,
    }
}

const fn whole_owner(selector: (&'static str, &'static str, &'static str)) -> Route {
    route(selector.0, selector.1, selector.2)
}

const fn fixed(public: &'static str, action: &'static str, owner: &'static str) -> Route {
    Route {
        owner_action: Some(("action", action)),
        ..route(public, action, owner)
    }
}

const fn job(action: &'static str) -> Route {
    fixed("jobs", action, "bg")
}

pub(super) const ROUTES: &[Route] = &[
    whole_owner(SHELL_RUN),
    job("start"),
    job("list"),
    job("output"),
    job("wait"),
    job("input"),
    job("close_stdin"),
    job("resize"),
    job("kill"),
    job("watch"),
    job("watches"),
    job("unwatch"),
    job("saved"),
    job("restore"),
    job("forget"),
    route("tools", "discover", "tool_search"),
    route("tools", "load", "tool_search"),
    route("tools", "unload", "tool_search"),
    whole_owner(TOOLS_REPORT_ISSUE),
    fixed("mcp", "list", "mcp_servers"),
    fixed("mcp", "search", "mcp_servers"),
    fixed("mcp", "install", "mcp_servers"),
    route("git", "native", "git"),
    route("git", "github", "git"),
    route("git", "gitlab", "git"),
    route("git", "gitea", "git"),
    // A forge can be enabled with the local `git` integration disabled. In that case the
    // registry leaves it standalone rather than folding it into the native facade.
    route("git", "github", "github"),
    route("git", "gitlab", "glab_mr"),
    route("git", "gitea", "gitea_pr"),
    Route {
        owner_action: Some(("action", "read")),
        ..route("read", "notebook", "notebook")
    },
    route("edit", "notebook", "notebook"),
    route("read", "database", "db_query"),
    whole_owner(CODE_INTEL_LANGUAGE_SERVER),
    route("code_intel", "scan", "security_scan"),
    route("debugger", "dap", "dap"),
    route("debugger", "ida", "ida"),
    whole_owner(IMAGE_GENERATE),
    whole_owner(SPEECH_SPEAK),
];

pub(super) fn action_description(route: &Route) -> Option<&'static str> {
    match (route.public, route.action) {
        ("jobs", "start") => Some(
            "Start a background job. To survive Dial exit, set a unique name and persist=true without ready or until. Keep persist=true on follow-ups. Test readiness with wait until=<log regex>.",
        ),
        ("tools", "discover") => Some(
            "Find tools by query. * lists tools; select:a,b matches names. load:true activates matches next request.",
        ),
        ("tools", "load") => Some("Activate named tools next request; optionally unload others."),
        ("tools", "unload") => Some("Unpin named tools."),
        _ => None,
    }
}

/// Use the selected member's real schema for public parameters, but keep the facade as the
/// dispatch/offer owner. This prevents exposing fields from a different forge/job operation.
pub(super) fn schema_owner(route: &Route) -> &'static str {
    match (route.public, route.action) {
        ("git", "github") => "github",
        ("git", "gitlab") => "glab_mr",
        ("git", "gitea") => "gitea_pr",
        ("jobs", action) if is_watch(action) => "monitor",
        _ => route.owner,
    }
}

pub(super) fn uses_raw_schema(route: &Route) -> bool {
    matches!(route.public, "git" | "jobs")
}

fn is_watch(action: &str) -> bool {
    matches!(
        action,
        "watch" | "watches" | "unwatch" | "saved" | "restore" | "forget"
    )
}

const NOTEBOOK_MUTATIONS: &[&str] = &["edit", "insert", "delete", "move"];

fn notebook_mutation(value: &Value) -> bool {
    value
        .as_str()
        .is_some_and(|value| NOTEBOOK_MUTATIONS.contains(&value))
}

/// These owners already use `operation`, or translate it to their own `op` selector.
pub(super) fn owns_operation_selector(route: &Route) -> bool {
    route.owner == "security_scan"
        || matches!(
            (route.public, route.action),
            ("git", "github" | "gitlab" | "gitea")
        )
}

pub(super) fn route_available(route: &Route, parameters: &Value) -> bool {
    // The aggregate schema decides which folded members are currently present. Never infer a
    // forge just from the fact that `git` is offered, or watches from the existence of `bg`.
    match (route.public, route.action) {
        ("git", forge) if forge != "native" && route.owner == "git" => {
            has_enum(parameters, "forge", forge)
        }
        ("jobs" | "mcp", action) => has_enum(parameters, "action", action),
        ("read", "notebook") => has_enum(parameters, "action", "read"),
        ("edit", "notebook") => NOTEBOOK_MUTATIONS
            .iter()
            .any(|action| has_enum(parameters, "action", action)),
        _ => true,
    }
}

fn has_enum(parameters: &Value, field: &str, expected: &str) -> bool {
    parameters["properties"][field]["enum"]
        .as_array()
        .is_some_and(|values| values.iter().any(|value| value == expected))
}

pub(super) fn public_parameters(route: &Route, parameters: &mut Value) {
    let Some(properties) = parameters["properties"].as_object_mut() else {
        return;
    };
    match (route.public, route.action) {
        ("read", "notebook") => properties
            .retain(|key, _| matches!(key.as_str(), "path" | "index" | "offset" | "limit")),
        ("edit", "notebook") => {
            properties.remove("offset");
            properties.remove("limit");
            if let Some(operations) = properties
                .get_mut("operation")
                .and_then(|operation| operation["enum"].as_array_mut())
            {
                operations.retain(notebook_mutation);
            }
            parameters["required"] = json!(["operation", "path", "revision", "index"]);
        }
        ("git", forge) if forge != "native" => {
            properties.remove("forge");
            properties.remove("action");
            if let Some(operation) = properties.remove("op") {
                properties.insert("operation".into(), operation);
            }
            parameters["required"] = json!(["operation"]);
        }
        ("git", "native") => properties.retain(|key, _| !matches!(key.as_str(), "forge" | "op")),
        ("jobs", "start") => {
            properties.remove("cursor");
            properties.remove("until_exit");
            // A tool launch only accepts `call` and its optional job name. This advertises the
            // same split enforced by `background::tool_call_request` at controller admission.
            let launch_only = properties
                .keys()
                .filter(|key| !matches!(key.as_str(), "call" | "name"))
                .map(|key| (key.clone(), Value::Bool(false)))
                .collect::<serde_json::Map<_, _>>();
            parameters["oneOf"] = json!([
                {"required": ["command"], "not": {"required": ["call"]}},
                {"required": ["call"], "properties": launch_only},
            ]);
        }
        ("jobs", "unwatch" | "restore" | "forget") => {
            properties.retain(|key, _| key == "name");
            parameters["required"] = json!(["name"]);
        }
        ("jobs", "watches" | "saved") => properties.clear(),
        ("jobs", "list") => {
            properties.retain(|key, _| key == "persist");
        }
        ("jobs", "output") => {
            properties
                .retain(|key, _| matches!(key.as_str(), "name" | "tail" | "cursor" | "persist"));
        }
        ("jobs", "wait") => {
            properties.retain(|key, _| {
                matches!(
                    key.as_str(),
                    "name" | "timeout" | "until" | "until_exit" | "ready" | "persist" | "tail"
                )
            });
        }
        ("jobs", "input") => {
            properties
                .retain(|key, _| matches!(key.as_str(), "name" | "text" | "timeout" | "persist"));
            parameters["required"] = json!(["text"]);
        }
        ("jobs", "close_stdin") => {
            properties.retain(|key, _| matches!(key.as_str(), "name" | "timeout" | "persist"));
        }
        ("jobs", "resize") => {
            properties.retain(|key, _| {
                matches!(
                    key.as_str(),
                    "name" | "rows" | "cols" | "timeout" | "persist"
                )
            });
        }
        ("jobs", "kill") => {
            properties.retain(|key, _| matches!(key.as_str(), "name" | "job" | "all" | "persist"));
        }
        ("jobs", action) if action != "start" => {
            properties.remove("call");
            if action != "output" {
                properties.remove("cursor");
            }
            if action != "wait" {
                properties.remove("until_exit");
            }
        }
        ("tools", "discover") => {
            properties.retain(|key, _| matches!(key.as_str(), "query" | "load"));
            parameters["required"] = json!(["query"]);
        }
        ("tools", "load") => {
            properties.retain(|key, _| matches!(key.as_str(), "names" | "unload"));
            parameters["required"] = json!(["names"]);
        }
        ("tools", "unload") => {
            properties.retain(|key, _| key == "names");
            parameters["required"] = json!(["names"]);
        }
        ("mcp", "list") => properties.retain(|key, _| key == "action"),
        ("mcp", "search") => {
            properties.remove("id");
        }
        ("mcp", "install") => {
            properties.remove("query");
            parameters["required"] = json!(["id"]);
        }
        _ => {}
    }
}

/// Run after public arguments are checked and the generic selector translation has completed.
pub(super) fn decode_arguments(route: &Route, arguments: &mut Value) -> bool {
    let Some(object) = arguments.as_object_mut() else {
        return false;
    };
    match (route.public, route.action) {
        ("git", forge) if forge != "native" => {
            let Some(operation) = object.remove("operation") else {
                return false;
            };
            // Only the selected route supplies `forge`, and it cannot be overridden by the call.
            if object.contains_key("forge")
                || object.contains_key("op")
                || object.contains_key("action")
            {
                return false;
            }
            object.insert("op".into(), operation);
            if route.owner == "git" {
                object.insert("forge".into(), json!(forge));
            }
        }
        ("tools", "discover") => {
            // The native controller historically inferred implicit activation when `load` was
            // absent. Public discovery requires an explicit opt-in, including on lean routes.
            object.entry("load").or_insert(Value::Bool(false));
        }
        ("git", "native") if object.contains_key("forge") || object.contains_key("op") => {
            return false;
        }
        ("tools", "unload") => {
            let Some(names) = object.remove("names") else {
                return false;
            };
            object.insert("unload".into(), names);
        }
        _ => {}
    }
    true
}

/// Distinguish operations sharing one historical owner and match the MCP inventory's list default.
pub(super) fn recorded_match(route: &Route, arguments: &Value) -> bool {
    match (route.public, route.action) {
        ("edit", "notebook") => notebook_mutation(&arguments["action"]),
        ("git", "native") => arguments.get("forge").is_none(),
        ("git", forge) => route.owner != "git" || arguments["forge"] == forge,
        ("tools", "discover") => {
            arguments.get("names").is_none() && arguments.get("unload").is_none()
        }
        ("tools", "load") => arguments.get("names").is_some(),
        ("tools", "unload") => {
            arguments.get("names").is_none() && arguments.get("unload").is_some()
        }
        ("mcp", "list") => arguments.get("action").is_none() || arguments["action"] == "list",
        (_, _) => route
            .owner_action
            .is_none_or(|(key, value)| arguments[key] == value),
    }
}

pub(super) fn encode_arguments(route: &Route, arguments: &mut Value) {
    let Some(object) = arguments.as_object_mut() else {
        return;
    };
    match (route.public, route.action) {
        ("git", forge) if forge != "native" => {
            object.remove("forge");
            if let Some(operation) = object.remove("op") {
                object.insert("operation".into(), operation);
            }
        }
        ("tools", "discover") if object.get("load") == Some(&Value::Bool(false)) => {
            object.remove("load");
        }
        ("tools", "load" | "unload") => {
            // The existing controller ignores these for exact selection.
            object.remove("query");
            object.remove("load");
            if route.action == "unload"
                && let Some(names) = object.remove("unload")
            {
                object.insert("names".into(), names);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests;
