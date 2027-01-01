//! Cache-stable tool offers.
//!
//! Every provider caches the prompt as a prefix that starts with the tool definitions, so editing
//! `tools` between requests (a tool load, a mode toggle, a request-scoped narrowing) re-bills the
//! whole conversation. A caller may instead send one tool surface that stays the same for the
//! session and mark, per tool, whether it is callable on this request ([`Mark::callable`]) and
//! whether its definition stays out of the prompt until a tool result references it
//! ([`Mark::deferred`]). Each wire turns the marks into its own form ([`Exposure`]), or removes
//! them so the request is exactly the callable set, as every route sent before.
//!
//! Marks never grant anything: the harness still admits only the tools it offered, and a call to
//! an uncallable tool is refused before schema validation, approval or execution.
use crate::llm::Chat;
use serde_json::{Value, json};
use std::borrow::Cow;

/// Per-tool mark on an OpenAI-shaped function schema (`{"type":"function","function":{..}}`).
/// Absent means callable and not deferred. Harness bookkeeping: never sent as such.
pub const MARK: &str = "dial_tool_offer";
/// Engine-private grouped action metadata. Never part of the provider or callback contract.
pub const PUBLIC_ROUTES: &str = "dial_public_routes";
pub const PUBLIC_LEGACY: &str = "dial_public_legacy";
/// Complete parameters of a tool whose offered parameters were shortened. Calls are validated
/// against these, so an argument the model was not shown still works.
pub const FULL_PARAMETERS: &str = "dial_full_parameters";

/// Remove tool-offer bookkeeping from a serialized function wrapper.
pub fn strip_bookkeeping(tool: &mut Value) {
    if let Some(tool) = tool.as_object_mut() {
        for key in [MARK, PUBLIC_ROUTES, PUBLIC_LEGACY, FULL_PARAMETERS] {
            tool.remove(key);
        }
    }
}
/// On a tool-result message: the tool names this result makes visible by reference. Only a wire
/// that defers tools ([`Exposure::Deferred`]) reads it; every other wire sends the result text.
pub const REFERENCES: &str = "dial_tool_references";

/// Rewrite one tool's `parameters` into the JSON Schema subset hosted providers accept. Only the
/// request copy changes: dispatch still validates calls against the authored schema.
pub(in crate::llm) fn project_remote_parameters(model: &str, parameters: &mut Value) {
    // Grok can reject a root union even with explicit object branches, and forbids a retry.
    // Use the existing schema fallback up front, including for gateway-qualified model IDs.
    if (parameters["oneOf"].is_array() || parameters["anyOf"].is_array())
        && model
            .rsplit('/')
            .next()
            .is_some_and(|id| id.starts_with("grok-"))
    {
        *parameters = crate::llm::schema_fit::basic(parameters);
        return;
    }
    type_root_branches(parameters);
    drop_forbidden_properties(parameters);
}

/// Remove `"name": false` entries from `properties` at every depth. They forbid a field, but xAI
/// refuses the whole request when a property schema is a boolean. Removal only relaxes the
/// schema that holds the entry, so `not` and `if`, where relaxing would forbid more, are left
/// alone.
fn drop_forbidden_properties(schema: &mut Value) {
    let Some(schema) = schema.as_object_mut() else {
        return;
    };
    for (keyword, value) in schema {
        match (keyword.as_str(), value) {
            ("properties", Value::Object(properties)) => {
                properties.retain(|_, property| *property != Value::Bool(false));
                properties.values_mut().for_each(drop_forbidden_properties);
            }
            ("patternProperties" | "$defs" | "definitions", Value::Object(schemas)) => {
                schemas.values_mut().for_each(drop_forbidden_properties);
            }
            ("anyOf" | "oneOf" | "allOf" | "prefixItems" | "items", Value::Array(schemas)) => {
                schemas.iter_mut().for_each(drop_forbidden_properties);
            }
            ("items" | "additionalProperties" | "then" | "else", schema) => {
                drop_forbidden_properties(schema);
            }
            _ => {}
        }
    }
}

/// State `type: object` on each root union branch of an object schema, including unions nested in
/// those branches. The root already requires it, so the accepted arguments are the same, but xAI
/// refuses the whole request when a branch leaves it out, on its own API and behind gateways.
fn type_root_branches(parameters: &mut Value) {
    if parameters["type"] != "object" {
        return;
    }
    for key in ["anyOf", "oneOf"] {
        let branches = parameters.get_mut(key).and_then(Value::as_array_mut);
        for branch in branches.into_iter().flatten() {
            if let Some(object) = branch.as_object_mut()
                && !object.contains_key("$ref")
            {
                object.entry("type").or_insert_with(|| json!("object"));
                type_root_branches(branch);
            }
        }
    }
}

/// How a route's wire carries a marked tool surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Exposure {
    /// Only callable tools are sent and references are dropped: the request as before marks.
    #[default]
    Plain,
    /// Anthropic Messages on `api.anthropic.com` for Claude 4.5 or later: deferred
    /// tools carry `defer_loading: true`, and a tool result that references them returns
    /// `tool_reference` blocks, which the API expands itself. The request prefix stays the same,
    /// but the provider's cache still misses once per load (see `docs/llm-transport.md`).
    /// Uncallable tools stay in `tools` and the harness refuses their calls.
    Deferred,
    /// OpenAI Responses on `api.openai.com`: every non-deferred tool is sent and
    /// `tool_choice: {"type":"allowed_tools"}` names the callable ones.
    AllowedTools,
}

