//! Headless settings tree projection shared by TUI, Desktop, and future Mobile frontends.
//!
//! Turns flat `settings_schema` + `get_settings` JSON payloads from the engine into a deterministic,
//! section-grouped tree with modified-state tracking.

use serde_json::{Map, Value};
use std::collections::{BTreeMap, HashMap};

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

/// One saved setting's effective value (`get_settings`).
#[derive(Debug, Clone, PartialEq)]
pub struct SavedSetting {
    pub value: Value,
    /// A credential: `value` is a placeholder, never the secret.
    pub redacted: bool,
    /// The saved layer that sets it (`"project"` or `"global"`); `None` when neither does or
    /// the engine predates the `scope` field.
    pub scope: Option<String>,
}

impl SavedSetting {
    /// Decode effective settings, ignoring unkeyed rows and unknown scope names.
    pub fn from_rows(rows: &[Value]) -> HashMap<String, Self> {
        rows.iter()
            .filter_map(|entry| {
                let key = entry["key"].as_str()?;
                let setting = Self {
                    value: entry["value"].clone(),
                    redacted: entry["redacted"].as_bool().unwrap_or_default(),
                    scope: entry["scope"]
                        .as_str()
                        .filter(|s| matches!(*s, "project" | "global"))
                        .map(str::to_owned),
                };
                Some((key.to_owned(), setting))
            })
            .collect()
    }
}

/// A schema value with saved layer provenance, including nested table overrides.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EffectiveSetting {
    pub value: Value,
    pub redacted: bool,
    pub source: Option<String>,
    pub member_sources: HashMap<String, String>,
    pub leaf_sources: HashMap<String, String>,
    pub modified: bool,
}

impl SettingsTreeBuilder {
    /// Resolve one engine schema row without imposing a frontend's display order.
    pub fn resolve(
        key: &str,
        entry: &Value,
        saved: &HashMap<String, SavedSetting>,
    ) -> EffectiveSetting {
        let mut field = if let Some(whole) = saved.get(key) {
            EffectiveSetting {
                value: whole.value.clone(),
                redacted: whole.redacted,
                source: whole.scope.clone(),
                ..Default::default()
            }
        } else if matches!(setting_kind(entry), "Toml" | "Table") {
            table_value(key, saved)
        } else {
            EffectiveSetting::default()
        };
        let default = &entry["default"];
        if field.value.is_null() {
            field.value = default.clone();
        }
        field.modified = !field.redacted && !same(&field.value, default);
        field
    }
}

/// Normalize typed and legacy engine schema kinds to the legacy base name.
pub fn setting_kind(entry: &Value) -> &str {
    let kind_name = entry["kind_name"].as_str();
    let legacy_kind = entry["kind"].as_str().unwrap_or_default();
    match kind_name {
        Some("bool") => "Bool",
        Some("auto_bool") => "AutoBool",
        Some("enum") => "Enum",
        Some("choice") => "Choice",
        Some("int") => "Int",
        Some("auto_int") => "AutoInt",
        Some("float") => "Float",
        Some("auto_float") => "AutoFloat",
        Some("text") => "Text",
        Some("string_list") => "StringList",
        Some("table") => "Table",
        Some("toml") => "Toml",
        Some("theme") => "Theme",
        _ => legacy_kind
            .split(|ch: char| !ch.is_alphanumeric())
            .next()
            .unwrap_or_default(),
    }
}

/// Fold saved leaves, keeping layer information for the table and each immediate member.
fn table_value(key: &str, saved: &HashMap<String, SavedSetting>) -> EffectiveSetting {
    let prefix = format!("{key}.");
    let mut leaves: Vec<(&String, &SavedSetting)> = saved
        .iter()
        .filter(|(k, _)| k.starts_with(&prefix))
        .collect();
    if leaves.is_empty() {
        return EffectiveSetting::default();
    }
    leaves.sort_by(|a, b| a.0.cmp(b.0));
    let mut table = Map::new();
    let mut redacted = false;
    let mut source: Option<String> = None;
    let mut member_sources = HashMap::new();
    let mut leaf_sources = HashMap::new();
    for (leaf, setting) in leaves {
        redacted |= setting.redacted;
        if let Some(scope @ ("project" | "global")) = setting.scope.as_deref() {
            if scope == "project" || source.is_none() {
                source = Some(scope.into());
            }
            let path = &leaf[prefix.len()..];
            leaf_sources.insert(path.to_owned(), scope.into());
            let member = path.split_once('.').map_or(path, |(member, _)| member);
            let current = member_sources
                .entry(member.to_owned())
                .or_insert_with(|| scope.into());
            if scope == "project" {
                *current = scope.into();
            }
        }
        insert(&mut table, &leaf[prefix.len()..], setting.value.clone());
    }
    EffectiveSetting {
        value: Value::Object(table),
        redacted,
        source,
        member_sources,
        leaf_sources,
        modified: false,
    }
}

/// Put `value` at dotted `path` inside `table`, creating intermediate tables.
fn insert(table: &mut Map<String, Value>, path: &str, value: Value) {
    match path.split_once('.') {
        None => {
            table.insert(path.to_owned(), value);
        }
        Some((head, rest)) => {
            let child = table
                .entry(head.to_owned())
                .or_insert_with(|| Value::Object(Map::new()));
            if !child.is_object() {
                *child = Value::Object(Map::new());
            }
            if let Value::Object(child) = child {
                insert(child, rest, value);
            }
        }
    }
}

/// Equal values, treating `1` and `1.0` alike (TOML keeps integers and floats apart).
fn same(a: &Value, b: &Value) -> bool {
    match (a.as_f64(), b.as_f64()) {
        (Some(x), Some(y)) => x == y,
        _ => a == b,
    }
}
