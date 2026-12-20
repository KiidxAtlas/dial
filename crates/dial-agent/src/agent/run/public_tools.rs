//! Model-facing action projection. Native owners still admit, authorize, execute, and journal calls.
use crate::llm::{ToolCall, tool_offer};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

mod agent;
mod callback_scope;
pub(in crate::agent) use callback_scope::{
    callback_owner_available, callback_route_available, discovery_call_available,
    with_callback_offer,
};
mod execution;
pub(in crate::agent) mod memory;
mod planning;
mod read;
mod research;
mod search;

/// An offered native owner may contribute one or more actions to a public function.
#[derive(Clone, Copy, Debug)]
pub struct Route {
    pub public: &'static str,
    pub action: &'static str,
    pub owner: &'static str,
    /// A native selector supplied by this route, never by the caller.
    pub owner_action: Option<(&'static str, &'static str)>,
}

/// Project the request after provider hooks, using the original callable native offer as its ceiling.
pub(in crate::agent) fn project_request(
    agent: &crate::agent::Agent<'_>,
    request: &mut crate::llm::Chat,
    offer: &[Value],
) {
    limit_to_offer(&mut request.tools, offer);
    project_with(
        &mut request.tools,
        |route| route_eligible(agent, route),
        Some(&agent.ext),
    );
    retain_references(&mut request.messages, &request.tools);
    project_history(&mut request.messages);
}

pub fn routes() -> impl Iterator<Item = &'static Route> {
    [
        search::ROUTES,
        planning::ROUTES,
        research::ROUTES,
        agent::ROUTES,
        read::ROUTES,
        memory::ROUTES,
        execution::ROUTES,
    ]
    .into_iter()
    .flatten()
}

fn name(schema: &Value) -> Option<&str> {
    schema.pointer("/function/name")?.as_str()
}

pub(in crate::agent) fn is_grouped_owner(name: &str) -> bool {
    routes().any(|route| route.owner == name)
}

/// Resolve only an exact deferred owner or public action. The ordinary wire decoder still
/// validates the action and lowers arguments; this local schema is never offered to callbacks.
pub(in crate::agent) fn resolve_deferred_call(
    agent: &crate::agent::Agent<'_>,
    original: &ToolCall,
    active: &[Value],
    catalog: &[String],
) -> Option<(ToolCall, Value)> {
    let label = super::tool_compat::bare_name_until(&original.name, is_qualified_selector);
    let public_action = label.split_once('.').or_else(|| {
        original
            .arguments
            .get("action")?
            .as_str()
            .map(|action| (label, action))
    });
    let route = public_action.and_then(|(public, action)| {
        routes().find(|route| route.public == public && route.action == action)
    });
    let owner = match route {
        Some(route) => route.owner,
        None if !is_grouped_owner(label) && !routes().any(|route| route.public == label) => label,
        None => return None,
    };
    if active.iter().any(|schema| name(schema) == Some(owner))
        || !catalog.iter().any(|candidate| candidate == owner)
        || !agent.tool_eligible(owner)
        || agent.tool_routing.is_suppressed(owner)
    {
        return None;
    }
    let owner = owner.to_owned();
    let mut schemas = agent.schemas(std::slice::from_ref(&owner)).ok()?;
    let schema = schemas.pop()?;
    let mut call = original.clone();
    if let Some(route) = route {
        schemas.push(schema.clone());
        project_with(
            &mut schemas,
            |candidate| {
                (candidate.public, candidate.action) == (route.public, route.action)
                    && route_eligible(agent, candidate)
            },
            Some(&agent.ext),
        );
        decode_routed(&mut call, &schemas).ok()?;
        verify_native_offer(&call, &schemas).ok()?;
    } else {
        call.name = owner.clone();
    }
    (call.name == owner).then_some((call, schema))
}

/// Snapshot eligible unloaded catalog tools so `streaming_dispatch` can decode and prefetch
/// direct deferred read-only calls instead of sealing the stream on the first unloaded tool.
pub(in crate::agent) fn deferred_read_tools(
    agent: &crate::agent::Agent<'_>,
    active: &[Value],
) -> Option<crate::agent::run::streaming_dispatch::DeferredTools> {
    let active_names: BTreeSet<&str> = active.iter().filter_map(name).collect();
    let names: Vec<String> = agent
        .catalog()
        .into_iter()
        .filter(|owner| {
            !active_names.contains(owner.as_str())
                && agent.tool_eligible(owner)
                && !agent.tool_routing.is_suppressed(owner)
        })
        .collect();
    if names.is_empty() {
        return None;
    }
    let schemas = agent.schemas(&names).ok()?;
    let mut wire_tools = schemas.clone();
    project_with(
        &mut wire_tools,
        |route| route_eligible(agent, route),
        Some(&agent.ext),
    );
    Some(crate::agent::run::streaming_dispatch::DeferredTools {
        wire_tools,
        schemas,
        names,
    })
}

// Private request-local selector subset derived from a provider hook's rewritten native offer.
const SUPPRESSED_ROUTES: &str = "dial_suppressed_public_routes";

