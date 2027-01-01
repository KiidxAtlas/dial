//! The settings page: the engine's settings reference (`settings_schema`) joined with the saved
//! values (`get_settings`) into typed controls the UI renders without knowing the schema.
//!
//! The reference declares each setting with a `kind` and JSON-Schema-like `constraints`; values
//! come back as leaf keys (`providers.openai.base_url`). The shared client folds tables and
//! tracks redaction; Desktop chooses controls and display order.

use crate::model::SavedSetting;
use dial_client::state::{SettingsTreeBuilder, settings_tree::setting_kind};
use serde::Serialize;
use serde_json::{Map, Value};
use std::collections::HashMap;

#[cfg(test)]
mod tests;

/// Everything the settings page shows.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsView {
    /// Wire revision of the newest successful saved-value read on this worker.
    pub saved_revision: u64,
    /// Tabs in display order ("Common" first).
    pub tabs: Vec<String>,
    pub settings: Vec<SettingView>,
}

/// One setting row.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingView {
    pub key: String,
    pub label: String,
    pub description: String,
    pub tab: String,
    pub section: String,
    pub control: Control,
    /// The effective value: saved, or the default.
    pub value: Value,
    pub default: Value,
    /// The value differs from the default.
    pub modified: bool,
    /// Holds a credential: shown as hidden and not editable here.
    pub redacted: bool,
    /// Takes effect when the engine restarts rather than on apply.
    pub restart: bool,
    /// The saved layer that sets it (`"project"` or `"global"`); absent when it comes from the
    /// default or the engine does not report layers.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// Effective saved layer of each immediate table member, when available.
    #[serde(skip_serializing_if = "HashMap::is_empty")]
    pub member_sources: HashMap<String, String>,
    /// Effective saved layer of each leaf, relative to the table key.
    #[serde(skip_serializing_if = "HashMap::is_empty")]
    pub leaf_sources: HashMap<String, String>,
}

/// How a setting is edited.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Control {
    Toggle,
    /// One of fixed options.
    Select {
        options: Vec<Choice>,
    },
    /// A number; `auto` adds an "Automatic" choice whose value is the string `auto`.
    Number {
        min: Option<f64>,
        max: Option<f64>,
        step: Option<f64>,
        integer: bool,
        auto: bool,
        /// What the number counts (`s`, `bytes`, `tokens`, `%`…), when known.
        unit: Option<String>,
    },
    /// Free text, optionally with suggestions; `hint` says what the text names, so the page can
    /// offer a picker (a model, a file) instead of a bare text box.
    Text {
        suggestions: Vec<Choice>,
        hint: TextHint,
    },
    /// A list of strings.
    List,
    /// A table edited as JSON.
    Table,
}

/// What a text setting holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum TextHint {
    Plain,
    /// A model id from the engine's model list.
    Model,
    /// A provider name from the engine's model list.
    Provider,
    /// An executable file.
    Program,
    /// Any file.
    File,
    /// A folder.
    Folder,
    /// A web address.
    Url,
    /// The name of an environment variable (never its value).
    EnvVar,
    /// An audio input device by name.
    Microphone,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Choice {
    pub value: String,
    pub label: String,
    /// Picker identity when several providers expose the same saved value.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Other settings saved with this choice: an image model's endpoint and protocol.
    #[serde(skip_serializing_if = "Map::is_empty")]
    pub with: Map<String, Value>,
}

/// The terminal's built-in color themes (`dial-ui` `BUILTINS`); a custom name stays possible.
const TERMINAL_THEMES: &[&str] = &[
    "dial",
    "dial-dark",
    "dark",
    "light",
    "mono",
    "gruvbox",
    "nord",
    "paper",
    "dark-one",
    "light-one",
    "dark-github",
    "dark-nord",
    "dark-ocean",
    "dark-forest",
    "obsidian",
    "graphite",
    "porcelain",
];

/// Image models the engine documents (`dial-llm` catalog `documented_image_generation` and the
/// image config); any other id the endpoint accepts can still be typed.
const IMAGE_MODELS: &[(&str, &str)] = &[
    ("gpt-image-1.5", "GPT Image 1.5 · OpenAI"),
    ("gpt-image-2", "GPT Image 2 · OpenAI"),
    ("gpt-image-1", "GPT Image 1 · OpenAI"),
    ("gpt-image-1-mini", "GPT Image 1 mini · OpenAI"),
    ("dall-e-3", "DALL·E 3 · OpenAI"),
    ("grok-imagine-image-2.0", "Grok Imagine 2.0 · xAI"),
    ("gemini-3-pro-image-preview", "Gemini 3 Pro Image · Google"),
    (
        "gemini-3.1-flash-image-preview",
        "Gemini 3.1 Flash Image · Google",
    ),
    ("gemini-2.5-flash-image", "Gemini 2.5 Flash Image · Google"),
    ("imagen-4.0-generate-001", "Imagen 4 · Google"),
    ("flux-2-pro", "FLUX.2 Pro · Black Forest Labs"),
    ("flux-pro-1.1", "FLUX 1.1 Pro · Black Forest Labs"),
    ("flux-kontext-pro", "FLUX Kontext Pro · Black Forest Labs"),
    ("flux-schnell", "FLUX Schnell"),
];

