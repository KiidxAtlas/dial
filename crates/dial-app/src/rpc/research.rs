//! Learning inspection and evaluation-gated admission, shared with the CLI owners.
use super::coded;
use crate::agent::Runtime;
use crate::config::types::Config;
use crate::learn::{auto, compute, improve};
use crate::storage::store::Store;
use anyhow::Result;
use dial_protocol::ErrorCode;
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::{Arc, atomic::AtomicBool};

/// Inspect stored admission separately from the live session's actually bound version/vector.
pub(super) fn inspect(agent: &crate::agent::Agent<'_>) -> Result<Value> {
    let mut value = status(agent.effective_config())?;
    value["session_version"] = json!(agent.version());
    value["steering"]["runtime"] = agent.steering_runtime();
    Ok(value)
}

#[derive(Clone, Copy, Debug, Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum LearningView {
    Status,
    Panel,
    Jobs,
    Versions,
    Tasks,
    Steering,
    Laya,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct LearningStatus {
    view: LearningView,
}

fn learning_request(params: &Value) -> Result<LearningStatus> {
    serde_json::from_value(params.clone()).map_err(|error| coded(ErrorCode::InvalidParams, error))
}

pub(super) fn learning_stop(
    layout: &crate::config::paths::Layout,
    params: &Value,
) -> Result<Value> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Request {
        state_id: String,
    }
    let Request { state_id } = serde_json::from_value(params.clone())
        .map_err(|error| coded(ErrorCode::InvalidParams, error))?;
    if state_id.is_empty() || !state_id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(coded(
            ErrorCode::InvalidParams,
            "use a model state ID from /improve jobs",
        ));
    }
    auto::request_stop(layout, &state_id)
}

