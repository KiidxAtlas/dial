//! Project exact path, text and syntax searches separately from ranked and image retrieval.
use super::Route;
use crate::config::tools::selectors::{SEARCH_IMAGE, SEARCH_PATHS, SEARCH_STRUCTURE, SEARCH_TEXT};
use serde_json::{Value, json};

const fn route(action: &'static str, owner: &'static str) -> Route {
    Route {
        public: "search",
        action,
        owner,
        owner_action: None,
    }
}

pub(super) const ROUTES: &[Route] = &[
    route(SEARCH_PATHS.1, SEARCH_PATHS.2),
    route(SEARCH_TEXT.action, SEARCH_TEXT.owner),
    route(SEARCH_STRUCTURE.action, SEARCH_STRUCTURE.owner),
    route("ranked", "find"),
    route(SEARCH_IMAGE.1, SEARCH_IMAGE.2),
];

pub(super) fn route_available(route: &Route, parameters: &Value) -> bool {
    route.action != "structure" || parameters["properties"]["ast"]["type"] == "boolean"
}

pub(super) fn action_source(route: &Route, source: &Value) -> Option<Value> {
    if route.action == "ranked" {
        let mut schema = source.clone();
        schema["function"]["parameters"]["properties"]["sources"]["description"] = json!(
            "Behavior and code_context search the workspace and separately authorized project memory. Use [\"workspace\"] to exclude memory. Omit for exact or path."
        );
        return Some(schema);
    }
    if route.action != "structure" {
        // Lean and unattended native offers deliberately omit pattern explanations. Do not
        // spend the small budget on repeating the native text/path prose in the group.
        if source["function"]["parameters"]["properties"]["pattern"]
            .get("description")
            .is_none()
        {
            let description = match route.action {
                "paths" => "Find files by glob; the footer gives coverage and next_cursor.",
                "text" => {
                    "Search literal text or Rust regex; the footer gives coverage and next_cursor."
                }
                _ => return None,
            };
            let mut compact = source.clone();
            compact["function"]["description"] = json!(description);
            return Some(compact);
        }
        return None;
    }
    let mut schema = crate::tools::edit::ast::search_schema();
    schema["function"]["description"] = json!(
        "Find code by syntax with ast-grep, when structure matters and a regex would match too much or too little. Use $VAR for one node or $$$ARGS for a sequence. Returns captures and their source."
    );
    let grep_properties = &source["function"]["parameters"]["properties"];
    let properties = &mut schema["function"]["parameters"]["properties"];
    // Structural queries still execute through grep's numeric argument bound before the AST
    // handler applies its own match cap.
    for key in ["minimum", "maximum"] {
        if let Some(bound) = grep_properties["limit"].get(key) {
            properties["limit"][key] = bound.clone();
        }
    }
    if grep_properties["pattern"].get("description").is_none() {
        // Honor the existing compact grep offer. Keep argument constraints but allow common
        // path/pattern/limit definitions to factor across text and structural branches.
        for property in properties
            .as_object_mut()
            .expect("AST search properties")
            .values_mut()
        {
            property
                .as_object_mut()
                .expect("AST search property")
                .remove("description");
        }
    }
    Some(schema)
}

pub(super) fn public_parameters(route: &Route, parameters: &mut Value) {
    if route.action == "text"
        && let Some(properties) = parameters["properties"].as_object_mut()
    {
        properties.remove("ast");
        properties.remove("lang");
    }
}

/// The compat normalizer handles a lone `glob` alias. Resolve duplicate spellings here so
/// validation never silently chooses between two different patterns.
pub(super) fn resolve_pattern_alias(
    route: &Route,
    parameters: &Value,
    arguments: &mut Value,
) -> Result<(), &'static str> {
    if route.action == SEARCH_PATHS.1
        && parameters["properties"].get("pattern").is_some()
        && parameters["properties"].get("glob").is_none()
        && let (Some(pattern), Some(alias)) = (arguments.get("pattern"), arguments.get("glob"))
    {
        if pattern != alias {
            if let (Some(pat_str), Some(glob_str)) = (pattern.as_str(), alias.as_str())
                && glob_str.split(';').all(|part| part.trim().starts_with('!'))
            {
                let merged = format!("{pat_str};{glob_str}");
                let obj = arguments.as_object_mut().expect("arguments object");
                obj.insert("pattern".into(), Value::String(merged));
                obj.remove("glob");
                return Ok(());
            }
            return Err("conflicting `pattern` and `glob`; pass only `pattern`");
        }
        arguments
            .as_object_mut()
            .expect("arguments object")
            .remove("glob");
    }
    Ok(())
}

fn ranked_mode(arguments: &Value) -> bool {
    matches!(arguments.get("mode"), None | Some(Value::Null))
        || matches!(
            arguments["mode"].as_str(),
            Some("behavior" | "code_context")
        )
}

pub(super) fn decode_arguments(route: &Route, arguments: &mut Value) -> bool {
    match route.action {
        "structure" => arguments["ast"] = json!(true),
        "ranked" if arguments.get("sources").is_none() && ranked_mode(arguments) => {
            arguments["sources"] = json!(["workspace", "project_memory"]);
        }
        _ => {}
    }
    true
}

pub(super) fn recorded_match(route: &Route, arguments: &Value) -> bool {
    match route.action {
        "structure" => arguments["ast"] == true,
        "text" => arguments["ast"] != true,
        _ => true,
    }
}

pub(super) fn encode_arguments(route: &Route, arguments: &mut Value) {
    let legacy_ranked = route.action == "ranked" && ranked_mode(arguments);
    let Some(object) = arguments.as_object_mut() else {
        return;
    };
    // Native find omitted sources for workspace-only retrieval. Preserve that meaning when
    // projecting old calls; decoded public calls already record explicit sources.
    if legacy_ranked {
        object
            .entry("sources")
            .or_insert_with(|| json!(["workspace"]));
    }
    if matches!(route.action, "text" | "structure") {
        object.remove("ast");
    }
    if route.action == "text" {
        object.remove("lang");
    }
}

#[cfg(test)]
mod tests;