/// Search providers for engines that do not list their own.
const SEARCH_PROVIDERS: &[(&str, &str)] = &[
    ("auto", "Automatic"),
    ("brave", "Brave"),
    ("tavily", "Tavily"),
    ("exa", "Exa"),
    ("searxng", "SearXNG"),
    ("duckduckgo", "DuckDuckGo"),
];

/// Build the page from the reference and the saved values.
pub fn view(schema: &[Value], saved: &HashMap<String, SavedSetting>) -> SettingsView {
    let mut tabs: Vec<String> = Vec::new();
    let mut settings = Vec::new();
    for entry in schema {
        let Some(key) = entry["path"].as_str().filter(|k| !k.is_empty()) else {
            continue;
        };
        let text = |name: &str| entry[name].as_str().unwrap_or_default().to_owned();
        let tab = Some(text("tab"))
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| "Advanced".to_owned());
        if !tabs.contains(&tab) {
            tabs.push(tab.clone());
        }
        let control = control(entry);
        let default = entry["default"].clone();
        let field = SettingsTreeBuilder::resolve(key, entry, saved);
        // A number's label may name its unit, which the control shows instead.
        let (label, label_unit) = if matches!(control, Control::Number { .. }) {
            split_unit(&text("label"))
        } else {
            (text("label"), None)
        };
        settings.push(SettingView {
            key: key.to_owned(),
            label: Some(label)
                .filter(|l| !l.is_empty())
                .unwrap_or_else(|| key.to_owned()),
            description: text("description"),
            section: text("section"),
            modified: field.modified,
            tab,
            control: with_unit(control, label_unit.or_else(|| key_unit(key))),
            value: field.value,
            default,
            redacted: field.redacted,
            restart: entry["restart"].as_bool().unwrap_or_default(),
            source: field.source,
            member_sources: field.member_sources,
            leaf_sources: field.leaf_sources,
        });
    }
    // "Common" leads; the rest keep the reference's order.
    if let Some(i) = tabs.iter().position(|t| t == "Common") {
        let common = tabs.remove(i);
        tabs.insert(0, common);
    }
    SettingsView {
        saved_revision: 0,
        tabs,
        settings,
    }
}

/// The control for one reference entry, from its typed `kind_name` (falling back to legacy
/// `Debug`-formatted `kind` for older engine binaries) and constraints.
fn control(entry: &Value) -> Control {
    let key = entry["path"].as_str().unwrap_or_default();
    let c = &entry["constraints"];
    let normalized = setting_kind(entry);
    let typed_choices = || -> Option<Vec<Choice>> {
        entry["choices"].as_array().map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let value = item["value"].as_str()?;
                    let label = item["label"].as_str().unwrap_or(value);
                    Some(choice(value, label))
                })
                .collect()
        })
    };
    match normalized {
        "Bool" => Control::Toggle,
        "AutoBool" => Control::Select {
            options: vec![
                choice("auto", "Automatic"),
                choice("on", "On"),
                choice("off", "Off"),
            ],
        },
        "Enum" => Control::Select {
            options: typed_choices().unwrap_or_else(|| choices(&c["labels"], &c["enum"])),
        },
        "Int" | "Float" | "AutoInt" | "AutoFloat" => {
            // `Auto*` kinds wrap the numeric bounds in `anyOf` beside `{const: "auto"}`.
            let bounds = c["anyOf"]
                .as_array()
                .and_then(|any| {
                    any.iter()
                        .find(|b| b.get("minimum").is_some() || b.get("maximum").is_some())
                })
                .unwrap_or(c);
            Control::Number {
                min: bounds["minimum"].as_f64(),
                max: bounds["maximum"].as_f64(),
                step: c["step"].as_f64().or_else(|| bounds["step"].as_f64()),
                integer: normalized.ends_with("Int"),
                auto: normalized.starts_with("Auto"),
                unit: entry["unit"].as_str().map(str::to_owned),
            }
        }
        "StringList" => Control::List,
        "Toml" | "Table" => Control::Table,
        // Fixed lists are dropdowns; a value set elsewhere that is not listed still shows.
        "Theme" => {
            let auto = (key == "ui.theme").then(|| choice("auto", "Match the terminal"));
            Control::Select {
                options: auto
                    .into_iter()
                    .chain(TERMINAL_THEMES.iter().map(|t| choice(t, t)))
                    .collect(),
            }
        }
        _ if key == "web.search_provider" => Control::Select {
            options: typed_choices()
                .or_else(|| {
                    Some(choices(&c["suggestions"], &Value::Null))
                        .filter(|listed| !listed.is_empty())
                })
                .unwrap_or_else(|| SEARCH_PROVIDERS.iter().map(|(v, l)| choice(v, l)).collect()),
        },
        // Image models are not chat models: offer the ones the engine documents, by provider.
        _ if key == "image.model" => Control::Text {
            suggestions: typed_choices()
                .unwrap_or_else(|| IMAGE_MODELS.iter().map(|(v, l)| choice(v, l)).collect()),
            hint: TextHint::Plain,
        },
        _ => Control::Text {
            suggestions: typed_choices()
                .unwrap_or_else(|| choices(&c["suggestions"], &Value::Null)),
            hint: text_hint(key),
        },
    }
}

