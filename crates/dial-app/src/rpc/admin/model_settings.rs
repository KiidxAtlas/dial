//! Per-model settings for clients that draw their own editor. The rows, their limits and their
//! validation are the terminal `/model settings` page's; only the presentation differs.
use super::{coded, settings};
use crate::config::{paths::Layout, settings_store, types::Config};
use crate::ui::overlay::model_settings::ModelSettingsOverlay;
use anyhow::Result;
use dial_protocol::ErrorCode;
use serde_json::{Value, json};

struct Page {
    name: String,
    overlay: ModelSettingsOverlay,
}

fn text<'a>(params: &'a Value, key: &str) -> Result<&'a str> {
    params[key]
        .as_str()
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| {
            coded(
                ErrorCode::InvalidParams,
                format!("params.{key} is required"),
            )
        })
}

fn page(config: &Config, params: &Value) -> Result<Page> {
    let provider = text(params, "provider")?;
    let model = text(params, "model_id")?;
    let target = config.with_selection(&crate::llm::model_config::ModelSelection {
        provider: provider.to_owned(),
        model: model.to_owned(),
        ..Default::default()
    });
    let same_model = target
        .model_profiles
        .values()
        .filter(|p| p.provider == provider && p.model == model)
        .count();
    // Without a pin, several profiles for one model leave none in force, so an edit would be inert.
    if same_model > 1 && target.model_profile.is_none() {
        return Err(coded(
            ErrorCode::Conflict,
            "Several profiles exist for this model; choose one with /profile first",
        ));
    }
    let (name, profile) = crate::app::model_settings_profile(&target);
    let overlay = ModelSettingsOverlay::new(name.clone(), profile).with_model_files();
    Ok(Page { name, overlay })
}

pub(in crate::rpc) fn get(config: &Config, params: &Value) -> Result<Value> {
    let page = page(config, params)?;
    let rows: Vec<Value> = page
        .overlay
        .rows()
        .into_iter()
        .map(|row| {
            json!({"path":row.path, "label":row.label, "section":row.section, "help":row.help,
                "kind":row.kind, "options":row.options, "optional":row.optional,
                "range":row.range.map(|r| json!({"min":r.min, "max":r.max, "step":r.step,
                    "integer":r.int})),
                "value":row.value, "unsupported":row.unsupported, "needs":row.needs})
        })
        .collect();
    Ok(json!({"profile":page.name, "settings":rows}))
}

/// Saves one row into the model's profile in `scope`. A null or blank value resets it.
pub(in crate::rpc) fn set(layout: &Layout, overlay: &toml::Table, params: &Value) -> Result<Value> {
    let scope = settings::scope(params)?;
    let path = text(params, "path")?;
    let value = match &params["value"] {
        Value::Null => "",
        Value::String(value) => value,
        _ => {
            return Err(coded(
                ErrorCode::InvalidParams,
                "params.value must be a string or null",
            ));
        }
    };
    let config = settings_store::load_config(layout, overlay)?;
    let page = page(&config, params)?;
    let profile = page
        .overlay
        .edit(path, value)
        .map_err(|error| coded(ErrorCode::InvalidParams, error))?;
    crate::cli::config_models::save_settings(
        layout,
        &toml::Table::new(),
        vec![(
            format!("model_profiles.{}", page.name),
            toml::Value::try_from(&profile)?,
        )],
        scope,
    )?;
    Ok(json!({"saved":true, "scope":settings::scope_name(scope), "restart_required":true}))
}

#[cfg(test)]
mod tests;