/// Hook rewrites may remove tools, but may not add or rewrite a grouped route into a capability.
pub(in crate::agent) fn limit_to_offer(tools: &mut [Value], offer: &[Value]) {
    for schema in tools {
        if let Some(object) = schema.as_object_mut() {
            object.remove(ROUTES);
            object.remove(LEGACY);
            object.remove(SUPPRESSED_ROUTES);
        }
        let Some(owner) = name(schema) else {
            continue;
        };
        let mark = tool_offer::mark_of(schema);
        if let Some(authorized) = offer.iter().find(|authorized| {
            name(authorized) == Some(owner) && tool_offer::mark_of(authorized).callable
        }) {
            if mark.callable && is_grouped_owner(owner) {
                let shown: BTreeSet<_> = routes_for(schema)
                    .filter(|route| unchanged_hook_shape(authorized, schema, Some(route)))
                    .map(|route| (route.public, route.action))
                    .collect();
                let suppressed: Vec<_> = routes_for(authorized)
                    .filter_map(|route| {
                        (!shown.contains(&(route.public, route.action)))
                            .then_some([route.public, route.action])
                    })
                    .collect();
                *schema = authorized.clone();
                tool_offer::mark(schema, mark);
                if !suppressed.is_empty() {
                    schema[SUPPRESSED_ROUTES] = json!(suppressed);
                }
            } else if mark.callable {
                if unchanged_hook_shape(authorized, schema, None) {
                    schema["function"]["parameters"] = parameters(authorized).clone();
                } else {
                    tool_offer::mark(
                        schema,
                        tool_offer::Mark {
                            callable: false,
                            ..mark
                        },
                    );
                }
            }
        } else {
            tool_offer::mark(
                schema,
                tool_offer::Mark {
                    callable: false,
                    deferred: mark.deferred,
                },
            );
        }
    }
}
fn parameters(schema: &Value) -> &Value {
    &schema["function"]["parameters"]
}

/// Keep the trusted shape only if the rewrite did not restrict it for this route. The
/// projection translates some native schemas into a different grammar (and can use a
/// member schema), so copying a hook's schema or just intersecting action names is unsafe.
fn unchanged_hook_shape(authorized: &Value, shown: &Value, route: Option<&Route>) -> bool {
    let original = parameters(authorized);
    let rewritten = parameters(shown);
    if original == rewritten {
        return true;
    }
    let (Some(mut original), Some(mut rewritten)) = (
        original.as_object().cloned(),
        rewritten.as_object().cloned(),
    ) else {
        return false;
    };
    // Removing required fields is a weakening: keep applying the original constraints.
    // A new required field is a restriction and cannot be ignored.
    if let Some(required) = rewritten.remove("required") {
        let Some(required) = required.as_array() else {
            return false;
        };
        if !required.iter().all(|field| {
            original
                .get("required")
                .and_then(Value::as_array)
                .is_some_and(|old| old.contains(field))
        }) {
            return false;
        }
    }
    original.remove("required");
    if let Some(route) = route {
        let (Some(old_properties), Some(new_properties)) = (
            original
                .get_mut("properties")
                .and_then(Value::as_object_mut),
            rewritten
                .get_mut("properties")
                .and_then(Value::as_object_mut),
        ) else {
            return original == rewritten;
        };
        // These routes do not accept or read these native fields. Keep the sibling route
        // that does use them subject to the full shape comparison.
        let unused: &[&str] = match (route.public, route.action) {
            ("plan", "notes_read") => &["text"],
            ("search", "text") => &["ast", "lang"],
            _ => &[],
        };
        for field in unused {
            old_properties.remove(*field);
            new_properties.remove(*field);
        }
        let fixed = route
            .owner_action
            .or_else(|| match (route.public, route.owner) {
                ("git", "git") if route.action != "native" => Some(("forge", route.action)),
                _ => None,
            });
        if let Some((key, value)) = fixed
            && let (Some(old), Some(new)) = (
                old_properties.get_mut(key).and_then(Value::as_object_mut),
                new_properties.get_mut(key).and_then(Value::as_object_mut),
            )
            && new
                .get("enum")
                .and_then(Value::as_array)
                .is_some_and(|options| options.iter().any(|option| option == value))
        {
            old.remove("enum");
            new.remove("enum");
        }
    }
    original == rewritten
}

fn execution_route(route: &Route) -> bool {
    route.owner == "notebook"
        || matches!(
            route.public,
            "shell"
                | "jobs"
                | "tools"
                | "mcp"
                | "git"
                | "code_intel"
                | "debugger"
                | "image_generate"
                | "speech"
        )
}

pub(in crate::agent) fn routes_for(schema: &Value) -> impl Iterator<Item = &'static Route> + '_ {
    routes().filter(move |route| {
        name(schema) == Some(route.owner) && {
            let parameters = parameters(schema);
            if execution_route(route) {
                execution::route_available(route, parameters)
            } else if route.public == "search" {
                search::route_available(route, parameters)
            } else {
                route.owner_action.is_none_or(|(key, fixed)| {
                    let selector = &parameters["properties"][key];
                    let selector = if memory::facts_route(route) && selector["anyOf"].is_array() {
                        // A folded codebase schema puts the controller's selector first.
                        // The codebase member must not grant actions to the facts backend.
                        &selector["anyOf"][0]
                    } else {
                        selector
                    };
                    selector["enum"]
                        .as_array()
                        .is_some_and(|values| values.iter().any(|value| value == fixed))
                })
            }
        }
    })
}

pub(in crate::agent) fn route_eligible(agent: &crate::agent::Agent<'_>, route: &Route) -> bool {
    if (route.public, route.action) == ("memory", "remember") {
        // Companion's alias grants no more authority than the existing save action.
        return agent
            .active_client_context
            .as_ref()
            .is_some_and(|ctx| ctx.collab_mode)
            && !agent.plan_mode
            && agent.approval() != crate::config::types::Approval::Readonly
            && agent.scope_allows_route(&memory::SAVE);
    }
    if !agent.scope_allows_route(route) {
        return false;
    }
    match (route.public, route.action) {
        ("agent", _) => self::agent::controller_route_available(agent, route),
        ("plan", _) => planning::controller_route_available(agent, route),
        ("tools", "discover") => agent.controller_operation_available("tool_search"),
        ("tools", "load" | "unload") => agent.controller_operation_available("tool_load"),
        _ => true,
    }
}

