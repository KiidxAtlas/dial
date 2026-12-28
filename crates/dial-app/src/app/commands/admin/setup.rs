//! `/setup`: list optional capabilities, preview one set-up, and run it. `/doctor`: check that the
//! selected model works.
//!
//! `/setup <id>` shows the exact commands, the install destination and any prerequisites.
//! The interactive picker reviews the same plan and asks for explicit confirmation. Direct
//! `/setup <id> yes` runs a background job; settings are saved only after successful setup.

use super::extensions::spawn_job_streaming;
use crate::agent::Agent;
use crate::app::{App, Shell, Step, Which};
use crate::config::Config;
use crate::config::memory_backend::MemoryBackendId;
use crate::config::settings_store::{Change, Scope};
use crate::setup::deps::{self, Env, plan, recipe, run};
use crate::setup::embeddings;
use crate::setup::memory::{
    BACKENDS, backend_label, backend_missing, parse_backend, selected, status_summary,
};
use crate::setup::vision_models::{self, Kind};
use crate::ui::overlay::palette::{ChoiceItem, ChoiceSpec};
use anyhow::Result;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

mod presets;

const TITLE: &str = "Setup";

const USAGE: &str = "/setup                 guided setup: search, review, then confirm\n/setup presets [local-only|local-assisted|hosted] [project|global]   review and save a model-routing setup\n/setup list            list capabilities and their status as text\n/setup updates         check installed external runtimes/tools for updates (no installs)\n/setup update <id>     review update commands and destination\n/setup update <id> yes explicitly approve and run that update\n/setup <id>            preview what would run and where it installs\n/setup <id> yes        set it up (prerequisites first), then save its settings\n/setup <id> use <path> use a local model server you already have, in every project\n/setup <id> use default   stop using that executable\n/setup providers       connect a model provider\n/setup memory          choose a memory backend: what each needs and whether it is ready\n/setup memory <backend>   switch memory to off, provenance, local, hindsight, sharpshooter or semantic (all projects)\n/setup embeddings      list local embedding models (Ollama)\n/setup embeddings:<model> [yes]   preview, then pull the model and assign it to the embedding role (used by the semantic memory backend)\n/setup grounding [yes] list, or set up the default UI grounding model (computer/browser locate)\n/setup grounding:<repo> [yes]   preview, then download an MLX grounding model and set vision.grounding\n/setup image-embeddings [yes]   list, or set up the default image embedding model (image_search)\n/setup image-embeddings:<repo> [yes]   preview, then download an MLX image embedding model and set vision.image_embedding";

pub(in crate::app::commands) fn run_command(
    shell: &mut Shell,
    app: &App,
    agent: &mut Agent<'_>,
    name: &str,
    args: &str,
) -> Option<Result<Step>> {
    if name == "inbox" {
        return Some(match shell.inbox_command(args) {
            Some(which) => shell.open(app, agent, which),
            None => Ok(Step::Done),
        });
    }
    if name != "setup" && name != "doctor" {
        return None;
    }
    let parts: Vec<&str> = args.split_whitespace().collect();
    if parts.first() == Some(&"presets") {
        return Some(presets::command(shell, app, agent, &parts[1..]));
    }
    if parts.first() == Some(&"choose") {
        return Some(guided_command(shell, app, agent, &parts));
    }
    if parts.first() == Some(&"memory") {
        return Some(memory_command(shell, app, agent, &parts[1..]));
    }
    match parts.as_slice() {
        [] => {
            let choices = if name == "doctor" {
                match readiness(shell, app) {
                    Ok(choices) => choices,
                    Err(error) => return Some(Err(error)),
                }
            } else {
                setup_choices(&Env::for_layout(&app.layout))
            };
            Some(shell.open(app, agent, Which::Choice(Box::new(choices))))
        }
        ["providers"] => Some(shell.open(app, agent, Which::Providers)),
        // Everything else was answered by `run_live`, which `commands::run` tries first.
        _ => None,
    }
}