/// Controller-only inspection of the active project's learning state. No probes, evaluation,
/// scheduler changes, or store initialization are implicit in a status view.
pub(super) fn learning_status(
    layout: &crate::config::paths::Layout,
    agent: &crate::agent::Agent<'_>,
    params: &Value,
) -> Result<Value> {
    let LearningStatus { view } = learning_request(params)?;
    let config = agent.effective_config();
    let text = match view {
        LearningView::Panel => {
            let target = crate::learn::session::target_config(layout, config, &config.selection())?;
            let store = Store::open_project_read_only(layout, &target)?;
            let dashboard = crate::app::improve_view::dashboard(layout, &target, store.as_ref());
            return Ok(json!({
                "view": view,
                "session_id": agent.session().id(),
                "model": config.model,
                "dashboard": dashboard,
            }));
        }
        LearningView::Status => {
            let saved = learning_store_report(config, false)?;
            format!(
                "Model: {} · session version: {}\n{saved}",
                config.model,
                serde_json::to_string(&agent.version())?
            )
        }
        LearningView::Versions => learning_store_report(config, true)?,
        LearningView::Jobs => auto::jobs_summary(layout)?,
        LearningView::Tasks => {
            let tasks = crate::learn::repository::load(config)?;
            if tasks.is_empty() {
                "No repository exercises registered.".into()
            } else {
                tasks
                    .iter()
                    .map(|task| {
                        format!(
                            "{} · {} · {} files · {}",
                            task.spec.id,
                            task.spec.split,
                            task.files.len(),
                            task.digest.chars().take(12).collect::<String>()
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            }
        }
        LearningView::Steering => {
            let mut value = crate::steering::status(config);
            value["runtime"] = agent.steering_runtime();
            crate::steering::render(&value)
        }
        LearningView::Laya => {
            let selected = crate::llm::decision::selected(config);
            format!("Laya is retired. d1-Omni-2B selected: {selected}. Local service not probed.")
        }
    };
    Ok(json!({"view": view, "text": crate::agent::truncate(&text, 30_000)}))
}

fn learning_store_report(config: &Config, versions: bool) -> Result<String> {
    if !config.state_dir.join("state.sqlite3").try_exists()? {
        return Ok("No learning store has been initialized for this model.".into());
    }
    let store = Store::open_read_only(&config.state_dir)?;
    let active = store.active()?.id;
    if versions {
        return Ok(store
            .versions()?
            .iter()
            .map(|row| {
                let marker = if row.id == active { " · live" } else { "" };
                format!("v{} · {}{marker}", row.id, row.status)
            })
            .collect::<Vec<_>>()
            .join("\n"));
    }
    let last = store
        .get_meta("auto_status")?
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok());
    let state = last
        .as_ref()
        .and_then(|value| value["state"].as_str())
        .unwrap_or("idle");
    Ok(format!(
        "Stored live version: v{active} · {state}\nNext cycle: {}",
        auto::readiness(config, &store)?
    ))
}
/// Read stored learning evidence without initializing state, loading a model or running a gate.
pub(super) fn status(config: &Config) -> Result<Value> {
    let learning = if config.state_dir.join("state.sqlite3").try_exists()? {
        let store = Store::open_read_only(&config.state_dir)?;
        json!({
            "initialized": true,
            "active": store.active()?,
            "versions": store.versions()?,
            "metrics": store.metrics()?,
            "lesson_proposals": improve::lesson_proposals(&store)?,
            "latest_lora_admission": store.latest_lora_admission()?,
        })
    } else {
        json!({"initialized": false})
    };
    Ok(
        json!({"model": config.model, "learning": learning, "steering": crate::steering::status(config)}),
    )
}

#[derive(Debug, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Change {
    Evaluate {
        candidate: i64,
        confirm: bool,
    },
    PromoteSteering {
        name: String,
        #[serde(default)]
        replace: bool,
        confirm: bool,
    },
    DismissLesson {
        category: String,
        confirm: bool,
    },
}

fn request(config: &Config, params: &Value) -> Result<Change> {
    let change: Change = serde_json::from_value(params.clone())
        .map_err(|error| coded(ErrorCode::InvalidParams, error))?;
    match &change {
        Change::Evaluate { candidate, confirm } => {
            if *candidate <= 0 || !confirm {
                return Err(coded(
                    ErrorCode::InvalidParams,
                    "evaluate requires a positive candidate id and confirm: true; it runs held-out checks and can activate the candidate",
                ));
            }
        }
        Change::PromoteSteering { name, confirm, .. } => {
            if !confirm {
                return Err(coded(
                    ErrorCode::InvalidParams,
                    "promote_steering requires confirm: true; it replaces the configured active vector only after the owner's admission checks pass",
                ));
            }
            crate::steering::pending_path(config, name)
                .map_err(|error| coded(ErrorCode::InvalidParams, error))?;
        }
        Change::DismissLesson { category, confirm } => {
            if category.trim().is_empty() || !confirm {
                return Err(coded(
                    ErrorCode::InvalidParams,
                    "dismiss_lesson requires a non-empty category and confirm: true",
                ));
            }
        }
    }
    Ok(change)
}

/// Refuse malformed or unconfirmed requests before the actor unloads resident models.
pub(super) fn validate(config: &Config, params: &Value) -> Result<()> {
    request(config, params).map(|_| ())
}

/// Run on the actor with its foreground compute lease released and resident models unloaded.
/// The caller restores that lease afterward, even on failure. `cancel` is the existing transport
/// interrupt flag; cancellation never writes a persistent operator stop or a rejection verdict.
pub(super) fn action(
    config: &Config,
    params: &Value,
    cancel: Arc<AtomicBool>,
    progress: &mut dyn FnMut(&str),
) -> Result<Value> {
    let change = request(config, params)?;
    compute::with_cancellation(cancel.clone(), || match change {
        Change::PromoteSteering { name, replace, .. } => {
            let mut result = crate::steering::promote(config, &name, replace)?;
            result["apply_settings"] = json!(true);
            Ok(result)
        }
        Change::DismissLesson { category, .. } => {
            let store = Store::open(
                &config.state_dir,
                &config.model,
                &config.use_case,
                &config.harness,
            )?;
            let dismissed = improve::dismiss_lesson_proposal(&store, category.trim())
                .map_err(|error| coded(ErrorCode::InvalidParams, error))?;
            if !dismissed {
                return Err(coded(
                    ErrorCode::NotFound,
                    format!(
                        "no lesson proposal found for category `{}`",
                        category.trim()
                    ),
                ));
            }
            Ok(json!({
                "dismissed": true,
                "category": category.trim(),
                "lesson_proposals": improve::lesson_proposals(&store)?,
            }))
        }
        Change::Evaluate { candidate, .. } => {
            let control = auto::lock_file(&config.state_dir.join("control.lock"))?;
            control
                .try_lock()
                .map_err(std::io::Error::from)
                .map_err(|error| {
                    if error.kind() == std::io::ErrorKind::WouldBlock {
                        coded(
                            ErrorCode::Busy,
                            "another improvement operation owns the version store",
                        )
                    } else {
                        error.into()
                    }
                })?;
            let store = Store::open(
                &config.state_dir,
                &config.model,
                &config.use_case,
                &config.harness,
            )?;
            let version = store
                .version(candidate)
                .map_err(|error| coded(ErrorCode::NotFound, error))?;
            if version.status != "candidate" || version.parent != Some(store.active()?.id) {
                return Err(coded(
                    ErrorCode::Conflict,
                    "candidate is not pending against the active version",
                ));
            }
            let _compute = compute::Background::acquire_controlled(config, Some(cancel.as_ref()))?;
            let admission =
                improve::evaluate_queued(&mut Runtime::new(), config, &store, candidate, progress)?;
            Ok(json!({"admission": admission, "active": store.active()?, "apply_settings": true}))
        }
    })
}

#[cfg(test)]
mod tests;