fn action_source(
    route: &Route,
    source: &Value,
    ext: Option<&crate::tools::integrations::ext::Registry>,
) -> Option<Value> {
    if route.public == "search" {
        return search::action_source(route, source);
    }
    let owner = if route.public == "memory" {
        memory::schema_owner(route)
    } else if let Some(owner) = research::schema_owner(route) {
        owner
    } else {
        execution::schema_owner(route)
    };
    // The offered facade determines action availability. Use its raw owner's contract for
    // parameters, rather than letting sibling forge/watch fields widen a selected action.
    let mut schema = (owner != route.owner
        || execution::uses_raw_schema(route)
        || (route.public, route.action) == ("read", "evidence"))
        .then(|| ext?.owner(owner).map(|tool| tool.schema()))
        .flatten()?;
    if owner == "monitor" {
        crate::tools::surface::facade::rename_action_scopes(
            &mut schema,
            &[
                ("start", "watch"),
                ("list", "watches"),
                ("stop", "unwatch"),
                ("saved", "saved"),
                ("restore", "restore"),
                ("forget", "forget"),
            ],
        );
    }
    // Preserve `bare_schemas` policy: when the offered source had descriptions stripped
    // (or shortened), keep the raw member schema aligned instead of silently re-inflating it.
    let source_described = source["function"]["parameters"]["properties"]
        .as_object()
        .is_some_and(|props| {
            props
                .values()
                .any(|prop| prop.get("description").and_then(Value::as_str).is_some())
        });
    if !source_described && let Some(params) = schema.pointer_mut("/function/parameters") {
        crate::runtime::arguments::strip_property_descriptions(params);
    }
    Some(schema)
}

pub(in crate::agent) fn is_qualified_selector(name: &str) -> bool {
    name.split_once('.').is_some_and(|(public, action)| {
        routes().any(|route| {
            route.public.eq_ignore_ascii_case(public) && route.action.eq_ignore_ascii_case(action)
        })
    })
}

fn rewrite_required(parameters: &mut Value, from: &str, to: Option<&str>) {
    if let Some(required) = parameters["required"].as_array_mut() {
        required.retain_mut(|key| {
            if key == from {
                if let Some(to) = to {
                    *key = json!(to);
                    return true;
                }
                false
            } else {
                true
            }
        });
    }
}

fn branch(schema: &Value, route: &Route) -> Value {
    let mut params = parameters(schema).clone();
    if let Some((key, _)) = route.owner_action {
        if let Some(props) = params["properties"].as_object_mut() {
            props.remove(key);
        }
        rewrite_required(&mut params, key, None);
    }
    if !execution::owns_operation_selector(route)
        && let Some(action) = params["properties"]
            .as_object_mut()
            .and_then(|props| props.remove("action"))
    {
        params["properties"]["operation"] = action;
        rewrite_required(&mut params, "action", Some("operation"));
    }
    match route.public {
        _ if execution_route(route) => execution::public_parameters(route, &mut params),
        "agent" => agent::public_parameters(route, &mut params),
        "plan" | "edit" => planning::public_parameters(route, &mut params),
        "memory" => memory::public_parameters(route, &mut params),
        "read" => read::public_parameters(route, &mut params),
        "search" => search::public_parameters(route, &mut params),
        _ => {}
    }

    if params.get("properties").is_none() {
        params["properties"] = json!({});
    }
    params
}

/// The public schema for one action; discovery uses the same shape as provider projection.
pub(in crate::agent) fn route_schema(
    schema: &Value,
    route: &Route,
    ext: &crate::tools::integrations::ext::Registry,
) -> Value {
    let mut schema = action_source(route, schema, Some(ext)).unwrap_or_else(|| schema.clone());
    let mut params = branch(&schema, route);
    install_action(&mut params, &[route.action]);
    schema["function"]["name"] = json!(route.public);
    if let Some(desc) = agent::action_description(route)
        .or_else(|| planning::action_description(route))
        .or_else(|| execution::action_description(route))
    {
        schema["function"]["description"] = json!(desc);
    }
    schema["function"]["parameters"] = params;
    schema
}

fn install_action(params: &mut Value, actions: &[&str]) {
    params["properties"]["action"] = json!({"type":"string","enum":actions});
    if let Some(required) = params["required"].as_array_mut() {
        required.insert(0, json!("action"));
    } else {
        params["required"] = json!(["action"]);
    }
}

// Internal metadata is outside `function` (wire providers only send the function definition).
// It records which native offer produced each public action, not a second source of authority.
use tool_offer::{PUBLIC_LEGACY as LEGACY, PUBLIC_ROUTES as ROUTES};

#[cfg(test)]
pub(in crate::agent) fn project(tools: &mut Vec<Value>) {
    project_with(tools, |_| true, None);
}