/// Listings, previews, help and the background set-up jobs. They save settings to disk but never
/// rebuild the agent, so they run at once even during a turn. The picker, `providers`, `choose`
/// and `memory` open overlays or switch the live agent and stay with [`run_command`].
pub(in crate::app::commands) fn run_live(
    shell: &mut Shell,
    app: &App,
    name: &str,
    args: &str,
) -> Option<Result<Step>> {
    if name != "setup" && name != "doctor" {
        return None;
    }
    let parts: Vec<&str> = args.split_whitespace().collect();
    if let Some(action) = update_action(&parts) {
        runtime_update_command(shell, app, action);
        return Some(Ok(Step::Done));
    }
    if parts.first().is_some_and(|id| id.starts_with("embeddings")) {
        embedding_command(shell, app, &parts);
        return Some(Ok(Step::Done));
    }
    if let Some(&id) = parts.first()
        && Kind::ALL
            .iter()
            .any(|kind| id == kind.id() || id.starts_with(&format!("{}:", kind.id())))
    {
        vision_command(shell, app, &parts);
        return Some(Ok(Step::Done));
    }
    let env = Env::for_layout(&app.layout);
    if let Some((id, program)) = executable_choice(args) {
        let id = id.to_owned();
        spawn_job_streaming(shell, "Setup", move |_: Arc<AtomicBool>, _| {
            run::choose_executable(&env, &id, program.as_deref())
        });
        return Some(Ok(Step::Done));
    }
    match parts.as_slice() {
        ["choose", "verify-model"] if shell.status.busy() => {
            return Some(shell.verify_selected_model(app, None).map(|()| Step::Done));
        }
        ["choose", "verify-coding"] if shell.status.busy() => {
            return Some(shell.verify_coding_model(app, None).map(|()| Step::Done));
        }
        [] | ["providers"] | ["choose" | "memory" | "presets", ..] => return None,
        ["list"] => {
            let config = app.reload().unwrap_or_else(|_| app.config.clone());
            shell.note(
                TITLE,
                format!(
                    "{}\n\n{}",
                    run::list_text(&env, "/setup"),
                    crate::setup::memory::doctor_text(&config)
                ),
            )
        }
        ["help"] => shell.note(TITLE, USAGE),
        [id] => shell.note(TITLE, run::preview_text(id, &env)),
        [id, "yes"] => start(shell, app, id),
        _ => shell.note(TITLE, USAGE),
    }
    Some(Ok(Step::Done))
}

/// `<id> use <path>` or `<id> use default` (`None`). The path is the rest of the line, so it may
/// contain spaces; quotes around it are optional.
fn executable_choice(args: &str) -> Option<(&str, Option<std::path::PathBuf>)> {
    let (id, rest) = args.trim().split_once(char::is_whitespace)?;
    let path = rest.trim_start().strip_prefix("use")?;
    if !path.starts_with(char::is_whitespace) {
        return None;
    }
    let path = path.trim();
    let path = ['"', '\'']
        .into_iter()
        .find_map(|quote| path.strip_prefix(quote)?.strip_suffix(quote))
        .unwrap_or(path);
    Some((id, (path != "default").then(|| path.into())))
}

#[derive(Debug, PartialEq, Eq)]
enum UpdateAction<'a> {
    Check,
    Preview(&'a str),
    Apply(&'a str),
}

fn update_action<'a>(parts: &[&'a str]) -> Option<UpdateAction<'a>> {
    match parts {
        ["updates"] => Some(UpdateAction::Check),
        ["update", id] => Some(UpdateAction::Preview(id)),
        ["update", id, "yes"] => Some(UpdateAction::Apply(id)),
        _ => None,
    }
}

fn runtime_update_command(shell: &mut Shell, app: &App, action: UpdateAction<'_>) {
    let env = Env::current(&app.layout.user_dir);
    // Queries as well as installs may use the network. Keep network-off sessions offline.
    if app.config.sandbox.mode == crate::config::types::SandboxMode::Strict
        || !app.config.sandbox.allow_network
    {
        shell.note(
            "Runtime updates",
            "Runtime update checks and installs are disabled while network access is off.",
        );
        return;
    }
    match action {
        UpdateAction::Check => {
            if let Some(report) = shell.take_runtime_update_report() {
                shell.note("Runtime updates", report);
            } else {
                spawn_job_streaming(shell, "Runtime updates", move |cancel, progress| {
                    deps::updates::check_with_progress(&env, &cancel, progress)
                        .map(|report| report.text())
                });
            }
        }
        UpdateAction::Preview(id) => {
            let id = id.to_owned();
            spawn_job_streaming(shell, "Runtime updates", move |_, progress| {
                progress(&format!("Checking available updates for {id}…"));
                deps::updates::preview(&id, &env)
            });
        }
        UpdateAction::Apply(id) => {
            let id = id.to_owned();
            spawn_job_streaming(shell, "Runtime updates", move |cancel, progress| {
                progress(&format!("Rechecking the reviewed update for {id}…"));
                deps::updates::update(&id, &env, &cancel, progress).map_err(|error| {
                    error.context(format!(
                        "Review again with /setup update {id} before retrying"
                    ))
                })
            });
        }
    }
}