/// What a request's caller says about one tool of its surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mark {
    /// The harness admits calls to this tool on this request.
    pub callable: bool,
    /// The definition stays out of the prompt until a tool result references it.
    pub deferred: bool,
}

impl Mark {
    /// An ordinary offered tool: what an unmarked schema means.
    pub const CALLABLE: Self = Self {
        callable: true,
        deferred: false,
    };
}

/// Mark one schema. [`Mark::CALLABLE`] removes the mark, so an ordinary tool stays unchanged.
pub fn mark(schema: &mut Value, mark: Mark) {
    let Some(object) = schema.as_object_mut() else {
        return;
    };
    if mark == Mark::CALLABLE {
        object.remove(MARK);
    } else {
        object.insert(
            MARK.into(),
            json!({"callable": mark.callable, "deferred": mark.deferred}),
        );
    }
}

/// The mark of one schema; an unmarked or malformed mark is an ordinary callable tool.
pub fn mark_of(schema: &Value) -> Mark {
    let Some(mark) = schema.get(MARK) else {
        return Mark::CALLABLE;
    };
    Mark {
        callable: mark["callable"].as_bool().unwrap_or(true),
        deferred: mark["deferred"].as_bool().unwrap_or(false),
    }
}

/// The callable tools of a surface, unmarked and in order: exactly what a route without marks
/// would have been sent, and what history contracts are checked against. An unmarked surface is
/// returned borrowed.
pub fn callable(tools: &[Value]) -> Cow<'_, [Value]> {
    if !tools.iter().any(|tool| tool.get(MARK).is_some()) {
        return Cow::Borrowed(tools);
    }
    Cow::Owned(project_tools(tools, Exposure::Plain))
}

fn project_tools(tools: &[Value], exposure: Exposure) -> Vec<Value> {
    tools
        .iter()
        .filter_map(|tool| {
            let offer = mark_of(tool);
            if offer.callable {
                let mut tool = tool.clone();
                mark(&mut tool, Mark::CALLABLE);
                Some(tool)
            } else if exposure == Exposure::AllowedTools && !offer.deferred {
                // Sent for prefix stability, but left out of `allowed_tools`.
                Some(tool.clone())
            } else {
                None
            }
        })
        .collect()
}

/// Names a tool-result message makes visible by reference, in order.
pub fn references(message: &Value) -> Vec<&str> {
    message[REFERENCES]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

/// The callable tool names when the surface holds a sent tool that is not callable, for
/// `allowed_tools`; `None` when every sent tool is callable, so no `tool_choice` is needed.
pub fn allowed_names(tools: &[Value]) -> Option<Vec<&str>> {
    let mut narrowed = false;
    let mut names = Vec::new();
    for tool in tools {
        let Some(name) = tool["function"]["name"].as_str() else {
            continue;
        };
        if mark_of(tool).callable {
            names.push(name);
        } else {
            narrowed = true;
        }
    }
    narrowed.then_some(names)
}

/// The request in the form `exposure` can carry. A request without marks or references is
/// returned borrowed and unchanged.
///
/// - [`Exposure::Plain`]: only callable tools, unmarked; references removed.
/// - [`Exposure::Deferred`]: the whole surface with its marks. A surface whose sent tools would
///   all be deferred is rejected by the API, so it falls back to `Plain`.
/// - [`Exposure::AllowedTools`]: deferred tools that are not callable are dropped and callable
///   ones are sent normally; references are removed. The marks stay for `allowed_tools`.
pub fn normalize(req: &Chat, exposure: Exposure) -> Cow<'_, Chat> {
    if exposure == Exposure::Deferred
        && (req.tools.is_empty() || req.tools.iter().any(|tool| !mark_of(tool).deferred))
    {
        return Cow::Borrowed(req);
    }
    if !req.tools.iter().any(|tool| tool.get(MARK).is_some())
        && !req.messages.iter().any(|msg| msg.get(REFERENCES).is_some())
    {
        return Cow::Borrowed(req);
    }
    let mut sent = Chat {
        tools: project_tools(&req.tools, exposure),
        messages: req.messages.clone(),
        ..*req
    };
    for message in &mut sent.messages {
        if let Some(object) = message.as_object_mut() {
            object.remove(REFERENCES);
        }
    }
    Cow::Owned(sent)
}

/// Combine branch schemas for model-facing offers and providers that strip combinators.
/// The result is a display projection, not a replacement for branch validation.
pub fn widen_combinator_property(candidates: &[&Value]) -> Value {
    let mut out = serde_json::Map::new();
    let first_type = candidates.first().and_then(|c| c.get("type"));
    let same_type = first_type.is_some() && candidates.iter().all(|c| c.get("type") == first_type);
    if same_type && let Some(kind) = first_type {
        if kind == "array" {
            let item_candidates: Vec<&Value> =
                candidates.iter().filter_map(|c| c.get("items")).collect();
            if item_candidates.len() == candidates.len() {
                let widened_items = widen_combinator_property(&item_candidates);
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

#[cfg(test)]
mod tests;