pub(in crate::agent) fn project_with(
    tools: &mut Vec<Value>,
    allow: impl Fn(&Route) -> bool,
    ext: Option<&crate::tools::integrations::ext::Registry>,
) {
    let old = std::mem::take(tools);
    let mut groups: BTreeMap<&str, BTreeMap<&str, (&Route, &Value)>> = BTreeMap::new();
    for schema in &old {
        let suppressed = schema[SUPPRESSED_ROUTES].as_array();
        for route in routes_for(schema).filter(|route| {
            allow(route)
                && !suppressed.is_some_and(|keys| {
                    keys.iter()
                        .any(|key| key[0] == route.public && key[1] == route.action)
                })
        }) {
            let selections = groups.entry(route.public).or_default();
            match selections.entry(route.action) {
                std::collections::btree_map::Entry::Vacant(entry) => {
                    entry.insert((route, schema));
                }
                std::collections::btree_map::Entry::Occupied(mut entry) => {
                    if !tool_offer::mark_of(entry.get().1).callable
                        && tool_offer::mark_of(schema).callable
                    {
                        entry.insert((route, schema));
                    }
                }
            }
        }
    }
    // Emit callable grouped actions, and preserve all-deferred specialist families (marked
    // `deferred: true`) so Anthropic `defer_loading` keeps `tools` byte-stable across loads.
    // Groups that mix core callable actions with deferred siblings keep only their callable
    // actions so deferred schemas never widen a core group's offered actions.
    let mut emitted = BTreeSet::new();
    let sources = old.iter().flat_map(|schema| {
        let owner = name(schema);
        let mut families = routes()
            .filter(move |route| Some(route.owner) == owner)
            .map(|route| Some(route.public))
            .peekable();
        let ungrouped = families.peek().is_none();
        std::iter::once(None)
            .filter(move |_| ungrouped)
            .chain(families)
            .map(move |public| (public, schema))
    });
    for (public, schema) in sources {
        let Some(public) = public else {
            if name(schema).is_none_or(|owner| !groups.contains_key(owner)) {
                let mut projected = schema.clone();
                // Advertise the existing runtime condition only on the wire. The durable
                // native schema and the controller's language-specific refusal stay intact.
                if name(schema) == Some("eval") && parameters(schema)["anyOf"].is_null() {
                    projected["function"]["parameters"]["anyOf"] = json!([
                        {"required":["language","code"]},
                        {"required":["action"],"properties":{"action":{"enum":["status","reset","cancel"]}}}
                    ]);
                }
                tools.push(projected);
            }
            continue;
        };
        if !emitted.insert(public) {
            continue;
        }
        let Some(actions) = groups.get(public) else {
            continue;
        };
        let all_deferred = !actions.is_empty()
            && actions
                .values()
                .all(|(_, schema)| tool_offer::mark_of(schema).deferred);
        let callable: Vec<_> = actions
            .values()
            .filter(|(_, schema)| tool_offer::mark_of(schema).callable)
            .copied()
            .collect();
        let (selected_routes, group_mark) = if all_deferred {
            let all_routes: Vec<_> = actions.values().copied().collect();
            (
                all_routes,
                Some(tool_offer::Mark {
                    callable: !callable.is_empty(),
                    deferred: true,
                }),
            )
        } else if !callable.is_empty() {
            (callable, None)
        } else {
            continue;
        };
        let mut branches: Vec<(Value, Vec<&str>)> = Vec::new();
        let mut describe = Vec::new();
        let mut seen_owners = BTreeSet::new();
        let mut allowed = Map::new();
        let mut compatible = BTreeSet::new();
        let desc_owner = |route: &Route| -> &'static str {
            research::schema_owner(route).unwrap_or_else(|| {
                if execution_route(route) {
                    execution::schema_owner(route)
                } else if route.public == "memory" {
                    memory::schema_owner(route)
                } else if route.public == "agent" && route.action.starts_with("question") {
                    "side_request"
                } else {
                    route.owner
                }
            })
        };
        let custom_desc = |route: &Route| -> Option<&'static str> {
            agent::action_description(route)
                .or_else(|| planning::action_description(route))
                .or_else(|| execution::action_description(route))
        };
        let mut owner_actions: std::collections::HashMap<&'static str, Vec<&'static str>> =
            std::collections::HashMap::new();
        for (route, _) in &selected_routes {
            if custom_desc(route).is_none() && route.public != "search" {
                owner_actions
                    .entry(desc_owner(route))
                    .or_default()
                    .push(route.action);
            }
        }
        for (route, source) in selected_routes {
            let narrow = action_source(route, source, ext);
            let params = branch(narrow.as_ref().unwrap_or(source), route);
            if let Some((_, actions)) = branches.iter_mut().find(|(p, _)| *p == params) {
                actions.push(route.action);
            } else {
                branches.push((params, vec![route.action]));
            }
            let description_owner = desc_owner(route);
            if let Some(desc) = custom_desc(route) {
                describe.push(format!("{}: {desc}", route.action));
            } else if route.public == "search" || seen_owners.insert(description_owner) {
                let raw_desc = narrow.as_ref().unwrap_or(source)["function"]["description"]
                    .as_str()
                    .unwrap_or_default();
                let label = if route.public == "search" {
                    route.action.to_owned()
                } else {
                    owner_actions
                        .get(description_owner)
                        .map(|actions| actions.join("/"))
                        .unwrap_or_else(|| route.action.to_owned())
                };
                describe.push(format!("{label}: {raw_desc}"));
            }
            if route.owner == public {
                compatible.insert(route.owner);
            }
            if !all_deferred || tool_offer::mark_of(source).callable {
                allowed.insert(route.action.to_owned(), json!(route.owner));
            }
        }
        let selected: Vec<_> = actions
            .keys()
            .filter(|k| all_deferred || allowed.contains_key(**k))
            .collect();
        let mut params = if branches.len() == 1 {
            let (mut params, actions) = branches.pop().expect("callable branch");
            install_action(&mut params, &actions);
            params
        } else {
            let mut shapes: Vec<_> = branches
                .into_iter()
                .map(|(mut params, actions)| {
                    install_action(&mut params, &actions);
                    params
                })
                .collect();
            let properties = factor_properties(&mut shapes);
            json!({"type":"object","properties":properties,"required":["action"],"oneOf":shapes})
        };
        params["properties"]["action"] = json!({"type":"string", "enum":selected});
        let mut tool = json!({"type":"function","function":{"name":public,"description":describe.join("\n"),"parameters":params}, ROUTES: allowed, LEGACY: compatible});
        if let Some(mark) = group_mark {
            tool_offer::mark(&mut tool, mark);
        }
        tools.push(tool);
    }
}