/// The picker emits only review/navigation commands, never the explicit `yes` form.
/// Every capability, with those this computer cannot run last.
fn capability_rows(env: &Env) -> Vec<deps::Row> {
    let mut rows = deps::report(env);
    rows.sort_by_key(|row| row.status == deps::Status::Unavailable);
    rows
}

fn setup_choices(env: &Env) -> ChoiceSpec {
    let mut items = vec![
        ChoiceItem {
            value: "doctor".into(),
            label: "Check that everything works".into(),
            detail: "Test the selected model, sign-in and tool use; same as `/doctor`".into(),
            current: false,
        },
        ChoiceItem {
            value: "local-model".into(),
            label: "Use a local model · checklist".into(),
            detail: "Review runtime readiness, choose a model, then explicitly test its provider"
                .into(),
            current: false,
        },
        ChoiceItem {
            value: "presets".into(),
            label: "Choose local or hosted setup".into(),
            detail: "Local only, approved hosted assistance, or hosted; preview before saving"
                .into(),
            current: false,
        },
        ChoiceItem {
            value: "providers".into(),
            label: "Connect a model provider".into(),
            detail: "Sign in or configure an API key or local endpoint; opens Providers".into(),
            current: false,
        },
        ChoiceItem {
            value: "memory".into(),
            label: "Choose a memory backend".into(),
            detail: "See what each backend needs and whether it is ready, then switch".into(),
            current: false,
        },
        ChoiceItem {
            value: "embeddings".into(),
            label: "Set up semantic memory embeddings".into(),
            detail: "Choose a local Ollama model; review download size before confirming".into(),
            current: false,
        },
        ChoiceItem {
            value: Kind::Grounding.id().into(),
            label: "Set up a UI grounding model".into(),
            detail:
                "Local MLX vision model for computer/browser locate; review download size first"
                    .into(),
            current: false,
        },
        ChoiceItem {
            value: Kind::ImageEmbedding.id().into(),
            label: "Set up an image embedding model".into(),
            detail: "Local MLX model for image_search by text, similarity and prompt scoring"
                .into(),
            current: false,
        },
    ];
    items.extend(capability_rows(env).into_iter().map(|row| ChoiceItem {
        value: row.id.to_owned(),
        label: format!("{} ({})", row.title, row.id),
        detail: match plan::status_label(&row, env) {
            label @ "Not set up" => format!("{label} · {} · Review setup plan", row.detail),
            label => format!("{label} · {}", row.detail),
        },
        current: false,
    }));
    let mut spec = choice_spec("Setup · choose what you need", items);
    spec.summary = "Configured ≠ available ≠ text tested ≠ tool-compatible. Saving a route or finding model metadata proves neither inference nor tool support. /doctor shows session-only diagnostic evidence; tests are explicit opt-in actions.".into();
    spec
}

/// `/doctor` with what this session already knows about the selected model and its provider.
fn readiness(shell: &Shell, app: &App) -> Result<ChoiceSpec> {
    let config = app.reload()?;
    let mut choices = doctor_choices(&config);
    choices.items[2].detail = shell.model_response_status(&config).into();
    choices.items[3].detail = shell.model_coding_status(&config).into();
    let selection = config.selection();
    if let Some(provider) = shell.catalog.get().and_then(|found| {
        found.providers.into_iter().find(|provider| {
            provider.id == selection.provider && provider.base_url == selection.base_url
        })
    }) {
        choices.items[1].detail = format!(
            "Cached metadata check: {} · not an inference test. Open Providers to refresh.",
            crate::ui::text::one_line(&provider.state)
        );
    }
    if let Some(url) = selection.base_url.as_ref() {
        let sources = crate::app::notices::credential_sources(&app.layout.user_dir, &config, &[]);
        if let Some(source) = sources.get(url) {
            choices.items[1].detail.push_str(&format!(
                " Saved key: {} · key from the environment: {}.",
                if source.saved { "yes" } else { "no" },
                if source.env.as_ref().is_some_and(|env| env.set) {
                    "yes"
                } else {
                    "no"
                }
            ));
        }
    }
    Ok(choices)
}

