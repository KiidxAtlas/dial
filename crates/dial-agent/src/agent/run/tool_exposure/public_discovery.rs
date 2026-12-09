//! The model's discovery labels are not backend owner or permission keys. Build them only
//! from the admitted owner schema so optional actions and third-party names follow the offer.
use super::{Agent, parameter_summary};
use crate::agent::run::public_tools;
use serde_json::Value;
use std::collections::BTreeMap;

pub(in crate::agent::run) struct Label<'a> {
    pub name: String,
    pub owner: &'a str,
    pub operation: Option<(&'static str, &'static str)>,
}

impl<'a> Label<'a> {
    pub fn add_operation(&self, entry: &mut Value) {
        if let Some((tool, action)) = self.operation {
            entry["tool"] = tool.into();
            entry["operation"] = serde_json::json!({"action":action});
        }
    }

    pub fn matches(&self, selector: &str) -> bool {
        self.name.eq_ignore_ascii_case(selector)
            || self.owner.eq_ignore_ascii_case(selector)
            || self
                .operation
                .is_some_and(|(tool, _)| tool.eq_ignore_ascii_case(selector))
    }
}

pub(in crate::agent::run) struct Entry {
    pub owner: String,
    pub operation: Option<(&'static str, &'static str)>,
    pub description: String,
    pub indexed: String,
    pub parameters: String,
    required_arguments: Vec<String>,
}

impl Entry {
    pub fn label(&self, name: &str) -> Label<'_> {
        Label {
            name: name.to_owned(),
            owner: &self.owner,
            operation: self.operation,
        }
    }

    /// A compact call shape for an exact public label on the current request's callable offer.
    pub fn call_hint(&self) -> Option<Value> {
        if !public_tools::discovery_call_available(&self.owner, self.operation) {
            return None;
        }
        let (tool, arguments) = self.operation.map_or_else(
            || (self.owner.as_str(), serde_json::json!({})),
            |(tool, action)| (tool, serde_json::json!({"action":action})),
        );
        let call = serde_json::json!({"tool":tool,"arguments":arguments,"required_arguments":self.required_arguments});
        // An extension can declare arbitrary argument names. Omit an oversized hint rather
        // than truncate the required list and suggest that an incomplete call would work.
        (call.to_string().len() <= 1024).then_some(call)
    }

    /// A persisted native pin may represent one public action only when that owner has no
    /// sibling routes, even if today's configuration hides all the siblings. Used for `unload`
    /// so unloading a single dotted operation never silently drops sibling actions.
    pub fn selection_owner(&self, selector: &str) -> Result<String, String> {
        if self.operation.is_some()
            && public_tools::routes()
                .filter(|route| route.owner == self.owner)
                .count()
                > 1
        {
            return Err(format!(
                "Cannot unload {selector} alone: it shares persisted tool owner `{}`. To unload all its operations, use tools action=unload names:[\"{}\"]; no selection changed",
                self.owner, self.owner
            ));
        }
        Ok(self.owner.clone())
    }

    /// True when loading this dotted operation enables sibling operations on the same owner.
    pub fn shares_owner(&self) -> bool {
        self.operation.is_some()
            && public_tools::routes()
                .filter(|route| route.owner == self.owner)
                .count()
                > 1
    }
}

fn required_arguments(schema: &Value, has_action: bool) -> Vec<String> {
    schema["function"]["parameters"]["required"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|key| !has_action || *key != "action")
        .map(str::to_owned)
        .collect()
}

impl Agent<'_> {
    pub(in crate::agent::run) fn public_discovery(
        &self,
        full_help: bool,
    ) -> BTreeMap<String, Entry> {
        let mut entries = BTreeMap::new();
        for (owner, schema, description, indexed) in self.discovery_schemas(full_help) {
            let routes: Vec<_> = public_tools::routes_for(&schema)
                .filter(|route| public_tools::route_eligible(self, route))
                .collect();
            if !public_tools::is_grouped_owner(&owner)
                && !public_tools::is_qualified_selector(&owner)
            {
                entries.insert(
                    owner.clone(),
                    Entry {
                        owner,
                        operation: None,
                        description,
                        indexed,
                        parameters: parameter_summary(&schema),
                        required_arguments: required_arguments(&schema, false),
                    },
                );
                continue;
            }
            for route in routes {
                let name = format!("{}.{}", route.public, route.action);
                let public = public_tools::route_schema(&schema, route, &self.ext);
                // Index existing help alongside the public vocabulary; dispatch still validates
                // the selected operation against its native contract.
                let indexed = format!(
                    "{name} {owner} {}",
                    crate::agent::run::dispatch::search_index::text(&public)
                );
                let description = public["function"]["description"]
                    .as_str()
                    .unwrap_or(&description)
                    .to_owned();
                entries.insert(
                    name,
                    Entry {
                        owner: owner.clone(),
                        operation: Some((route.public, route.action)),
                        description,
                        indexed,
                        parameters: parameter_summary(&public),
                        required_arguments: required_arguments(&public, true),
                    },
                );
            }
        }
        // Match wire projection: a grouped function owns its public name when present.
        let grouped: std::collections::BTreeSet<_> = entries
            .values()
            .filter_map(|entry| entry.operation.map(|(group, _)| group))
            .collect();
        entries.retain(|name, entry| entry.operation.is_some() || !grouped.contains(name.as_str()));
        entries
    }

    /// Resolve load targets: any eligible dotted label or native owner resolves to its owner.
    /// Loading grants no permission; sibling operations on a shared owner are reported in the receipt.
    pub(in crate::agent::run) fn load_owners(
        &self,
        names: &[String],
    ) -> Result<Vec<String>, String> {
        let entries = names
            .iter()
            .any(|name| public_tools::is_qualified_selector(name))
            .then(|| self.public_discovery(false));
        names
            .iter()
            .map(|name| {
                if !public_tools::is_qualified_selector(name) {
                    return Ok(super::controller_name(name).to_owned());
                }
                entries
                    .as_ref()
                    .and_then(|entries| entries.get(&name.to_ascii_lowercase()))
                    .map(|entry| entry.owner.clone())
                    .ok_or_else(|| {
                        format!(
                            "Operation {name} is unavailable under the current mode, registration or tool allowlist; no selection changed"
                        )
                    })
            })
            .collect()
    }

    /// A qualified model selector is translated back to precisely its eligible owner. Native
    /// selections remain valid for older clients and persisted configurations.
    pub(in crate::agent::run) fn selection_owners(
        &self,
        names: &[String],
    ) -> Result<Vec<String>, String> {
        let entries = names
            .iter()
            .any(|name| public_tools::is_qualified_selector(name))
            .then(|| self.public_discovery(false));
        names.iter().map(|name| {
            if !public_tools::is_qualified_selector(name) {
                return Ok(super::controller_name(name).to_owned());
            }
            entries.as_ref().and_then(|entries| entries.get(&name.to_ascii_lowercase()))
                .ok_or_else(|| format!("Operation {name} is unavailable under the current mode, registration or tool allowlist; no selection changed"))?
                .selection_owner(name)
        }).collect()
    }
}