fn widen_branch_property(key: &str, shapes: &[Value]) -> Value {
    let candidates: Vec<&Value> = shapes
        .iter()
        .filter_map(|shape| shape["properties"].get(key))
        .filter(|prop| prop.as_object().is_some_and(|obj| !obj.is_empty()))
        .collect();
    if candidates.is_empty() {
        return json!({});
    }
    widen_values(&candidates)
}

fn widen_values(candidates: &[&Value]) -> Value {
    let mut out = Map::new();
    let first_type = candidates.first().and_then(|c| c.get("type"));
    let same_type = first_type.is_some() && candidates.iter().all(|c| c.get("type") == first_type);
    if same_type && let Some(kind) = first_type {
        if kind == "array" {
            let item_candidates: Vec<&Value> =
                candidates.iter().filter_map(|c| c.get("items")).collect();
            if item_candidates.len() == candidates.len() {
                let widened_items = widen_values(&item_candidates);
                if widened_items
                    .as_object()
                    .is_some_and(|obj| obj.contains_key("type") || obj.contains_key("enum"))
                {
                    out.insert("type".into(), kind.clone());
                    out.insert("items".into(), widened_items);
                }
            }
        } else {
            out.insert("type".into(), kind.clone());
        }
    }
    if candidates
        .iter()
        .all(|c| c.get("enum").and_then(Value::as_array).is_some())
    {
        let mut united = Vec::new();
        for c in candidates {
            if let Some(items) = c.get("enum").and_then(Value::as_array) {
                for item in items {
                    if !united.contains(item) {
                        united.push(item.clone());
                    }
                }
            }
        }
        if !united.is_empty() {
            out.insert("enum".into(), Value::Array(united));
        }
    }
    let mut descs: Vec<&str> = Vec::new();
    for c in candidates {
        if let Some(desc) = c
            .get("description")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            && !descs
                .iter()
                .any(|existing| *existing == desc || existing.contains(desc))
        {
            descs.push(desc);
        }
    }
    if !descs.is_empty() {
        let mut combined = String::new();
        for desc in descs {
            if combined.is_empty() {
                combined.push_str(desc);
            } else if combined.len() + 3 + desc.len() <= 220 {
                combined.push_str(" | ");
                combined.push_str(desc);
            }
        }
        out.insert("description".into(), Value::String(combined));
    }
    Value::Object(out)
}

fn factor_properties(shapes: &mut [Value]) -> Map<String, Value> {
    let mut properties = Map::new();
    for shape in shapes.iter() {
        for (key, value) in shape["properties"].as_object().expect("route properties") {
            properties
                .entry(key.clone())
                .or_insert_with(|| value.clone());
        }
    }
    // Hoist identical definitions when every branch either declares them or forbids extra keys.
    // For differing definitions (or open siblings), emit a strictly valid widened supertype at
    // top level so providers that strip root `oneOf` (e.g. Anthropic Messages) keep types, enums,
    // and descriptions instead of empty `{}` stubs, while each branch keeps its exact constraints.
    for (key, common) in &mut properties {
        if key == "action" {
            *common = json!({});
        } else if shapes.iter().all(|shape| {
            shape["properties"].get(key).map_or_else(
                || {
                    shape["additionalProperties"] == false
                        && shape.get("patternProperties").is_none()
                },
                |value| value == common,
            )
        }) {
            for shape in shapes.iter_mut() {
                if let Some(property) = shape["properties"].get_mut(key) {
                    *property = json!({});
                }
            }
        } else {
            *common = widen_branch_property(key, shapes);
        }
    }
    properties
}

/// Remap native deferred references to their projected deferred public names when an action
/// group replaced them, or drop references whose target is not sent deferred on the wire.
/// The original text of the tool result is preserved.
pub(in crate::agent) fn retain_references(messages: &mut [Value], tools: &[Value]) {
    let is_deferred = |target: &str| {
        tools
            .iter()
            .any(|schema| name(schema) == Some(target) && tool_offer::mark_of(schema).deferred)
    };
    for message in messages {
        let refs = tool_offer::references(message);
        if refs.is_empty() {
            continue;
        }
        let mut mapped: Vec<String> = Vec::new();
        let mut all_valid = true;
        for reference in refs {
            if is_deferred(reference) {
                if !mapped.iter().any(|item| item == reference) {
                    mapped.push(reference.to_owned());
                }
                continue;
            }
            let public_targets: Vec<&str> = routes()
                .filter(|route| route.owner == reference)
                .map(|route| route.public)
                .collect();
            let mut deferred_targets: Vec<&str> = public_targets
                .into_iter()
                .filter(|public| is_deferred(public))
                .collect();
            deferred_targets.sort_unstable();
            deferred_targets.dedup();
            if deferred_targets.is_empty() {
                all_valid = false;
                break;
            }
            for target in deferred_targets {
                if !mapped.iter().any(|item| item == target) {
                    mapped.push(target.to_owned());
                }
            }
        }
        if all_valid && !mapped.is_empty() {
            message[tool_offer::REFERENCES] = json!(mapped);
        } else if let Some(message) = message.as_object_mut() {
            message.remove(tool_offer::REFERENCES);
        }
    }
}
/// A refused call may still have selected a specific offered owner. This is evidence for
/// diagnostics only; the raw call remains unchanged and must not be dispatched.
pub(in crate::agent) struct DecodeRefusal {
    pub reason: String,
    pub route: Option<&'static Route>,
    pub problem: Option<Value>,
}