/// Whether the selected model works, in the order to fix it. Adding capabilities is `/setup`'s
/// job, so this page links there instead of listing them again.
fn doctor_choices(config: &Config) -> ChoiceSpec {
    let selection = config.selection();
    let model = if config.model.trim().is_empty() {
        "No model is selected · Enter chooses one".to_owned()
    } else {
        format!(
            "{}/{} · Enter changes it",
            crate::ui::text::one_line(&selection.provider),
            crate::ui::text::one_line(&selection.model)
        )
    };
    let items = [
        ("models", "1 · Model", model.as_str()),
        (
            "providers",
            "2 · Provider and sign-in",
            "Unknown · Open Providers to check the sign-in and endpoint.",
        ),
        (
            "verify-model",
            "3 · Test a reply",
            "Unknown · sends one small request; you review network use and cost first",
        ),
        (
            "verify-coding",
            "4 · Test tool use",
            "Unknown · sends a small tool exchange; you review network use and cost first",
        ),
        (
            "capabilities",
            "Add an optional capability",
            "Everything `/setup` lists: local models, memory, language servers and more",
        ),
    ]
    .map(|(value, label, detail)| ChoiceItem {
        value: value.into(),
        label: label.into(),
        detail: detail.into(),
        current: false,
    })
    .into();
    let mut spec = choice_spec("Doctor · is the model ready?", items);
    spec.summary = format!(
        "Checks run from top to bottom. A listed or downloaded model is not proof that it works: only steps 3 and 4 test that, for this session and these settings. Opening this page sends and installs nothing.\n{}",
        crate::setup::memory::doctor_text(config)
    );
    spec
}

fn embedding_choices() -> ChoiceSpec {
    choice_spec(
        "Setup · choose an embedding model",
        embeddings::CATALOG
            .iter()
            .map(|model| ChoiceItem {
                value: embeddings::setup_id(model.name),
                label: model.name.to_owned(),
                detail: format!(
                    "{} MB · {} dimensions · {}",
                    model.size_mb, model.dims, model.description
                ),
                current: false,
            })
            .collect(),
    )
}

fn vision_choices(kind: Kind) -> ChoiceSpec {
    choice_spec(
        &format!("Setup · choose a {}", kind.title().to_lowercase()),
        kind.catalog()
            .iter()
            .map(|model| ChoiceItem {
                value: vision_models::setup_id(kind, model.repo),
                label: model.repo.to_owned(),
                detail: format!("{} MB · {}", model.size_mb, model.description),
                current: false,
            })
            .collect(),
    )
}

/// Outcome guidance projects existing local evidence; it never starts a runtime or probes a URL.
fn local_model_choices(
    env: &Env,
    config: &Config,
    discovery: Option<&crate::llm::catalog::Discovery>,
) -> ChoiceSpec {
    let selection = config.selection();
    let mut items: Vec<_> = ["ollama", "llama-cpp", "mlx-runtime"]
        .into_iter()
        .filter_map(recipe)
        .map(|runtime| ChoiceItem {
            value: runtime.id.into(),
            label: format!("1 · {}", runtime.title),
            detail: if deps::is_ready(runtime, env) {
                "Ready · installed locally; running state unknown. Enter reviews existing installation.".into()
            } else {
                "Not set up · review this runtime's plan; install only after confirmation".into()
            },
            current: false,
        })
        .collect();
    items.extend([
        ChoiceItem {
            value: "models".into(),
            label: "2 · Choose a local model".into(),
            detail: format!("Current selection: {}/{} · opens Models; select a local model there", selection.provider, selection.model),
            current: false,
        },
        ChoiceItem {
            value: "providers".into(),
            label: "3 · Check endpoint metadata explicitly".into(),
            detail: discovery
                .and_then(|found| found.providers.iter().find(|provider| provider.id == selection.provider))
                .map_or_else(
                    || "Unknown · no provider check result in this session".to_owned(),
                    |provider| format!("Last known {}: {} · {}", provider.id, provider.state, provider.detail),
                ) + " · opens Providers; use Check metadata connection. Reachable metadata is not a successful inference test.",
            current: false,
        },
        ChoiceItem {
            value: "verify-model".into(),
            label: "4 · Verify selected model response".into(),
            detail: "Separate opt-in inference test · review network/cost disclosure, then confirm; interrupt cancels".into(),
            current: false,
        },
        ChoiceItem {
            value: "verify-coding".into(),
            label: "5 · Check coding/tool compatibility".into(),
            detail: "Separate opt-in synthetic tool roundtrip · no real tools execute".into(),
            current: false,
        },
    ]);
    let mut spec = choice_spec("Setup · use a local model", items);
    spec.summary = "Choose one runtime, not every runtime. Installed does not mean running. Reopen /setup after each step to see current local readiness. Downloads, installs and connection tests are separate explicit actions.".into();
    spec
}

