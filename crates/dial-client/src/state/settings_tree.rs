//! Headless settings tree projection shared by TUI, Desktop, and future Mobile frontends.
//!
//! Turns flat `settings_schema` + `get_settings` JSON payloads from the engine into a deterministic,
//! section-grouped tree with modified-state tracking.

use serde_json::Value;
use std::collections::BTreeMap;

#[cfg(test)]
mod tests;

/// One rendered settings field inside a section.
#[derive(Debug, Clone, PartialEq)]
pub struct SettingsField {
    pub key: String,
    pub label: String,
    pub section: String,
    pub kind: String,
    pub description: String,
    pub value: Value,
    pub default_value: Value,
    pub modified: bool,
}

/// One grouped settings section in deterministic display order.
#[derive(Debug, Clone, PartialEq)]
pub struct SettingsSection {
    pub id: String,
    pub title: String,
    pub fields: Vec<SettingsField>,
}

/// Builds a grouped [`SettingsSection`] list from engine `settings_schema` and `get_settings` rows.
pub struct SettingsTreeBuilder;

impl SettingsTreeBuilder {
    pub fn build(
        schema_entries: &[Value],
        current_values: &BTreeMap<String, Value>,
    ) -> Vec<SettingsSection> {
        let mut by_section: BTreeMap<String, Vec<SettingsField>> = BTreeMap::new();
        for entry in schema_entries {
            let Some(key) = entry.get("key").and_then(Value::as_str) else {
                continue;
            };
            let section = entry
                .get("section")
                .and_then(Value::as_str)
                .unwrap_or("general")
                .to_owned();
            let label = entry
                .get("label")
                .and_then(Value::as_str)
                .unwrap_or(key)
                .to_owned();
            let kind = entry
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or("string")
                .to_owned();
            let description = entry
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let default_value = entry.get("default").cloned().unwrap_or(Value::Null);
            let value = current_values
                .get(key)
                .cloned()
                .unwrap_or_else(|| default_value.clone());
            let modified = value != default_value;
            by_section
                .entry(section.clone())
                .or_default()
                .push(SettingsField {
                    key: key.to_owned(),
                    label,
                    section,
                    kind,
                    description,
                    value,
                    default_value,
                    modified,
                });
        }
        by_section
            .into_iter()
            .map(|(id, fields)| SettingsSection {
                title: section_title(&id),
                id,
                fields,
            })
            .collect()
    }
}

fn section_title(id: &str) -> String {
    let mut chars = id.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => "General".to_owned(),
    }
}