impl From<String> for DecodeRefusal {
    fn from(reason: String) -> Self {
        Self {
            reason,
            route: None,
            problem: None,
        }
    }
}

pub(in crate::agent) fn offers_action(
    sent: &[Value],
    public: &str,
    action: &str,
    owner: &str,
) -> bool {
    sent.iter().any(|schema| {
        name(schema) == Some(public)
            && tool_offer::mark_of(schema).callable
            && schema[ROUTES][action] == owner
    })
}

/// Validate the executable owner/action *after* name and argument compatibility. Looking at the
/// pre-hook owner catalog, or checking the raw spelling alone, does not prove it was callable.
pub(in crate::agent) fn verify_native_offer(call: &ToolCall, sent: &[Value]) -> Result<(), String> {
    if sent.iter().any(|schema| {
        name(schema) == Some(call.name.as_str())
            && schema.get(ROUTES).is_none()
            && tool_offer::mark_of(schema).callable
    }) {
        return Ok(());
    }
    if call.name == "todo"
        && planning::legacy_todo_arguments(&call.arguments).is_some_and(|(_, ambiguous)| ambiguous)
    {
        // A preceding call in this batch can change whether todo infers set or append.
        // Keep the original args, but never infer a route withheld by the request.
        return (offers_action(sent, "plan", "create", "todo")
            && offers_action(sent, "plan", "update", "todo"))
        .then_some(())
        .ok_or_else(|| "todo without op requires both `plan` action=create and `plan` action=update in this request; specify the offered action explicitly".into());
    }
    if let Some(route) = recorded_route(&call.name, &call.arguments) {
        return offers_action(sent, route.public, route.action, route.owner)
            .then_some(())
            .ok_or_else(|| {
                format!(
                    "{}.{} is not offered in this request",
                    route.public, route.action
                )
            });
    }
    Err(format!("{} is not offered in this request", call.name))
}

/// Pre-execution hooks can update arguments under the same action, not substitute a different
/// grouped action after admission and grant it the original request's authority.
pub(in crate::agent) fn same_grouped_action(original: &ToolCall, rewritten: &ToolCall) -> bool {
    let action = public_action(&original.name, &original.arguments);
    action == public_action(&rewritten.name, &rewritten.arguments)
        && (action != Some(("tools", "discover"))
            || (original.arguments.get("load") == rewritten.arguments.get("load")
                && (original.arguments["load"] == false
                    || original.arguments["query"] == rewritten.arguments["query"])))
}

/// Lower a grouped call using the immutable request surface. On refusal, the original call is
/// unchanged and the caller must not submit it to the owner (including ordinary compat loading).
pub(in crate::agent) fn decode(call: &mut ToolCall, sent: &[Value]) -> Result<(), String> {
    decode_routed(call, sent)
        .map(|_| ())
        .map_err(|refusal| refusal.reason)
}

pub(in crate::agent) fn decode_routed(
    call: &mut ToolCall,
    sent: &[Value],
) -> Result<bool, DecodeRefusal> {
    let mut selected = None;
    let mut problem = None;
    decode_inner(call, sent, &mut selected, &mut problem).map_err(|reason| DecodeRefusal {
        problem,
        reason,
        route: selected,
    })
}