fn choice_spec(title: &str, items: Vec<ChoiceItem>) -> ChoiceSpec {
    ChoiceSpec {
        title: title.to_owned(),
        command: "setup".into(),
        verb: "choose",
        remove: None,
        items,
        ..Default::default()
    }
}

/// Validate before offering installation. Errors retain the existing preview/manual guidance.
/// This reads local state only: no probes, network requests, downloads or settings writes.
fn review_plan(id: &str, env: &Env) -> std::result::Result<String, String> {
    if let Some((kind, repo)) = vision_models::parse_id(id) {
        return Ok(vision_models::preview_text(kind, repo, &env.user_dir));
    }
    if id.starts_with("embeddings") {
        let model = embeddings::model_from_id(id)
            .ok_or_else(|| format!("Invalid embedding setup id `{id}`. Use /setup embeddings."))?;
        let preview = embeddings::preview_with(model, env);
        let ollama = recipe("ollama").ok_or_else(|| "Ollama setup is unavailable.".to_owned())?;
        if !deps::is_ready(ollama, env) && plan::plan(ollama, env).is_err() {
            return Err(preview);
        }
        return Ok(preview);
    }
    let preview = run::preview_text(id, env);
    let Some(target) = recipe(id) else {
        return Err(preview);
    };
    if deps::is_ready(target, env) || plan::setup_blocker(target, env).is_some() {
        return Err(preview);
    }
    Ok(preview)
}

fn guided_command(
    shell: &mut Shell,
    app: &App,
    agent: &mut Agent<'_>,
    parts: &[&str],
) -> Result<Step> {
    let ["choose", id] = parts else {
        shell.note(TITLE, USAGE);
        return Ok(Step::Done);
    };
    match *id {
        "doctor" => {
            let choices = readiness(shell, app)?;
            return shell.open(app, agent, Which::Choice(Box::new(choices)));
        }
        "capabilities" => {
            let choices = setup_choices(&Env::for_layout(&app.layout));
            return shell.open(app, agent, Which::Choice(Box::new(choices)));
        }
        "presets" => return presets::command(shell, app, agent, &[]),
        "local-model" => {
            let env = Env::for_layout(&app.layout);
            let config = app.reload()?;
            let discovery = shell.catalog.get();
            return shell.open(
                app,
                agent,
                Which::Choice(Box::new(local_model_choices(
                    &env,
                    &config,
                    discovery.as_ref(),
                ))),
            );
        }
        "models" => return shell.open(app, agent, Which::Models),
        "providers" => return shell.open(app, agent, Which::Providers),
        "verify-model" => {
            shell.verify_selected_model(app, Some(agent))?;
            return Ok(Step::Done);
        }
        "verify-coding" => {
            shell.verify_coding_model(app, Some(agent))?;
            return Ok(Step::Done);
        }
        "embeddings" => {
            return shell.open(app, agent, Which::Choice(Box::new(embedding_choices())));
        }
        "memory" => return memory_command(shell, app, agent, &[]),
        "grounding" => {
            let choices = vision_choices(Kind::Grounding);
            return shell.open(app, agent, Which::Choice(Box::new(choices)));
        }
        "image-embeddings" => {
            let choices = vision_choices(Kind::ImageEmbedding);
            return shell.open(app, agent, Which::Choice(Box::new(choices)));
        }
        _ => {}
    }
    if let Some(backend) = id.strip_prefix("memory:") {
        return set_memory_backend(shell, app, agent, backend);
    }
    let env = Env::for_layout(&app.layout);
    let preview = match review_plan(id, &env) {
        Ok(preview) => preview,
        Err(message) => {
            shell.note(TITLE, message);
            return Ok(Step::Done);
        }
    };
    // Keep the full plan in the transcript as well as in the scrollable confirmation.
    shell.note(TITLE, &preview);
    if shell.ask(
        "Review setup plan",
        &preview,
        &[
            ("Cancel — change nothing", 'c'),
            ("Install and save settings", 'i'),
        ],
    ) != Some(1)
    {
        shell.note(TITLE, "Setup cancelled. Nothing was installed or changed.");
        return Ok(Step::Done);
    }
    if embeddings::model_from_id(id).is_some() {
        embedding_command(shell, app, &[id, "yes"]);
    } else if vision_models::parse_id(id).is_some() {
        vision_command(shell, app, &[id, "yes"]);
    } else {
        start(shell, app, id);
    }
    Ok(Step::Done)
}