/// What a free-text setting names, from its key.
fn text_hint(key: &str) -> TextHint {
    let leaf = key.rsplit('.').next().unwrap_or(key);
    match leaf {
        "model" | "draft_model" => TextHint::Model,
        "provider" => TextHint::Provider,
        "python" | "node" | "worker" | "program" => TextHint::Program,
        "idadir" => TextHint::Folder,
        "progress_file" => TextHint::File,
        "input_device" => TextHint::Microphone,
        _ if leaf.ends_with("_env") => TextHint::EnvVar,
        _ if leaf.ends_with("endpoint") || leaf.ends_with("_url") => TextHint::Url,
        _ => TextHint::Plain,
    }
}

/// `("Worker timeout", Some("s"))` from `"Worker timeout (s)"`.
fn split_unit(label: &str) -> (String, Option<String>) {
    if let Some(open) = label.rfind(" (")
        && label.ends_with(')')
    {
        let unit = &label[open + 2..label.len() - 1];
        let unit = match unit {
            "seconds" => "s",
            "minutes" => "min",
            other => other,
        };
        if !unit.is_empty() && unit.len() <= 8 && !unit.contains(' ') {
            return (label[..open].to_owned(), Some(unit.to_owned()));
        }
    }
    (label.to_owned(), None)
}

/// The unit a numeric key's suffix names (`retry_delay_secs` → `s`).
fn key_unit(key: &str) -> Option<String> {
    let suffix = key.rsplit(['.', '_']).next()?;
    let unit = match suffix {
        "secs" | "seconds" => "s",
        "ms" => "ms",
        "minutes" | "mins" => "min",
        "hours" => "hours",
        "days" => "days",
        "bytes" => "bytes",
        "tokens" => "tokens",
        "percent" | "pct" => "%",
        "chars" => "chars",
        "lines" => "lines",
        "turns" => "turns",
        "usd" => "USD",
        _ => return None,
    };
    Some(unit.to_owned())
}

fn with_unit(control: Control, found: Option<String>) -> Control {
    match control {
        Control::Number {
            min,
            max,
            step,
            integer,
            auto,
            ..
        } => Control::Number {
            min,
            max,
            step,
            integer,
            auto,
            unit: found,
        },
        other => other,
    }
}

/// Options from `[[value, label], ...]` pairs, or from plain values.
fn choices(labelled: &Value, plain: &Value) -> Vec<Choice> {
    if let Some(pairs) = labelled.as_array().filter(|p| !p.is_empty()) {
        return pairs
            .iter()
            .filter_map(|pair| {
                let value = pair[0].as_str()?;
                Some(choice(value, pair[1].as_str().unwrap_or(value)))
            })
            .collect();
    }
    plain
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|v| choice(v, v))
        .collect()
}

fn choice(value: &str, label: &str) -> Choice {
    Choice {
        value: value.to_owned(),
        label: label.to_owned(),
        id: None,
        with: Map::new(),
    }
}

/// Offer the engine's image models (`list_models` with `purpose: "image"`) for `image.model`
/// instead of the built-in list. Each choice also saves the endpoint and image protocol the model
/// needs, so picking a Gemini or OpenRouter model does not leave the OpenAI endpoint in place.
/// No rows (an engine without the listing) keeps the built-in list.
pub fn offer_image_models(view: &mut SettingsView, rows: &[Value]) {
    let options: Vec<Choice> = rows
        .iter()
        .filter_map(|row| {
            let model = row["model_id"].as_str().filter(|m| !m.is_empty())?;
            let label = row["label"]
                .as_str()
                .filter(|l| !l.is_empty())
                .unwrap_or(model);
            let provider = row["provider"].as_str().unwrap_or_default();
            let mut with = Map::new();
            if let Some(url) = row["base_url"].as_str().filter(|u| !u.is_empty()) {
                with.insert("image.base_url".into(), Value::from(url));
            }
            if let Some(api) = row["image_api"].as_str().filter(|a| !a.is_empty()) {
                with.insert("image.api".into(), Value::from(api));
            }
            Some(Choice {
                value: model.to_owned(),
                id: Some(format!("\0{}", serde_json::json!([provider, model, &with]))),
                label: format!("{label} · {provider}"),
                with,
            })
        })
        .collect();
    if options.is_empty() {
        return;
    }
    if let Some(setting) = view.settings.iter_mut().find(|s| s.key == "image.model") {
        setting.control = Control::Text {
            suggestions: options,
            hint: TextHint::Plain,
        };
    }
}