fn decode_inner(
    call: &mut ToolCall,
    sent: &[Value],
    selected: &mut Option<&'static Route>,
    problem: &mut Option<Value>,
) -> Result<bool, String> {
    let normalized = super::tool_compat::bare_name_until(&call.name, is_qualified_selector);
    let (public, qualified) = normalized
        .split_once('.')
        .map_or((normalized, None), |(p, a)| (p, Some(a)));
    if !routes().any(|route| route.public == public) {
        // Legacy native spellings still resolve for offered operations, but the backend
        // schema may be wider than a projected facade. Do not let raw variants escape it.
        if let Some(route) = recorded_route(normalized, &call.arguments)
            && !sent.iter().any(|schema| {
                name(schema) == Some(normalized)
                    && schema.get(ROUTES).is_none()
                    && tool_offer::mark_of(schema).callable
            })
            && !offers_action(sent, route.public, route.action, route.owner)
        {
            return Err(format!(
                "{}.{} is not offered in this request",
                route.public, route.action
            ));
        }
        return Ok(false);
    }
    // A custom/native tool with the same name may still be sent on a legacy route. Only an exact
    // grouped schema derived by the engine carries route metadata.
    let grouped = sent.iter().find(|schema| {
        name(schema) == Some(public)
            && schema.get(ROUTES).is_some()
            && tool_offer::mark_of(schema).callable
    });
    let Some(grouped) = grouped else {
        if qualified.is_none()
            && sent
                .iter()
                .any(|schema| name(schema) == Some(public) && tool_offer::mark_of(schema).callable)
        {
            return Ok(false);
        }
        return Err(format!("{public} is not offered in this request"));
    };
    if call.malformed_arguments || !call.arguments.is_object() {
        return Err(format!("{public}: expected one complete argument object"));
    }
    let supplied = call.arguments.get("action");
    let selection = match (qualified, supplied) {
        (Some(qualified), Some(value)) if value.as_str() != Some(qualified) => {
            return Err(format!("{public}: conflicting action selectors"));
        }
        (Some(qualified), _) => Some(qualified),
        (None, Some(value)) => value.as_str(),
        (None, None)
            if matches!(public, "read" | "edit")
                && grouped[LEGACY]
                    .as_array()
                    .is_some_and(|names| names.iter().any(|name| name == public)) =>
        {
            return Ok(false);
        }
        (None, None) if public == "shell" && grouped[ROUTES]["run"].as_str() == Some("bash") => {
            Some("run")
        }
        _ => None,
    };
    let selection = selection
        .ok_or_else(|| format!("{public} requires a string action from the offered schema"))?;
    let owner = grouped[ROUTES][selection].as_str().ok_or_else(|| {
        let mut error = format!("{public}.{selection} is not offered in this request");
        if public == "git" && grouped[ROUTES]["native"].as_str() == Some("git") {
            let native_op = parameters(grouped)
                .pointer("/properties/operation/enum")
                .and_then(Value::as_array)
                .is_some_and(|ops| ops.iter().any(|op| op == selection))
                || matches!(
                    selection,
                    "status"
                        | "diff"
                        | "log"
                        | "show"
                        | "blame"
                        | "branch"
                        | "branches"
                        | "add"
                        | "commit"
                        | "push"
                        | "pull"
                        | "checkout"
                        | "stash"
                        | "reflog"
                );
            if native_op {
                error.push_str(&format!(
                    r#"; call git with {{"action":"native","operation":"{selection}"}}"#
                ));
            }
        }
        error
    })?;
    let route = routes()
        .find(|route| (route.public, route.action, route.owner) == (public, selection, owner))
        .expect("engine route");
    *selected = Some(route);
    let params = parameters(grouped);
    let action_params = params
        .get("oneOf")
        .and_then(Value::as_array)
        .and_then(|branches| {
            branches.iter().find(|branch| {
                branch["properties"]["action"]["enum"]
                    .as_array()
                    .is_some_and(|items| items.iter().any(|item| item == selection))
            })
        })
        .map(|branch| {
            // Restore factored definitions for optional-null normalization and owner-specific errors.
            let mut branch = branch.clone();
            for (key, property) in branch["properties"]
                .as_object_mut()
                .expect("route properties")
            {
                if property.as_object().is_some_and(Map::is_empty) {
                    *property = params["properties"][key].clone();
                }
            }
            branch
        });
    let accepted_edit =
        ((public, selection) == ("edit", "modify")).then(planning::accepted_edit_parameters);
    let action_params = accepted_edit
        .as_ref()
        .or(action_params.as_ref())
        .unwrap_or(params);
    let mut arguments = call.arguments.clone();
    arguments["action"] = json!(selection);
    // Public modify has disjoint guarded and legacy grammars. Preserve an explicit null
    // `expected_sha256` so we never silently select the unguarded grammar, while still stripping
    // optional nulls on sibling fields (`verify`, `replace_all`, `acceptance`, etc.) after alias
    // normalization.
    let had_null_sha = (public, selection) == ("edit", "modify")
        && arguments.get("expected_sha256").is_some_and(Value::is_null);
    // Strip optional nulls on canonical fields first so aliases (`file_path`, `end_line`,
    // `patch`, etc.) are not shadowed by explicit nulls, then re-strip after aliasing.
    crate::llm::reliability::omit_optional_nulls(&mut arguments, action_params);
    if public == "search" {
        search::resolve_pattern_alias(route, action_params, &mut arguments)
            .map_err(|error| format!("{public}.{selection}: {error}"))?;
    }
    let repaired = super::tool_compat::normalize_public(route.owner, action_params, &mut arguments);
    crate::llm::reliability::omit_optional_nulls(&mut arguments, action_params);
    if had_null_sha {
        arguments["expected_sha256"] = Value::Null;
    }
    if let Some((key, _)) = route.owner_action
        && let Some(object) = arguments.as_object()
        && ((key != "action" && object.contains_key(key))
            || (key == "action" && object.contains_key("operation")))
    {
        return Err(format!(
            "{public}.{selection}: cannot override the owner's selector"
        ));
    }
    crate::runtime::arguments::validate(action_params, &arguments).map_err(|error| {
        *problem = crate::runtime::arguments::field_problem(action_params, &arguments);
        let mut message = format!("{public}.{selection}: {error}");
        let hint = match (public, selection) {
            ("memory", _) => memory::argument_recovery(route, &arguments, grouped[ROUTES]["history"] == "history"),
            ("agent", "run")
                if arguments.get("scope").is_some() || arguments.get("deliverable").is_some() =>
            {
                message.push_str(". For agent.run, remove `scope` and `deliverable`; put constraints in `solution_space` and expected output in `task` per assignment");
                (grouped[ROUTES]["start"] == "task").then_some(
                    "For a single live worker instead, use agent.start with `role`, `task`, `scope` and `deliverable`.",
                )
            }
            ("plan", "finish") if arguments["summary"].as_str().is_none_or(|s| s.trim().is_empty()) => {
                Some("Retry plan.finish with `outcome` and a nonempty `summary` containing the user-facing reply. For blocked or needs_input, also give the missing prerequisite or question in `reason`.")
            }
            _ => None,
        };
        if let Some(hint) = hint {
            message.push_str(". ");
            message.push_str(hint);
        }
        message
    })?;
    let object = arguments.as_object_mut().expect("arguments object");
    object.remove("action");
    if let Some((key, _)) = route.owner_action
        && (object.contains_key(key) || (key == "action" && object.contains_key("operation")))
    {
        return Err(format!(
            "{public}.{selection}: cannot override the owner's selector"
        ));
    }
    if !execution::owns_operation_selector(route)
        && let Some(operation) = object.remove("operation")
    {
        object.insert("action".into(), operation);
    }
    if let Some((key, value)) = route.owner_action {
        object.insert(key.into(), json!(value));
    }
    let valid = match public {
        _ if execution_route(route) => execution::decode_arguments(route, &mut arguments),
        "agent" => agent::decode_arguments(route.owner, &mut arguments),
        "read" => read::decode_arguments(route, &arguments),
        "plan" | "edit" => planning::decode_arguments(route, &arguments),
        "memory" => memory::decode_arguments(route, &mut arguments),
        "search" => search::decode_arguments(route, &mut arguments),
        _ => true,
    };
    if !valid {
        return Err(format!(
            "{public}.{selection}: invalid or conflicting arguments for the selected action"
        ));
    }
    call.name = owner.to_owned();
    call.arguments = arguments;
    Ok(repaired)
}