fn start(shell: &mut Shell, app: &App, id: &str) {
    let env = Env::for_layout(&app.layout);
    let Some(target) = recipe(id) else {
        shell.note(TITLE, format!("Unknown capability `{id}`."));
        return;
    };
    if let Some(blocked) = plan::setup_blocker(target, &env) {
        shell.note(TITLE, blocked);
        return;
    }
    let layout = app.layout.clone();
    let id = id.to_owned();
    spawn_job_streaming(shell, "Setup", move |cancel: Arc<AtomicBool>, progress| {
        let done = run::install_and_save(&layout, &id, &cancel, progress)
            .map_err(|error| error.context(format!("Review with /setup {id} before retrying")))?;
        Ok(format!("Set up and saved:\n{}", done.join("\n")))
    });
}

/// `/setup embeddings` lists the catalog; `embeddings:<model>` previews, and `... yes` pulls it
/// through Ollama in the background and assigns it to the embedding role.
fn embedding_command(shell: &mut Shell, app: &App, parts: &[&str]) {
    let Some(model) = parts.first().and_then(|id| embeddings::model_from_id(id)) else {
        shell.note(TITLE, USAGE);
        return;
    };
    match parts {
        [id] if *id == "embeddings" => shell.note(TITLE, embeddings::catalog_text()),
        [_] => shell.note(TITLE, embeddings::preview_text(model, &app.layout.user_dir)),
        [_, "yes"] => {
            let layout = app.layout.clone();
            let model = model.to_owned();
            spawn_job_streaming(shell, "Setup", move |cancel: Arc<AtomicBool>, progress| {
                embeddings::setup(&layout, &model, &cancel, progress)
            });
        }
        _ => shell.note(TITLE, USAGE),
    }
}

/// `/setup grounding` / `/setup image-embeddings` list the curated catalog; `<id>:<repo>` previews,
/// and `... yes` (also on the bare id, meaning the default) downloads it in the background and
/// saves it to the owning vision worker setting.
fn vision_command(shell: &mut Shell, app: &App, parts: &[&str]) {
    let Some((kind, repo)) = parts.first().and_then(|id| vision_models::parse_id(id)) else {
        shell.note(
            TITLE,
            "Invalid model id. Use /setup grounding or /setup image-embeddings to list models, then /setup <id>:<owner/name> yes.",
        );
        return;
    };
    match parts {
        [id] if *id == kind.id() => shell.note(TITLE, vision_models::catalog_text(kind)),
        [_] => shell.note(
            TITLE,
            vision_models::preview_text(kind, repo, &app.layout.user_dir),
        ),
        [_, "yes"] => {
            let layout = app.layout.clone();
            let repo = repo.to_owned();
            spawn_job_streaming(shell, "Setup", move |cancel: Arc<AtomicBool>, progress| {
                vision_models::setup(&layout, kind, &repo, &cancel, progress)
            });
        }
        _ => shell.note(TITLE, USAGE),
    }
}

/// The `/setup memory` picker: one row per backend with what it needs and whether it is ready.
fn memory_choices(config: &Config) -> ChoiceSpec {
    let current = selected(config);
    choice_spec(
        "Setup · choose a memory backend (saved for all projects)",
        BACKENDS
            .iter()
            .map(|(id, label, needs)| {
                let (blocking, optional) = backend_missing(config, *id);
                let status = status_summary(&blocking, &optional);
                ChoiceItem {
                    value: format!("memory:{}", id.as_str()),
                    label: if current == Some(*id) {
                        format!("{label} (current)")
                    } else {
                        (*label).to_owned()
                    },
                    detail: format!("{needs} · {status}"),
                    current: current == Some(*id),
                }
            })
            .collect(),
    )
}