fn recorded_route(owner: &str, args: &Value) -> Option<&'static Route> {
    let normalized;
    let args = if owner == "todo" {
        match planning::legacy_todo_arguments(args) {
            Some((_, true)) => return None,
            Some((arguments, false)) => {
                normalized = arguments;
                &normalized
            }
            None => args,
        }
    } else {
        args
    };
    let owner = if owner == "tool_load" {
        "tool_search"
    } else {
        owner
    };
    let matches = |route: &&Route| {
        route.owner == owner
            && if execution_route(route) {
                execution::recorded_match(route, args)
            } else if route.public == "search" {
                search::recorded_match(route, args)
            } else if (route.public, route.owner, route.action) == ("agent", "task", "run")
                && args.get("action").is_none()
            {
                true
            } else {
                route
                    .owner_action
                    .is_none_or(|(key, fixed)| args[key] == fixed)
                    && (route.public != "plan" || planning::recorded_match(route, args))
            }
    };
    routes()
        .filter(matches)
        .find(|route| route.owner_action.is_some())
        .or_else(|| routes().find(matches))
}

pub(in crate::agent) fn public_action(
    owner: &str,
    args: &Value,
) -> Option<(&'static str, &'static str)> {
    let route = recorded_route(owner, args)?;
    Some((route.public, route.action))
}

pub(in crate::agent) fn encode(call: &mut ToolCall) {
    if call.malformed_arguments {
        return;
    }
    let Some(route) = recorded_route(&call.name, &call.arguments) else {
        return;
    };
    encode_with_route(call, route);
}

fn encode_with_route(call: &mut ToolCall, route: &'static Route) -> bool {
    // Old single starts did not record a separate scope and deliverable. Preserve their
    // spelling in settled history instead of inventing an assignment or an invalid public call.
    if (route.public, route.action) == ("agent", "start")
        && call.arguments.get("tasks").is_none()
        && (call.arguments.get("scope").is_none() || call.arguments.get("deliverable").is_none())
    {
        return false;
    }
    if call.name == "todo"
        && let Some((arguments, false)) = planning::legacy_todo_arguments(&call.arguments)
    {
        call.arguments = arguments;
    }
    let Some(object) = call.arguments.as_object_mut() else {
        return false;
    };
    if let Some((key, _)) = route.owner_action {
        object.remove(key);
    }
    if let Some(action) = object.remove("action") {
        object.insert("operation".into(), action);
    }
    match route.public {
        "agent" => agent::encode_arguments(route.owner, &mut call.arguments),
        "plan" => planning::encode_arguments(route, &mut call.arguments),
        "search" => search::encode_arguments(route, &mut call.arguments),
        _ if execution_route(route) => execution::encode_arguments(route, &mut call.arguments),
        _ => {}
    }
    call.arguments["action"] = json!(route.action);
    call.name = route.public.to_owned();
    true
}

pub(in crate::agent) fn project_history(messages: &mut [Value]) {
    for message in messages {
        // Signed/provider-native replay must stay byte-for-byte unchanged.
        if message["role"] != "assistant" || message.get("dial_provider_content").is_some() {
            continue;
        }
        let Some(calls) = message.get_mut("tool_calls").and_then(Value::as_array_mut) else {
            continue;
        };
        for value in calls {
            let function = &mut value["function"];
            let Some(name) = function["name"].as_str() else {
                continue;
            };
            let Some(args) = function["arguments"]
                .as_str()
                .and_then(|value| serde_json::from_str::<Value>(value).ok())
            else {
                continue;
            };
            let Some(route) = recorded_route(name, &args) else {
                continue;
            };
            let original_args = (route.public == name).then(|| args.clone());
            let mut call = ToolCall {
                id: String::new(),
                name: name.to_owned(),
                arguments: args,
                malformed_arguments: false,
            };
            if !encode_with_route(&mut call, route) {
                continue;
            }
            if call.name != name || original_args.as_ref() != Some(&call.arguments) {
                function["name"] = json!(call.name);
                function["arguments"] = json!(call.arguments.to_string());
            }
        }
    }
}

#[cfg(test)]
mod tests;