/// `/setup memory [<backend>|offer-semantic]`.
fn memory_command(
    shell: &mut Shell,
    app: &App,
    agent: &mut Agent<'_>,
    args: &[&str],
) -> Result<Step> {
    match args {
        [] => {
            let config = app.reload().unwrap_or_else(|_| app.config.clone());
            shell.open(app, agent, Which::Choice(Box::new(memory_choices(&config))))
        }
        [offer] if *offer == embeddings::OFFER_SEMANTIC_ARG => offer_semantic(shell, app, agent),
        [backend] => set_memory_backend(shell, app, agent, backend),
        _ => {
            shell.note(TITLE, USAGE);
            Ok(Step::Done)
        }
    }
}

/// Asks once, with a single key, whether to switch memory to semantic now that an embedding model
/// is set up or assigned. Declining changes nothing.
fn offer_semantic(shell: &mut Shell, app: &App, agent: &mut Agent<'_>) -> Result<Step> {
    let config = app.reload()?;
    if config.memory.enabled && config.memory.backend == MemoryBackendId::Semantic {
        return Ok(Step::Done);
    }
    let current = if config.memory.enabled {
        backend_label(config.memory.backend)
    } else {
        "Off"
    };
    let body = format!(
        "The embedding model is used only by the semantic memory backend; memory is currently {current}.\nSwitching selects semantic memory for all projects. Facts kept by {current} stay on disk but are no longer recalled."
    );
    let keep = format!("Keep {current}");
    if shell.ask(
        "Use semantic memory?",
        &body,
        &[("Switch to semantic memory", 's'), (keep.as_str(), 'k')],
    ) == Some(0)
    {
        return set_memory_backend(shell, app, agent, MemoryBackendId::Semantic.as_str());
    }
    shell.note(
        TITLE,
        format!(
            "Kept {current}. Switch later with /setup memory semantic or in /settings → Memory."
        ),
    );
    Ok(Step::Done)
}

/// Saves `memory.backend` for all projects through the settings save path, then reports what the
/// backend still needs. Hindsight without its URL is not saved: validation would reject it.
fn set_memory_backend(
    shell: &mut Shell,
    app: &App,
    agent: &mut Agent<'_>,
    name: &str,
) -> Result<Step> {
    let Some(backend) = parse_backend(name) else {
        shell.note(
            TITLE,
            format!("Unknown memory backend `{name}`. Use /setup memory to choose one."),
        );
        return Ok(Step::Done);
    };
    let config = app.reload()?;
    if backend == MemoryBackendId::Hindsight && config.memory.hindsight.endpoint.trim().is_empty() {
        shell.note(
            TITLE,
            "Hindsight needs its Service URL first: open /settings → Memory, choose Hindsight service, and fill the fields it asks for.",
        );
        return Ok(Step::Done);
    }
    let saved = app
        .save_settings(
            Scope::Global,
            &[Change::Set {
                path: "memory.backend".into(),
                value: toml::Value::String(backend.as_str().into()),
            }],
            None,
        )
        .and_then(|()| app.reload());
    let fresh = match saved {
        Ok(fresh) => fresh,
        Err(error) => {
            shell.note(TITLE, format!("Memory backend not changed: {error:#}"));
            return Ok(Step::Done);
        }
    };
    shell.note(TITLE, switch_report(&fresh, backend));
    Ok(shell.config_changed(app, agent, fresh))
}

/// What a switch did and what is still missing, from the config after the save.
fn switch_report(fresh: &Config, backend: MemoryBackendId) -> String {
    let mut lines = vec![format!(
        "Memory backend: {} (saved for all projects).",
        backend_label(backend)
    )];
    if !fresh.memory.enabled || fresh.memory.backend != backend {
        lines.push(format!(
            "This project's settings still select {}; change it in /settings → Memory with \"This project\" scope.",
            if fresh.memory.enabled {
                backend_label(fresh.memory.backend)
            } else {
                "Off"
            }
        ));
    }
    let (blocking, optional) = backend_missing(fresh, backend);
    if blocking.is_empty() && optional.is_empty() {
        lines.push("Ready: nothing else to set up.".to_owned());
    }
    lines.extend(
        blocking
            .into_iter()
            .map(|line| format!("Still needed: {line}")),
    );
    lines.extend(optional.into_iter().map(|line| format!("Optional: {line}")));
    lines.join("\n")
}

#[cfg(test)]
mod tests;
