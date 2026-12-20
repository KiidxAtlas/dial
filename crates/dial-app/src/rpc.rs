//! Versioned newline-delimited JSON control protocol. Stdin is control, stdout is JSON only.
use crate::agent::workflow::todo::TodoList;
use crate::agent::{Agent, Decision, Ui, make_backend};
use crate::config::paths::Layout;
use crate::config::types::Config;
use crate::runtime::tool_output::ToolOutput;
use crate::storage::session::{Session, SessionMeta};
use anyhow::{Context, Result};
use serde_json::{Value, json};
#[cfg(test)]
use std::sync::OnceLock;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

mod actor;
mod auth;
mod checkpoints;
mod checks;
mod client_fs;
mod collaboration;
mod diagnostics;
mod extensions;
mod framing;
mod git_panel;
mod host_tools;
mod host_uris;
mod images;
mod integrations;
mod jobs;
mod knowledge;
mod live_screen_change;
mod live_snapshot;
mod maintenance;
mod models;
mod parity;
mod peers;
pub(crate) mod permissions;
mod provider_admin;
pub use provider_admin::{run as run_provider_admin, run_text_generation};
mod read_jobs;
mod reports;
mod research;
pub(crate) mod rule_author;
mod session_panel;
mod sessions;
mod settings;
mod shared_settings;
mod side_control;
mod skills;
mod text_generation;
mod training;
use sessions::transcript_export;
mod tree;
mod ui;
use actor::voice_stream;
mod workflows;
/// Wire vocabulary shared with clients: versions, the method table and error codes.
pub use dial_protocol::PROTOCOL_VERSION;
#[cfg(test)]
use dial_protocol::{DEFAULT_PROTOCOL_VERSION, METHODS};
use dial_protocol::{ErrorCode, PRINT_REQUEST_BYTES, SUPPORTED_PROTOCOL_VERSIONS};
pub(crate) use framing::ready_frame;
use framing::{
    Envelope, Hello, MAX_REQUEST, ReservedReply, Sender, check_keys, known_method, read_stdio,
    request_limit,
};
#[cfg(test)]
use framing::{
    MAX_ACP_REQUEST, Output, capability_available, hello_flag, negotiated_version, read_request,
    read_request_limit,
};
pub(super) use framing::{RequestError, coded, unknown_method};
pub(crate) use ui::tool_output_event;
use ui::{PendingQuestion, RpcUi};
#[cfg(test)]
use ui::{ends_model_request, node_metadata};
#[cfg(test)]
pub(crate) use ui::{tool_progress_event, tool_result_event, typed_notice};
/// Queued `steer` messages per active turn.
const MAX_STEERING: usize = 8;
const MAX_SEED_MESSAGES: usize = 200;
const MAX_SEED_ENTRY_BYTES: usize = 1024 * 1024;
const MAX_MEMORY_COMMAND_BYTES: usize = 8192;
const MESSAGES_PAGE_DEFAULT: u64 = 50;
const MESSAGES_PAGE_MAX: u64 = 500;
/// Serialized bytes one `messages_page` reply may carry. A page stops before the record that would
/// exceed it, so pages of large records stay far inside the client's frame limit. The first record
/// of a page is always admitted, so every page makes progress.
const MESSAGES_PAGE_BYTES: usize = 4 * 1024 * 1024;
/// Largest record a page can carry. The client reads at most 64 MiB per frame; this is the same
/// budget the recovery snapshot is held to. A larger record is refused by name (`refused`), never
/// clipped, stubbed or silently skipped.
const MESSAGE_RECORD_MAX_BYTES: usize = live_snapshot::MAX_RECOVERY_SNAPSHOT_BYTES;
/// `tool_result` events clip their text to this many bytes (the model-visible result is unchanged).
const TOOL_RESULT_EVENT_BYTES: usize = 24 * 1024;

mod client_context;
mod identity_context;
mod type_context;

/// Admission and pending input share one lock so settlement cannot race a late steer.
#[derive(Default)]
struct Steering {
    turn: Option<(String, Value)>,
    pending: Vec<String>,
    /// Speech heard by the live session microphone during the turn. Unlike typed steering it
    /// interrupts nothing: the turn reads it at its next model-request boundary.
    spoken: Vec<String>,
}
impl Steering {
    fn begin(&mut self, session: &str, request: Value) {
        self.pending.clear();
        self.spoken.clear();
        self.turn = Some((session.to_owned(), request));
    }

    fn end(&mut self) -> usize {
        self.turn = None;
        let discarded = self.pending.len() + self.spoken.len();
        self.pending.clear();
        self.spoken.clear();
        discarded
    }

    fn admit(&self, session: Option<&str>) -> Result<()> {
        let Some((active, _)) = &self.turn else {
            return Err(coded(ErrorCode::NotPending, "no active steerable turn"));
        };
        if session.is_some_and(|session| session != active) {
            return Err(coded(
                ErrorCode::NotPending,
                "that session has no active turn",
            ));
        }
        if self.pending.len() + self.spoken.len() >= MAX_STEERING {
            return Err(coded(ErrorCode::Busy, "turn input queue full"));
        }
        Ok(())
    }

    fn enqueue(&mut self, text: &str, session: Option<&str>) -> Result<()> {
        self.admit(session)?;
        self.pending.push(text.to_owned());
        Ok(())
    }

    fn enqueue_spoken(&mut self, text: &str) -> Result<()> {
        self.admit(None)?;
        self.spoken.push(text.to_owned());
        Ok(())
    }

    fn take(&mut self) -> Vec<String> {
        std::mem::take(&mut self.pending)
    }
}

fn task_status_id(params: &Value) -> Result<Option<&str>> {
    match params.get("id") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(id)) => Ok(Some(id)),
        Some(_) => Err(coded(
            ErrorCode::InvalidParams,
            "task_status id must be a string",
        )),
    }
}

fn invalid(error: impl std::fmt::Display) -> anyhow::Error {
    coded(ErrorCode::InvalidParams, error)
}

/// Decode directly from the frame. Methods with redacted errors keep their own mapping.
fn decode_params<T: serde::de::DeserializeOwned>(params: &Value) -> Result<T> {
    T::deserialize(params).map_err(invalid)
}

/// Only for methods where omitted or null params mean an empty object.
fn decode_params_or_empty<T: serde::de::DeserializeOwned>(params: &Value) -> Result<T> {
    if params.is_null() {
        decode_params(&json!({}))
    } else {
        decode_params(params)
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct TranscriptPage {
    id: String,
    node: Option<String>,
    offset: u64,
}

fn transcript_page_params(params: &Value) -> Result<TranscriptPage> {
    serde_json::from_value(params.clone()).map_err(|_| {
        coded(
            ErrorCode::InvalidParams,
            "expected worker id and unsigned offset",
        )
    })
}

type WorkerArchive<'a> = (&'a Layout, &'a str);

fn with_worker_archive(
    result: Result<Value>,
    archive: Option<WorkerArchive<'_>>,
    id: Option<&str>,
) -> Result<Value> {
    let Some((layout, session)) = archive else {
        return result;
    };
    use crate::agent::workers::child_transcript::archived_statuses;
    if id.is_some() {
        return result.or_else(|error| {
            archived_statuses(layout, session, id)
                .into_iter()
                .next()
                .ok_or(error)
        });
    }
    let mut result = result?;
    if let Some(rows) = result.as_array_mut() {
        let archive = archived_statuses(layout, session, None);
        let remaining: Vec<_> = archive
            .into_iter()
            .filter(|status| !rows.iter().any(|live| live["id"] == status["id"]))
            .collect();
        rows.extend(remaining);
    }
    Ok(result)
}

fn with_archived_transcript(
    result: Result<Value>,
    archive: Option<WorkerArchive<'_>>,
    page: &TranscriptPage,
    tasks: &crate::agent::LiveTaskControl,
) -> Result<Value> {
    match archive {
        Some((layout, session)) if result.is_err() && tasks.current_node(&page.id).is_none() => {
            crate::agent::workers::child_transcript::archived_page(
                layout,
                session,
                &page.id,
                page.node.as_deref(),
                page.offset,
            )
        }
        _ => result,
    }
}

fn task_activity_params(params: &Value) -> Result<()> {
    if params.is_null() {
        Ok(())
    } else {
        check_keys(params, &[], "task_activity")
    }
}

fn task_board_params(params: &Value) -> Result<()> {
    if params.is_null() {
        Ok(())
    } else {
        check_keys(params, &[], "task_board")
    }
}

fn task_activity_reply(workers: Value, tasks: &crate::agent::LiveTaskControl) -> Value {
    json!({"workers":workers,"activity":tasks.activity()})
}

fn live_task_status(
    out: &Sender,
    cache: &Mutex<QueryProjection>,
    id: &Value,
    method: &str,
    params: &Value,
    archive_layout: Option<&std::sync::RwLock<Layout>>,
) -> Result<()> {
    let (tasks, reply, session) = {
        let projection = cache.lock().unwrap_or_else(|p| p.into_inner());
        let output = out.mapping()?;
        anyhow::ensure!(
            projection.state["session_id"].as_str() == output.envelope.session_id.as_deref(),
            coded(ErrorCode::Busy, "session is changing")
        );
        let tasks = projection
            .tasks
            .clone()
            .ok_or_else(|| coded(ErrorCode::Busy, "worker status unavailable"))?;
        (
            tasks,
            out.reserve_reply(&output)?,
            output.envelope.session_id.clone(),
        )
    };
    let layout =
        archive_layout.map(|layout| layout.read().unwrap_or_else(|p| p.into_inner()).clone());
    let archive = layout.as_ref().zip(session.as_deref());
    let result = if method == "task_transcript" {
        transcript_page_params(params).and_then(|p| {
            let result = tasks.transcript_page(&p.id, p.node.as_deref(), p.offset);
            with_archived_transcript(result, archive, &p, &tasks)
        })
    } else if method == "task_board" {
        task_board_params(params).map(|()| tasks.board())
    } else if method == "task_activity" {
        task_activity_params(params).and_then(|()| {
            let workers = with_worker_archive(
                tasks.status(None).map_err(anyhow::Error::msg),
                archive,
                None,
            )?;
            Ok(task_activity_reply(workers, &tasks))
        })
    } else {
        task_status_id(params).and_then(|worker| {
            with_worker_archive(
                tasks.status(worker).map_err(anyhow::Error::msg),
                archive,
                worker,
            )
        })
    };
    reply.complete(id, result);
    Ok(())
}

fn change_approval(approval: &crate::config::types::LiveApproval, params: &Value) -> Result<Value> {
    let mode: crate::config::types::Approval = serde_json::from_value(params["mode"].clone())
        .map_err(|_| {
            coded(
                ErrorCode::InvalidParams,
                "set_approval requires params.mode: ask, write, auto, readonly or yolo",
            )
        })?;
    approval.set(mode);
    Ok(json!({"approval":mode,"description":mode.description()}))
}

fn live_approval_change(
    cache: &Mutex<QueryProjection>,
    busy: &AtomicBool,
    prompt_queued: &AtomicBool,
    params: &Value,
) -> Result<Value> {
    let projection = cache.lock().unwrap_or_else(|p| p.into_inner());
    // During a session/configuration switch the last published handle may no longer be current.
    anyhow::ensure!(
        projection.turn_running
            || prompt_queued.load(Ordering::SeqCst)
            || !busy.load(Ordering::SeqCst),
        coded(ErrorCode::Busy, "session is changing")
    );
    let approval = projection
        .approval
        .as_ref()
        .ok_or_else(|| coded(ErrorCode::Busy, "session approval is unavailable"))?;
    change_approval(approval, params)
}

/// Healthy work has no artificial deadline. Only cancellation/connection teardown has this bound.
const CLEANUP_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a prompt waits for an idle client request to release the actor slot.
const TRANSIENT_BUSY_WAIT: Duration = Duration::from_secs(5);
fn stop_owned_tasks(agent: &mut Agent<'_>, ui: &mut RpcUi) {
    let control = agent.live_task_control();
    for (id, running) in control.list() {
        if running {
            let _ = control.cancel(&id);
        }
    }
    let started = Instant::now();
    while control.list().iter().any(|(_, running)| *running) {
        agent.pump_subagents(ui);
        if started.elapsed() >= CLEANUP_TIMEOUT {
            eprintln!(
                "control cancellation did not settle within 10 seconds; terminating owned actor"
            );
            let _ = crate::flush_stdout_on_exit();
            std::process::exit(1);
        }
        thread::sleep(Duration::from_millis(20));
    }
    agent.pump_subagents(ui);
}

/// Worker-owned query projection. `state` and `messages` are kept apart so a `state` query is
/// answered without reading or cloning the message history.
struct QueryProjection {
    state: Value,
    messages: Value,
    evidence: diagnostics::EvidenceProjection,
    cursor: crate::storage::session::MessageCursor,
    todo: Value,
    tasks: Option<crate::agent::LiveTaskControl>,
    approval: Option<crate::config::types::LiveApproval>,
    title: Option<crate::storage::session::LiveTitle>,
    turn_running: bool,
}

impl Default for QueryProjection {
    fn default() -> Self {
        Self {
            state: Value::Null,
            messages: json!([]),
            evidence: Default::default(),
            cursor: Default::default(),
            todo: json!([]),
            tasks: None,
            approval: None,
            title: None,
            turn_running: false,
        }
    }
}

/// Every discoverable slash command, with where its engine operation lives for an RPC client
/// and its full `dial-commands` descriptor metadata.
fn available_commands(layout: &Layout) -> Value {
    let mut commands: Vec<Value> = crate::app::discoverable_commands()
        .map(|(name, usage, description)| {
            let rpc = parity::parity(name).map(parity::Parity::json);
            let descriptor = crate::ui::command_surface::command_spec(name)
                .map(crate::ui::command_surface::descriptor);
            let mut entry = json!({
                "name": name,
                "usage": usage,
                "description": description,
                "kind": "builtin",
                "rpc": rpc,
            });
            if let Some(desc) = descriptor {
                entry["descriptor"] = json!(desc);
            }
            entry
        })
        .collect();
    // Custom and skill commands are prompt templates that `send` expands.
    commands.extend(crate::app::prompt_commands(layout).into_iter().map(
        |(name, usage, description, kind)| {
            json!({"name":name,"usage":usage,"description":description,"kind":kind,"rpc":{"surface":"method","method":"send"}})
        },
    ));
    json!({
        "commands": commands,
        "categories": crate::ui::command_surface::category_infos(),
    })
}

/// The single `state` projection, used by the worker's `state` arm and by the cached reader reply.
fn state_projection(agent: &Agent<'_>) -> Value {
    let (usage_total, usage_turn) = agent.usage();
    let workspace = agent.workspace();
    let mut current_model = models::current(agent.effective_config());
    current_model["context_window"] = json!(agent.context_window());
    current_model["resident"] = json!(agent.local_model_resident());
    if let Some(loaded) = agent.loaded_context_window() {
        current_model["loaded_context_window"] = json!(loaded);
    }
    if let Some(requested) = agent.effective_config().requested_context_window() {
        current_model["requested_context_window"] = json!(requested);
    }
    if let Some(bytes) = crate::llm::local_fit::cached_memory_bytes() {
        current_model["system_memory_bytes"] = json!(bytes);
    }
    json!({"session_id":agent.session().id(),"title":agent.session().title(),"tools":agent.tool_names(),
        "plan_mode":agent.plan_mode(),"approval":agent.approval(),"cost":agent.session_cost(),
        "working_modes":workflows::modes(agent),
        "cost_note":"observed priced session spend, not an invoice total; usage has explicit unknown-cost coverage",
        "observed_cost":usage_total.all.observed_cost_usd,"usage":{"total":usage_total,"turn":usage_turn},
        "metrics":agent.metrics(),"efficiency":agent.efficiency_report(),"speculation":agent.speculation_stats(),"tree":agent.session().execution_tree(),
        "session_review":agent.session_review_report(),
        "workspace":{"root":workspace.root(),"dirs":workspace.additional_roots()},
        "current_model":current_model})
}

/// The schema clients generate bindings from: `docs/rpc-schema.json` as built into this engine.
const SCHEMA_JSON: &str = include_str!("../../../docs/rpc-schema.json");

fn schema_document() -> Result<Value> {
    serde_json::from_str(SCHEMA_JSON).context("embedded RPC schema is invalid")
}

fn changelog_result(params: &Value) -> Result<Value> {
    use crate::changelog;

    let args = match params {
        Value::Null => "",
        Value::Object(fields) if fields.is_empty() => "",
        Value::Object(fields) if fields.len() == 1 => fields
            .get("args")
            .and_then(Value::as_str)
            .ok_or_else(|| coded(ErrorCode::InvalidParams, "changelog expects an args string"))?,
        _ => {
            return Err(coded(
                ErrorCode::InvalidParams,
                "changelog expects an args string",
            ));
        }
    };
    let view =
        changelog::parse_view(args).map_err(|error| coded(ErrorCode::InvalidParams, error))?;
    let entries = changelog::parse(changelog::CHANGELOG);
    Ok(json!({"entries": changelog::select(&entries, view)}))
}

/// Native controller methods that never touch the agent: session administration, the offline
/// model listing, settings and the protocol schema. Reads run off the controller thread; writes
/// run on it, so a later request observes an earlier write. `current` is the active session and
/// model from the worker's cached projection. `config` is replaced when `apply_settings` rebuilds.
struct Admin {
    layout: Arc<std::sync::RwLock<Layout>>,
    config: Arc<std::sync::RwLock<Config>>,
    scan: Arc<models::ModelScan>,
    /// Command-line settings, kept when a method reads the saved configuration again.
    overlay: toml::Table,
}

impl Admin {
    fn layout(&self) -> Layout {
        self.layout
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    fn current(
        projection: &QueryProjection,
    ) -> (Option<String>, crate::llm::model_config::ModelSelection) {
        let state = &projection.state;
        let model = &state["current_model"];
        (
            state["session_id"].as_str().map(str::to_owned),
            crate::llm::model_config::ModelSelection {
                provider: model["provider"].as_str().unwrap_or_default().to_owned(),
                model: model["model_id"].as_str().unwrap_or_default().to_owned(),
                ..Default::default()
            },
        )
    }

    /// The configuration as saved now (with this launch's command-line settings), so a change
    /// saved by an earlier request is visible before `apply_settings`.
    fn saved_config(&self) -> Result<Config> {
        crate::config::settings_store::load_config(&self.layout(), &self.overlay)
            .map_err(|error| coded(ErrorCode::InvalidParams, error))
    }

    /// `runtime_update` `check`, run in its own bounded lane. The published configuration is the
    /// one the actor's agent was built from, so its sandbox gate matches the session's effective
    /// gate.
    /// `cancel` is the connection's token: closing the connection cancels the probe.
    fn runtime_check(
        &self,
        params: &Value,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<Value> {
        let config = self
            .config
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        integrations::runtime_update(&self.layout(), &config, params, cancel, &mut |_| {})
    }

    fn verify_model_role(
        &self,
        params: &Value,
        current: crate::llm::model_config::ModelSelection,
        cancel: Arc<std::sync::atomic::AtomicBool>,
    ) -> Result<Value> {
        let load = || {
            let layout = self.layout();
            let config = crate::config::settings_store::load_config(&layout, &self.overlay)
                .map_err(|error| coded(ErrorCode::InvalidParams, error))?;
            Ok((layout, config))
        };
        let (layout, config) = load()?;
        models::verify_role(&layout, &config, &current, &self.scan, params, cancel, load)
    }

    /// Only reads may run off the controller. Keep session navigation and local settings
    /// apart from provider probes and potentially long repository and report reads.
    fn read_lane(method: &str, params: &Value) -> Option<read_jobs::ReadLane> {
        use read_jobs::ReadLane::{General, Sessions, Settings};
        match method {
            "list_models" if params["refresh"] == true => Some(General),
            "list_models"
            | "image_settings"
            | "settings_schema"
            | "get_settings"
            | "get_default_thinking"
            | "list_checks"
            | "get_schema"
            | "list_hooks"
            | "ssh_hosts"
            | "computer_status"
            | "replay_status" => Some(Settings),
            "list_sessions" | "resolve_session" | "search_sessions" | "session_messages" => {
                Some(Sessions)
            }
            "read_image_artifact"
            | "list_extensions"
            | "list_mcp_servers"
            | "list_skills"
            | "code_history"
            | "stats"
            | "knowledge_report"
            | "project_understanding"
            | "project_experience"
            | "doctor"
            | "list_worktrees"
            | "list_changes"
            | "commit_preview"
            | "import_candidates"
            | "get_available_commands"
            | "platform_capabilities"
            | "replay_save"
            | "training_status" => Some(General),
            _ => None,
        }
    }

    fn handle(
        &self,
        method: &str,
        params: &Value,
        current: (Option<String>, crate::llm::model_config::ModelSelection),
    ) -> Result<Value> {
        let (session, model) = current;
        let config = self.config.read().unwrap_or_else(|p| p.into_inner());
        let layout = self.layout();
        match method {
            "list_sessions" => sessions::list(&layout, session.as_deref(), params),
            "resolve_session" => sessions::resolve(&layout, params),
            "search_sessions" => sessions::search(&layout, params),
            "session_messages" => sessions::messages(&layout, params),
            "read_image_artifact" => images::artifact(&layout.state_dir.join("artifacts"), params),
            "delete_session" => sessions::delete(&layout, session.as_deref(), params),
            "pin_session" => sessions::pin(&layout, params),
            "list_models" => {
                let inventory = models::inventory_opt_in(params)?;
                let provider = match params.get("provider").filter(|value| !value.is_null()) {
                    Some(value) => Some(
                        value
                            .as_str()
                            .filter(|provider| !provider.is_empty())
                            .context("provider must be a non-empty string")?,
                    ),
                    None => None,
                };
                let purpose = match params.get("purpose").filter(|value| !value.is_null()) {
                    None => None,
                    Some(value) => match value.as_str() {
                        Some("chat") => None,
                        Some("image") => Some(models::Purpose::Image),
                        Some("embedding") => Some(models::Purpose::Embedding),
                        Some("decision") => Some(models::Purpose::Decision),
                        _ => {
                            return Err(coded(
                                ErrorCode::InvalidParams,
                                "purpose must be \"chat\", \"image\", \"embedding\" or \"decision\"",
                            ));
                        }
                    },
                };
                let refresh = match params.get("refresh").filter(|value| !value.is_null()) {
                    None => false,
                    Some(value) => value.as_bool().ok_or_else(|| {
                        coded(ErrorCode::InvalidParams, "refresh must be a boolean")
                    })?,
                };
                let exact = match params.get("exact_routes") {
                    None => false,
                    Some(value) => value.as_bool().ok_or_else(|| {
                        coded(ErrorCode::InvalidParams, "exact_routes must be a boolean")
                    })?,
                };
                // Reserve the scan under the config lock, but perform provider I/O outside it.
                let mut cfg = config.clone();
                let ticket = refresh.then(|| self.scan.begin());
                let previous = self.scan.snapshot();
                drop(config);
                if inventory {
                    cfg = self.saved_config()?;
                } else if purpose.is_none() || purpose == Some(models::Purpose::Decision) {
                    let saved = self.saved_config()?;
                    if purpose.is_none() {
                        cfg.model_favorites = saved.model_favorites;
                    }
                    if provider.is_none_or(|p| p == "mlx") {
                        cfg.local_model_engines = saved.local_model_engines;
                    }
                }
                let (checked, discovered) = if let Some(ticket) = ticket {
                    let (checked, rows) = models::refresh_and_check(
                        &layout,
                        &cfg,
                        if inventory { None } else { purpose },
                        provider,
                    );
                    (Some(checked), Some(self.scan.publish(ticket, rows)?))
                } else {
                    (None, previous)
                };
                let models = if inventory {
                    let role = params["purpose"].as_str().map(|_| {
                        purpose.map_or(crate::llm::catalog::readiness::Role::Chat, Into::into)
                    });
                    let current = if model.provider.is_empty() {
                        cfg.selection()
                    } else {
                        model
                    };
                    models::inventory_list(
                        &layout, &cfg, &current, provider, role, &self.scan, exact,
                    )
                } else if let Some(purpose) = purpose {
                    models::role_list(
                        &cfg,
                        &layout.user_dir,
                        provider,
                        purpose,
                        discovered.as_deref(),
                    )
                } else {
                    let current = if model.provider.is_empty() {
                        cfg.selection()
                    } else {
                        model
                    };
                    models::chat_list(
                        &cfg,
                        &current,
                        &layout.user_dir,
                        provider,
                        discovered.as_deref(),
                    )
                };
                let mut reply = json!({"models": models});
                if inventory {
                    reply["inventory_version"] = json!(dial_protocol::MODEL_INVENTORY_VERSION);
                }
                if let Some(checked) = checked {
                    reply["checked"] = checked;
                }
                Ok(reply)
            }
            "set_role_model" => {
                let discovered = self.scan.snapshot();
                if models::inventory_opt_in(params)? {
                    drop(config);
                    models::set_role_model_for_scan(
                        &layout,
                        &self.saved_config()?,
                        params,
                        discovered.as_deref(),
                        Some(&self.scan),
                    )
                } else {
                    models::set_role_model(&layout, &config, params, discovered.as_deref())
                }
            }
            "image_settings" => {
                drop(config);
                Ok(images::settings(&self.saved_config()?))
            }
            "delete_local_model" => {
                drop(config);
                let in_use = crate::llm::catalog::models_in_use_with_current(
                    &self.saved_config()?,
                    Some(&model),
                );
                let result = models::delete_local(params, &in_use)?;
                if result["deleted"] == true {
                    self.scan.reset();
                }
                Ok(result)
            }
            "settings_schema" => Ok(settings::schema()),
            "get_settings" => settings::get(&layout, params),
            "get_default_thinking" => settings::default_thinking(&layout, params, false),
            "set_default_thinking" => settings::default_thinking(&layout, params, true),
            "set_setting" => settings::set(&layout, params),
            "set_settings" => settings::set_many(&layout, params),
            "reset_setting" => settings::reset(&layout, params),
            "list_extensions" => {
                drop(config);
                Ok(extensions::list(
                    &layout,
                    &self.saved_config()?,
                    params["status_only"] == true,
                ))
            }
            "list_mcp_servers" => {
                drop(config);
                extensions::shared::inventory(&layout, &self.overlay, params)
            }
            "get_schema" => schema_document(),
            "list_checks" => Ok(checks::list(&config)),
            "add_check" => checks::add(&layout, params),
            "remove_check" => checks::remove(&layout, params),
            "list_skills" => skills::list(&layout, &config.skills.registries, params),
            "code_history" => reports::code_history(&layout, &config, params),
            "stats" => reports::stats(&layout, params),
            "knowledge_report" => knowledge::report(&layout, &config, params),
            "project_understanding" => reports::understanding(&layout, params),
            "project_experience" => reports::experience(&layout, params),
            "doctor" => integrations::doctor(&layout, self.saved_config().ok().as_ref(), params),
            // Saved, not running, configuration: an edit made with `set_setting` shows at once.
            "list_hooks" => integrations::hooks(&self.saved_config()?),
            "ssh_hosts" => integrations::ssh_hosts(&self.saved_config()?),
            "list_worktrees" => integrations::worktrees(&layout.project_root),
            "list_changes" => integrations::changes(&layout.project_root, params),
            "commit_preview" => {
                integrations::commit_preview(&layout, &self.saved_config()?, params)
            }
            "import_candidates" => integrations::import_candidates(&layout, params),
            "import_session" => integrations::import_session(&layout, params),
            "computer_status" => Ok(integrations::computer_status(&self.saved_config()?)),
            "replay_status" => Ok(integrations::replay_status(&self.saved_config()?, &config)),
            "replay_save" => integrations::replay_save(params),
            "get_available_commands" => Ok(available_commands(&layout)),
            "platform_capabilities" => {
                serde_json::to_value(dial_core::platform::capabilities::probe()).map_err(Into::into)
            }
            "training_status" => training::status(&layout, &config, params),
            _ => Err(unknown_method()),
        }
    }
}

fn query_snapshot(agent: &Agent<'_>, projection: &mut QueryProjection) {
    projection.state = state_projection(agent);
    projection.tasks = Some(agent.live_task_control());
    projection.approval = Some(agent.live_approval());
    projection.title = agent.session().live_title();
    projection.evidence = diagnostics::snapshot(agent);
    projection.todo = agent.todo().snapshot();
    refresh_messages(agent.session(), projection);
}

/// History for clients is the active branch's conversation as it happened, not the model's
/// compacted view: compaction summaries and carried context never replace what the user said.
fn refresh_messages(session: &Session, projection: &mut QueryProjection) {
    let delta = session.client_message_delta(&mut projection.cursor);
    let messages = projection
        .messages
        .as_array_mut()
        .expect("message projection is an array");
    if delta.reset {
        messages.clear();
    }
    messages.extend(
        delta
            .messages
            .into_iter()
            .map(|message| message.into_owned()),
    );
}

/// Reply to a `state` query: the cached projection plus the live busy flag. Never includes messages.
fn state_reply(projection: &QueryProjection, busy: bool) -> Result<Value> {
    anyhow::ensure!(
        projection.state.is_object(),
        "RPC state snapshot is unavailable"
    );
    let mut state = projection.state.clone();
    state["busy"] = json!(busy);
    if let Some(approval) = &projection.approval {
        state["approval"] = json!(approval.get());
    }
    Ok(state)
}

/// Reply to `get_modes` from the cached state projection without taking the actor's busy slot.
fn modes_reply(projection: &QueryProjection) -> Result<Value> {
    let modes = &projection.state["working_modes"];
    anyhow::ensure!(modes.is_object(), "RPC state snapshot is unavailable");
    Ok(modes.clone())
}

/// Reply to `goal { action: "get" }` from the cached state projection without taking the busy slot.
fn goal_get_reply(projection: &QueryProjection) -> Result<Value> {
    let goal = &projection.state["working_modes"]["modes"]["goal"];
    anyhow::ensure!(goal.is_object(), "RPC state snapshot is unavailable");
    Ok(json!({ "goal": goal.clone() }))
}

/// Page the cached history without copying unrelated messages. Invalid cursors must not silently
/// restart pagination: clients otherwise cannot distinguish a malformed request from the first page.
fn messages_page(messages: &[Value], params: &Value) -> Result<Value> {
    anyhow::ensure!(
        params.is_null() || params.is_object(),
        "params must be an object"
    );
    let offset = match params.get("offset").filter(|value| !value.is_null()) {
        Some(value) => usize::try_from(
            value
                .as_u64()
                .context("offset must be an unsigned integer")?,
        )
        .context("message offset cannot be represented on this platform")?,
        None => match params.get("cursor").filter(|value| !value.is_null()) {
            Some(value) => value
                .as_str()
                .context("cursor must be a string")?
                .parse::<usize>()
                .context("invalid message cursor")?,
            None => 0,
        },
    };
    let limit = match params.get("limit").filter(|value| !value.is_null()) {
        Some(value) => value
            .as_u64()
            .context("limit must be an unsigned integer")?,
        None => MESSAGES_PAGE_DEFAULT,
    }
    .clamp(1, MESSAGES_PAGE_MAX) as usize;
    anyhow::ensure!(offset <= messages.len(), "message offset is past the end");
    let mut page = Vec::new();
    let mut bytes = 0;
    let mut end = offset;
    while end < messages.len() && page.len() < limit {
        let record = &messages[end];
        let Some(size) = live_snapshot::serialized_within(record, MESSAGE_RECORD_MAX_BYTES) else {
            // Never clipped or replaced by a stand-in: a record that cannot fit one frame is refused
            // by name. A page that already has records ends before it, so the refusal comes only
            // from the request whose first record it is.
            if page.is_empty() {
                return Err(coded(
                    ErrorCode::Refused,
                    format!(
                        "message {end} is larger than the {MESSAGE_RECORD_MAX_BYTES}-byte frame limit and cannot be paged; history was not truncated. To get its exact stored bytes, call session_diagnostic with action \"dump_all\" for this session: it writes a private archive of the raw journal, which can contain secrets, so do not share it blindly"
                    ),
                ));
            }
            break;
        };
        if !page.is_empty() && bytes + size > MESSAGES_PAGE_BYTES {
            break;
        }
        bytes += size;
        page.push(record.clone());
        end += 1;
    }
    Ok(
        json!({"messages":page,"offset":offset,"total":messages.len(),
        "next_offset":(end < messages.len()).then_some(end)}),
    )
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum ReplySurface {
    #[default]
    Other,
    Chat,
    Companion,
    Worker,
}

impl ReplySurface {
    fn desktop() -> Self {
        match std::env::var("DIAL_COMPANION_SESSION").as_deref() {
            Ok("chat") => Self::Chat,
            Ok("conversation") => Self::Companion,
            Ok("worker") => Self::Worker,
            _ => Self::Other,
        }
    }

    fn speaker_toggle(self) -> bool {
        matches!(self, Self::Chat | Self::Companion)
    }
}

/// Live voice state of one control connection. The audio gate serializes cancelled workers
/// unwinding, new playback, and the legacy one-shot `live_listen` capture without blocking
/// the RPC control reader. The session microphone (`mic`) is the one continuous capture.
#[derive(Default)]
struct LiveState {
    session: Option<crate::voice::live::LiveSession>,
    reply_surface: ReplySurface,
    /// The speaker switch for the active Desktop chat, independent of microphone state.
    spoken_replies: Arc<AtomicBool>,
    /// A legacy one-shot `live_listen` recording.
    capture: Option<Arc<AtomicBool>>,
    speech: Option<Arc<voice_stream::Control>>,
    bookmark: Option<voice_stream::Bookmark>,
    audio: Arc<Mutex<()>>,
    last_progress: Option<Instant>,
    /// The client asked for continuous listening (`live_start` with `listen: true`).
    listening: bool,
    mic: Option<voice_stream::Mic>,
    mic_seq: u64,
    /// The user closed the microphone (`live_mute` with `microphone: false`).
    mic_closed: bool,
    wake_word: Option<voice_stream::WakeWord>,
    wake_chats: Vec<voice_stream::WakeChat>,
    /// Changes when a live session starts or stops, so late transcripts of an ended session
    /// are discarded.
    session_seq: u64,
    /// Our own playback, the session microphone's echo reference.
    playback: Arc<crate::voice::live::Playback>,
    utterance_seq: u64,
    /// Ordinary speech awaiting a final transcript, including recognition in flight.
    hearing: std::collections::HashSet<u64>,
    /// Heard speech in order, sent one turn at a time.
    utterances: std::collections::VecDeque<voice_stream::Utterance>,
    listen_params: Value,
    /// The turn running in this live session, which heard speech steers.
    turn: Option<voice_stream::TurnBrief>,
    turn_seq: u64,
    pending_images: Vec<LiveImage>,
    accepted_image_ids: std::collections::HashSet<String>,
}

#[derive(Clone, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct LiveImage {
    id: String,
    path: String,
    #[serde(default, deserialize_with = "live_image_utterance")]
    utterance_id: Option<u64>,
}

// Missing means a regular draft image. Reject explicit null rather than broadening its scope.
fn live_image_utterance<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<u64>, D::Error> {
    let id: std::num::NonZeroU64 = serde::Deserialize::deserialize(deserializer)?;
    Ok(Some(id.get()))
}

const MAX_LIVE_IMAGES: usize = 10;

impl LiveState {
    fn images_for_utterance(&self, utterance_id: Option<u64>) -> Vec<LiveImage> {
        self.pending_images
            .iter()
            .filter(|image| image.utterance_id.is_none() || image.utterance_id == utterance_id)
            .take(MAX_LIVE_IMAGES)
            .cloned()
            .collect()
    }
}

fn stage_live_images(state: &mut LiveState, params: &Value) -> Result<Value> {
    let images: Vec<LiveImage> =
        serde_json::from_value(params["images"].clone()).map_err(|err| {
            coded(
                ErrorCode::InvalidParams,
                format!("invalid voice images: {err}"),
            )
        })?;
    let mut ids = std::collections::HashSet::new();
    if images.len() > MAX_LIVE_IMAGES
        || images.iter().any(|image| {
            image.id.is_empty()
                || image.id.len() > 128
                || image.path.is_empty()
                || !ids.insert(&image.id)
        })
    {
        return Err(coded(
            ErrorCode::InvalidParams,
            "expected at most 10 voice images with unique ids and nonempty paths",
        ));
    }
    // A camera update must not replace a manual draft or another queued utterance.
    let mut scopes: std::collections::HashSet<_> =
        images.iter().map(|image| image.utterance_id).collect();
    if images.is_empty() {
        scopes.insert(None);
    }
    if state
        .pending_images
        .iter()
        .any(|image| !scopes.contains(&image.utterance_id) && ids.contains(&image.id))
    {
        return Err(coded(
            ErrorCode::InvalidParams,
            "voice image id already staged",
        ));
    }
    state
        .pending_images
        .retain(|image| !scopes.contains(&image.utterance_id));
    state.pending_images.extend(
        images
            .into_iter()
            .filter(|image| !state.accepted_image_ids.contains(&image.id)),
    );
    // Manual images first. Untranscribed or late frames may never be accepted;
    // evict whole oldest utterances to bound their storage independently of drafts.
    state.pending_images.sort_by_key(|image| image.utterance_id);
    let draft = state
        .pending_images
        .partition_point(|image| image.utterance_id.is_none());
    while state.pending_images.len() > draft + MAX_LIVE_IMAGES {
        let oldest = state.pending_images[draft].utterance_id;
        state
            .pending_images
            .retain(|image| image.utterance_id != oldest);
    }
    let staged = state
        .pending_images
        .iter()
        .filter(|image| scopes.contains(&image.utterance_id))
        .count();
    Ok(json!({"staged":staged}))
}

fn live_state<T>(live: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    live.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn stop_capture(state: &mut LiveState) {
    if let Some(cancel) = &state.capture {
        cancel.store(true, Ordering::SeqCst);
    }
}

fn companion_conversation() -> bool {
    ReplySurface::desktop() == ReplySurface::Companion
}

fn stop_speech(state: &mut LiveState) {
    if let Some(control) = state.speech.take() {
        control.stop();
    }
}

fn set_spoken_replies(state: &mut LiveState, enabled: bool) {
    state.spoken_replies.store(enabled, Ordering::SeqCst);
    let muted = !enabled;
    if let Some(session) = &state.session {
        session.mute(muted);
    }
    if muted && let Some(control) = &state.speech {
        // Silence current clips without disabling the rest of a turn if the user unmutes.
        control.interrupt(None);
    }
}

/// Run a persistent agent. Control requests received during inference can abort, steer or approve.
pub fn run(layout: Layout, config: Config) -> Result<()> {
    run_with_launch(layout, config, crate::agent::modes::Launch::default())
}
/// Run with process-scoped CLI restrictions, validated after provider registration.
pub fn run_with_launch(
    layout: Layout,
    config: Config,
    launch: crate::agent::modes::Launch,
) -> Result<()> {
    run_with_overlay(layout, config, launch, toml::Table::new())
}
/// [`run_with_launch`] keeping the command-line settings `overlay`, so `apply_settings` reloads
/// the saved settings with the same flags the process was launched with.
pub fn run_with_overlay(
    layout: Layout,
    config: Config,
    launch: crate::agent::modes::Launch,
    overlay: toml::Table,
) -> Result<()> {
    run_control(layout, config, false, launch, overlay, None, None)
}

/// Start plain RPC with an optional exact saved session.
/// The selected journal lease is acquired before readiness and never forks on contention.
pub fn run_with_rpc_launch(
    layout: Layout,
    config: Config,
    launch: crate::agent::modes::Launch,
    overlay: toml::Table,
    id: Option<&str>,
) -> Result<()> {
    layout.ensure_project_outside_storage()?;
    let session = id
        .map(|id| -> Result<Session> {
            anyhow::ensure!(!id.is_empty(), "startup session id cannot be empty");
            let target = Session::find_exact(&layout, id)?
                .context("exact startup session id not found in the launched project")?;
            let session = Session::open_exact(&layout, &target.path)?;
            anyhow::ensure!(
                session.id() == id,
                "startup session identity changed during open"
            );
            Ok(session)
        })
        .transpose()?
        // Desktop uses a separate, disposable connection for saved-session maintenance.
        // It must not leave an empty journal behind simply by connecting.
        .or_else(|| {
            (std::env::var("DIAL_COMPANION_SESSION").as_deref() == Ok("cleanup"))
                .then(Session::ephemeral)
        });
    run_control(layout, config, false, launch, overlay, session, None)
}

pub(crate) fn run_acp(
    layout: Layout,
    config: Config,
    launch: crate::agent::modes::Launch,
) -> Result<()> {
    run_control(layout, config, true, launch, toml::Table::new(), None, None)
}

/// One-shot engine inputs resolved by the private RPC worker at launch. The prompt, inline
/// attachments, and output schema are supplied by the client on `send`, not at launch.
#[derive(Default)]
pub struct PrintOptions {
    pub session: Option<Session>,
    pub overlay: toml::Table,
    pub launch: crate::agent::modes::Launch,
    pub add_dirs: Vec<std::path::PathBuf>,
    pub mode_flags: crate::cli::mode_flags::ModeFlags,
    /// Explicit image paths, retaining `-` here so the worker can preflight stdin image support.
    pub images: Vec<std::path::PathBuf>,
    pub review: Option<crate::cli::review::Run>,
}

/// Start the same native RPC actor with one-shot session, permissions and launch settings.
/// The engine does not start inference until the frontend submits a native `send`.
pub fn run_print_engine(layout: Layout, mut config: Config, options: PrintOptions) -> Result<()> {
    config.require_model()?;
    config.ask.enabled = false;
    if options.review.is_some() {
        config.approval = crate::config::types::Approval::Readonly;
    }
    crate::tools::integrations::mcp::prefetch(&config);
    let mut launch = options.launch;
    launch.unattended = true;
    let print = PrintEngine {
        requires_image_input: !options.images.is_empty(),
        images: options
            .images
            .into_iter()
            .filter(|path| path.as_os_str() != "-")
            .collect(),
        add_dirs: options.add_dirs,
        modes: options.mode_flags,
        review: options.review,
    };
    run_control(
        layout,
        config,
        false,
        launch,
        options.overlay,
        options.session,
        Some(print),
    )
}

struct PrintEngine {
    requires_image_input: bool,
    images: Vec<std::path::PathBuf>,
    add_dirs: Vec<std::path::PathBuf>,
    modes: crate::cli::mode_flags::ModeFlags,
    review: Option<crate::cli::review::Run>,
}

fn run_control(
    layout: Layout,
    config: Config,
    acp: bool,
    launch: crate::agent::modes::Launch,
    overlay: toml::Table,
    initial_session: Option<Session>,
    print: Option<PrintEngine>,
) -> Result<()> {
    let private_print = print.is_some();
    let max_request = if private_print {
        PRINT_REQUEST_BYTES
    } else {
        request_limit(acp)
    };
    // Native clients can sign in and select their first model over this connection.
    if acp {
        config.require_model()?;
    }
    layout.ensure_project_outside_storage()?;
    let config = if acp || private_print {
        config
    } else {
        models::desktop_default(&layout, config, &overlay, None)
    };
    let interrupt = Arc::new(AtomicBool::new(false));
    let mut writer =
        crate::output::StdoutWriter::new().context("opening nonblocking control stdout")?;
    writer.set_interrupt(interrupt.clone());
    let out = Sender::new(
        writer,
        acp.then(|| crate::acp::Adapter::new(layout.clone())),
        Envelope::default(),
    );
    let busy = Arc::new(AtomicBool::new(false));
    let prompt_queued = Arc::new(AtomicBool::new(false));
    let closing = Arc::new(AtomicBool::new(false));
    let steering = Arc::new(Mutex::new(Steering::default()));
    let (commands, rx) = mpsc::sync_channel::<Value>(8);
    let (approval_tx, approval_rx) = mpsc::channel();
    let pending_approval = Arc::new(Mutex::new(None::<String>));
    let worker_pending = pending_approval.clone();
    let host_bridge = Arc::new(host_tools::HostBridge::default());
    let worker_host = host_bridge.clone();
    let uris = Arc::new(host_uris::HostUris::default());
    let worker_uris = uris.clone();
    let fs_calls = Arc::new(client_fs::ClientFsCalls::default());
    let worker_fs = fs_calls.clone();
    let auth_state = Arc::new(auth::AuthState::default());
    let auth_dir = layout.user_dir.clone();
    let (question_tx, question_rx) = mpsc::channel();
    let pending_question = Arc::new(Mutex::new(None::<PendingQuestion>));
    let worker_questions = pending_question.clone();
    let input_disconnected = Arc::new(AtomicBool::new(false));
    let query_cache = Arc::new(Mutex::new(QueryProjection::default()));
    let worker_query_cache = query_cache.clone();
    let worker_disconnected = input_disconnected.clone();
    let (control_tx, control_rx) = mpsc::sync_channel(1);
    let live = Arc::new(Mutex::new(LiveState {
        reply_surface: if !acp && print.is_none() {
            ReplySurface::desktop()
        } else {
            ReplySurface::Other
        },
        ..LiveState::default()
    }));
    let peers = Arc::new(peers::PeerControl::default());
    let sides = Arc::new(side_control::SideControl::default());
    let worker_live = live.clone();
    let worker_out = out.clone();
    let flag = interrupt.clone();
    let wrap_up = Arc::new(AtomicBool::new(false));
    let worker_wrap_up = wrap_up.clone();
    let active = busy.clone();
    let worker_closing = closing.clone();
    let worker_prompt_queued = prompt_queued.clone();
    let admin_config = Arc::new(std::sync::RwLock::new(config.clone()));
    let admin_layout = Arc::new(std::sync::RwLock::new(layout.clone()));
    let admin = Arc::new(Admin {
        layout: admin_layout.clone(),
        config: admin_config.clone(),
        scan: Default::default(),
        overlay: overlay.clone(),
    });
    let read_jobs = read_jobs::ReadJobs::new();
    let extension_jobs = Arc::new(extensions::ExtensionJobs::default());
    let skill_jobs = Arc::new(skills::SkillJobs::default());
    let queue = steering.clone();
    let actor = actor::Actor {
        initial_session,
        max_request,
        print,
        layout,
        config,
        overlay,
        acp,
        launch,
        rx,
        approval_rx,
        question_rx,
        control_tx,
        worker_out,
        flag,
        wrap_up: worker_wrap_up,
        active,
        worker_closing,
        worker_prompt_queued,
        worker_pending,
        worker_host,
        worker_uris,
        worker_questions,
        worker_disconnected,
        worker_query_cache,
        worker_live,
        queue,
        admin_config,
        scan: admin.scan.clone(),
        admin_layout,
        worker_fs,
        peers: peers.clone(),
        sides: sides.clone(),
    };
    let worker = actor.spawn().context("start RPC actor")?;
    let (mut task_control, mut maintenance_control, mut background) = match control_rx.recv() {
        Ok(controls) => controls,
        Err(_) => {
            // The actor may fail before publishing its controls. Preserve that cause instead
            // of replacing it with a closed-channel error (and dropping its fatal event).
            return match worker.join() {
                Ok(Err(error)) => Err(error.context("RPC initialization failed")),
                Ok(Ok(())) => Err(anyhow::anyhow!("RPC actor ended before initialization")),
                Err(_) => Err(anyhow::anyhow!("RPC worker panicked during initialization")),
            };
        }
    };
    let input_rx = read_stdio(max_request)?;
    let mut saved_move: Option<(Value, thread::JoinHandle<Result<Value>>)> = None;
    let mut session_rename: Option<(Value, thread::JoinHandle<Result<Value>>)> = None;
    let mut session_bookmark: Option<(Value, thread::JoinHandle<Result<Value>>)> = None;
    let mut session_snapshot: Option<(Value, thread::JoinHandle<Result<Value>>)> = None;
    let input_result = (|| -> Result<()> {
        let mut cancelling = None::<Instant>;
        // A connection begins outside a room; publish transitions, not a spurious idle event.
        let mut collaboration_state = json!({"role":"none","joining":false});
        loop {
            if out.unavailable() || worker.is_finished() {
                break;
            }
            for job in [
                &mut saved_move,
                &mut session_rename,
                &mut session_bookmark,
                &mut session_snapshot,
            ] {
                if job.as_ref().is_some_and(|(_, job)| job.is_finished())
                    && let Some((id, job)) = job.take()
                {
                    let result = job.join().unwrap_or_else(|_| {
                        Err(coded(
                            ErrorCode::InternalError,
                            "session operation panicked",
                        ))
                    });
                    if let Ok(value) = &result
                        && let (Some(id), Some(title)) =
                            (value["session_id"].as_str(), value["title"].as_str())
                    {
                        let mut projection = query_cache.lock().unwrap_or_else(|p| p.into_inner());
                        if projection.state["session_id"].as_str() == Some(id) {
                            projection.state["title"] = json!(title);
                        }
                    }
                    out.result(&id, result);
                }
            }
            // `apply_settings` rebuilds the agent and publishes its controls before it replies.
            while let Ok((tasks, maintenance, jobs)) = control_rx.try_recv() {
                (task_control, maintenance_control, background) = (tasks, maintenance, jobs);
            }
            if !acp {
                sides.poll(&out)?;
                let mut state = crate::collab::room::status();
                let notices = state
                    .as_object_mut()
                    .and_then(|state| state.remove("notices"))
                    .unwrap_or_else(|| json!([]));
                if state != collaboration_state
                    || notices.as_array().is_some_and(|notes| !notes.is_empty())
                {
                    out.emit(json!({"event":"collaboration_state","room":state,"notices":notices}));
                    collaboration_state = state;
                }
                if collaboration::hosting::take_abort() {
                    maintenance_control.cancel();
                    interrupt.store(true, Ordering::SeqCst);
                    {
                        let mut state = live_state(&live);
                        stop_capture(&mut state);
                        stop_speech(&mut state);
                    }
                    for (job, running) in task_control.list() {
                        if running {
                            let _ = task_control.cancel(&job);
                        }
                    }
                    if let Ok(mut pending) = pending_approval.lock() {
                        *pending = None;
                    }
                    if let Ok(mut pending) = pending_question.lock() {
                        *pending = None;
                    }
                    cancelling = Some(Instant::now());
                }
                // The controller is the one turn-admission owner. Keep guest prompts queued
                // in their bounded host owner while busy, then use the ordinary actor channel.
                if busy
                    .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                    .is_ok()
                {
                    let voice = voice_stream::next_utterance(&live, &out);
                    let request = voice.or_else(|| {
                        collaboration::hosting::take_prompt().map(|text| {
                        json!({"method":"send","params":{"text":text},"_collaboration":true})
                    })
                    });
                    if let Some(request) = request {
                        prompt_queued.store(true, Ordering::SeqCst);
                        maintenance_control.note_input();
                        wrap_up.store(false, Ordering::SeqCst);
                        interrupt.store(false, Ordering::SeqCst);
                        if commands.send(request).is_err() {
                            prompt_queued.store(false, Ordering::SeqCst);
                            busy.store(false, Ordering::SeqCst);
                            break;
                        }
                    } else {
                        busy.store(false, Ordering::SeqCst);
                    }
                }
            }
            if let Some(started) = cancelling {
                if !busy.load(Ordering::SeqCst)
                    && !task_control.list().iter().any(|(_, running)| *running)
                {
                    cancelling = None;
                } else if started.elapsed() >= CLEANUP_TIMEOUT {
                    anyhow::bail!("control cancellation did not settle within 10 seconds");
                }
            }
            let wait = Duration::from_millis(50);
            let line = match input_rx.recv_timeout(wait) {
                Ok(Ok(Some(line))) => line,
                Ok(Ok(None)) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Ok(Err(e)) => return Err(e.into()),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
            };
            if out.unavailable() {
                break;
            }
            let line = match line {
                Ok(line) => line,
                Err(message) => {
                    out.protocol_error(message, false);
                    continue;
                }
            };
            if line.is_empty() {
                continue;
            }
            let wire: Value = match serde_json::from_slice(&line) {
                Ok(v) => v,
                Err(e) => {
                    out.protocol_error(&e.to_string(), true);
                    continue;
                }
            };
            let Some(mut request) = out.receive(wire)? else {
                continue;
            };
            // Only the controller may create unsolicited turns. Wire clients cannot
            // suppress their own replies by forging the internal routing markers.
            if let Some(fields) = request.as_object_mut() {
                fields.remove("_collaboration");
                fields.remove("_utterance");
                fields.remove("_heard");
                fields.remove("_voice_session");
                fields.remove("_voice_revision");
            }
            let id = request.get("id").cloned().unwrap_or(Value::Null);
            match request["method"].as_str().unwrap_or("") {
                "collaboration_status" if !acp => {
                    out.result(&id, collaboration::status(&admin.layout()));
                }
                "collaboration_leave" if !acp => {
                    out.result(&id, collaboration::leave());
                }
                "collaboration_answer" if !acp => {
                    out.result(&id, collaboration::answer(&request["params"]));
                }
                "collaboration_stop" if !acp => {
                    out.result(&id, collaboration::hosting::stop());
                }
                "collaboration_invite" if !acp => {
                    out.result(&id, collaboration::hosting::invite(&request["params"]));
                }
                "list_peers" if !acp => {
                    out.result(&id, peers.list(&request["params"]));
                }
                "send_attached_prompt" if !acp => {
                    #[derive(serde::Deserialize)]
                    #[serde(deny_unknown_fields)]
                    struct AttachedPrompt {
                        session_id: String,
                        text: String,
                    }
                    let result =
                        serde_json::from_value::<AttachedPrompt>(request["params"].clone())
                            .map_err(|error| coded(ErrorCode::InvalidParams, error))
                            .and_then(|args| {
                                crate::cli::watch::attachment::Endpoint::queue(
                                    &admin.layout(),
                                    &args.session_id,
                                    &args.text,
                                )
                                .map_err(|error| coded(ErrorCode::Refused, error))?;
                                Ok(json!({"queued":true,"session_id":args.session_id}))
                            });
                    out.result(&id, result);
                }
                "send_peer_message" if !acp => {
                    out.result(&id, peers.send(&request["params"]));
                }
                "side_thread" if !acp => {
                    out.result(&id, sides.handle(&request["params"]));
                }
                "move_saved_session" if !acp => {
                    if private_print {
                        out.result(
                            &id,
                            Err(coded(
                                ErrorCode::Refused,
                                "moving a session is unavailable in print mode",
                            )),
                        );
                        continue;
                    }
                    if saved_move.is_some() {
                        out.result(
                            &id,
                            Err(coded(
                                ErrorCode::Busy,
                                "a saved chat move is already running",
                            )),
                        );
                        continue;
                    }
                    let stable_project = {
                        let projection = query_cache.lock().unwrap_or_else(|p| p.into_inner());
                        projection.turn_running
                            || prompt_queued.load(Ordering::SeqCst)
                            || !busy.load(Ordering::SeqCst)
                    };
                    if !stable_project {
                        out.result(&id, Err(coded(ErrorCode::Busy, "session is changing")));
                        continue;
                    }
                    // Pin the source at dispatch. The relocation owner claims the exact saved
                    // journal, so a live writer (including this actor) still blocks that move.
                    // Copying the journal off the controller keeps abort and input usable.
                    let layout = admin.layout();
                    let params = request["params"].clone();
                    match thread::Builder::new()
                        .name("rpc-saved-move".into())
                        .spawn(move || maintenance::move_saved_session(&layout, &params))
                    {
                        Ok(job) => saved_move = Some((id, job)),
                        Err(error) => out.result(&id, Err(coded(ErrorCode::Failed, error))),
                    }
                }
                method @ ("list_schedules" | "schedule_status" | "schedule_log") if !acp => {
                    let layout = admin.layout();
                    let read = match method {
                        "schedule_log" => maintenance::schedule_log,
                        "schedule_status" => maintenance::schedule_status,
                        _ => maintenance::schedule_list,
                    };
                    let (params, reply, answer_id) =
                        (request["params"].clone(), out.clone(), id.clone());
                    if let Err(error) = read_jobs.spawn(
                        read_jobs::ReadLane::General,
                        move |_| read(&layout, &params),
                        move |result| reply.result(&answer_id, result),
                    ) {
                        out.result(&id, Err(error));
                    }
                }
                "compute_status" if !acp => {
                    let result = (|| -> Result<Value> {
                        check_keys(&request["params"], &[], "compute_status")?;
                        let user = admin.layout().user_dir;
                        Ok(
                            json!({"busy":crate::learn::compute_controls::lease_busy(&user)?,
                            "background_paused":crate::learn::compute::paused(&user)}),
                        )
                    })();
                    out.result(&id, result);
                }
                "state" | "messages" | "messages_page" | "list_dirs" => {
                    let result = (|| -> Result<Value> {
                        let projection = query_cache.lock().unwrap_or_else(|p| p.into_inner());
                        match request["method"].as_str().unwrap_or("") {
                            "state" => {
                                let mut state =
                                    state_reply(&projection, busy.load(Ordering::SeqCst))?;
                                let output = out.mapping()?;
                                state["live"] = output.envelope.live.snapshot(
                                    output.envelope.session_id.as_deref(),
                                    output.envelope.seq,
                                );
                                Ok(state)
                            }
                            "messages" => Ok(json!({"messages":projection.messages.clone()})),
                            "list_dirs" => Ok(projection.state["workspace"].clone()),
                            _ => messages_page(
                                projection
                                    .messages
                                    .as_array()
                                    .context("RPC message snapshot is unavailable")?,
                                &request["params"],
                            )
                            .map_err(|error| {
                                match error.downcast_ref::<RequestError>() {
                                    Some(_) => error,
                                    None => coded(ErrorCode::InvalidParams, error),
                                }
                            }),
                        }
                    })();
                    out.result(&id, result);
                }
                "get_modes" if !acp => {
                    let result = {
                        let projection = query_cache.lock().unwrap_or_else(|p| p.into_inner());
                        modes_reply(&projection)
                    };
                    out.result(&id, result);
                }
                "goal" if !acp && workflows::is_goal_get(&request["params"]) => {
                    let result = {
                        let projection = query_cache.lock().unwrap_or_else(|p| p.into_inner());
                        goal_get_reply(&projection)
                    };
                    out.result(&id, result);
                }
                "evidence" if !acp && diagnostics::is_cached_action(&request["params"]) => {
                    let result = {
                        let projection = query_cache.lock().unwrap_or_else(|p| p.into_inner());
                        diagnostics::cached(&projection.evidence, &request["params"])
                    };
                    out.result(&id, result);
                }
                "abort" => {
                    if !acp && let Some(result) = collaboration::abort() {
                        out.result(&id, result);
                        continue;
                    }
                    maintenance_control.cancel();
                    interrupt.store(true, Ordering::SeqCst);
                    {
                        let mut state = live_state(&live);
                        stop_capture(&mut state);
                        stop_speech(&mut state);
                    }
                    for (job, running) in task_control.list() {
                        if running {
                            let _ = task_control.cancel(&job);
                        }
                    }
                    if let Ok(mut pending) = pending_approval.lock() {
                        *pending = None;
                    }
                    if let Ok(mut pending) = pending_question.lock() {
                        *pending = None;
                    }
                    if acp
                        && busy
                            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                            .is_ok()
                        && commands
                            .send(json!({"id":null,"method":"_cancel","params":{"_acp":true}}))
                            .is_err()
                    {
                        break;
                    }
                    cancelling = Some(Instant::now());
                    out.result(&id, Ok(json!({"requested":true})));
                }
                "wrap_up_thinking" => {
                    let active = busy.load(Ordering::SeqCst);
                    if active {
                        wrap_up.store(true, Ordering::SeqCst);
                    }
                    out.result(&id, Ok(json!({"accepted": active})));
                }
                "steer" => {
                    if !acp && let Some(result) = collaboration::prompt("send", &request["params"])
                    {
                        out.result(&id, result);
                        continue;
                    }
                    let result = (|| -> Result<Value> {
                        let text = request["params"]["text"].as_str().ok_or_else(|| {
                            coded(ErrorCode::InvalidParams, "steer requires params.text")
                        })?;
                        let mut q = steering
                            .lock()
                            .map_err(|_| anyhow::anyhow!("steering unavailable"))?;
                        q.enqueue(text, request["params"]["session_id"].as_str())?;
                        maintenance_control.note_input();
                        Ok(json!({"queued":true}))
                    })();
                    out.result(&id, result);
                }
                "question_presented" => {
                    let result = (|| -> Result<Value> {
                        anyhow::ensure!(!acp, "ACP custom question input is not negotiated");
                        let correlation: crate::agent::workflow::questions::Correlation =
                            serde_json::from_value(request["params"].clone())
                                .map_err(|error| coded(ErrorCode::InvalidParams, error))?;
                        let mut pending = pending_question
                            .lock()
                            .map_err(|_| anyhow::anyhow!("question owner unavailable"))?;
                        let question = pending.as_mut().ok_or_else(|| {
                            coded(ErrorCode::NotPending, "no question is currently pending")
                        })?;
                        if !correlation.matches(&question.request) {
                            return Err(coded(
                                ErrorCode::NotPending,
                                "question id, generation or session does not match the pending question",
                            ));
                        }
                        if question.presented {
                            return Err(coded(
                                ErrorCode::NotPending,
                                "question presentation was already acknowledged",
                            ));
                        }
                        question.deadline = if question.request.timeout_seconds == 0 {
                            None
                        } else {
                            Some(Instant::now().checked_add(Duration::from_secs(question.request.timeout_seconds)).context("configured ask timeout cannot be represented by the presentation clock")?)
                        };
                        question.presented = true;
                        Ok(json!({"presented":true}))
                    })();
                    out.result(&id, result);
                }
                "question_answer" => {
                    let result = (|| -> Result<Value> {
                        anyhow::ensure!(!acp, "ACP custom question input is not negotiated");
                        let submission: crate::agent::workflow::questions::Submission =
                            serde_json::from_value(request["params"].clone())
                                .map_err(|error| coded(ErrorCode::InvalidParams, error))?;
                        let correlation = submission.correlation();
                        let question = {
                            let pending = pending_question
                                .lock()
                                .map_err(|_| anyhow::anyhow!("question owner unavailable"))?;
                            let question = pending.as_ref().ok_or_else(|| {
                                coded(ErrorCode::NotPending, "no question is currently pending")
                            })?;
                            if !correlation.matches(&question.request) {
                                return Err(coded(
                                    ErrorCode::NotPending,
                                    "question id, generation or session does not match the pending question",
                                ));
                            }
                            if !question.presented {
                                return Err(coded(
                                    ErrorCode::NotPending,
                                    "acknowledge actual question presentation before answering",
                                ));
                            }
                            if question
                                .deadline
                                .is_some_and(|deadline| Instant::now() >= deadline)
                            {
                                return Err(coded(
                                    ErrorCode::NotPending,
                                    "question presentation deadline expired",
                                ));
                            }
                            question.clone()
                        };
                        let outcome = if question.draft_review {
                            submission.draft_review_outcome()
                        } else {
                            submission.outcome(&question.request, &admin.layout().project_root)
                        }
                        .map_err(|error| coded(ErrorCode::InvalidParams, error))?;
                        let mut pending = pending_question
                            .lock()
                            .map_err(|_| anyhow::anyhow!("question owner unavailable"))?;
                        let current = pending.as_ref().ok_or_else(|| {
                            coded(ErrorCode::NotPending, "question is no longer pending")
                        })?;
                        if !correlation.matches(&current.request) {
                            return Err(coded(
                                ErrorCode::NotPending,
                                "stale or replayed question answer",
                            ));
                        }
                        if current
                            .deadline
                            .is_some_and(|deadline| Instant::now() >= deadline)
                        {
                            return Err(coded(
                                ErrorCode::NotPending,
                                "question presentation deadline expired",
                            ));
                        }
                        question_tx.send((question.request.question_id, outcome))?;
                        *pending = None;
                        maintenance_control.note_input();
                        Ok(json!({"received":true}))
                    })();
                    out.result(&id, result);
                }
                "approve" => {
                    let result = (|| -> Result<Value> {
                        let approval_id =
                            request["params"]["approval_id"].as_str().ok_or_else(|| {
                                coded(ErrorCode::InvalidParams, "approval_id required")
                            })?;
                        let decision = match request["params"]["decision"].as_str() {
                            Some("allow") => Decision::Allow,
                            Some("always") => Decision::AllowAlways,
                            Some("project") => Decision::AllowProject,
                            Some("deny") => Decision::Deny,
                            _ => {
                                return Err(coded(
                                    ErrorCode::InvalidParams,
                                    "decision must be allow, always, project or deny",
                                ));
                            }
                        };
                        let mut pending = pending_approval
                            .lock()
                            .map_err(|_| anyhow::anyhow!("approval unavailable"))?;
                        if pending.as_deref() != Some(approval_id) {
                            return Err(coded(
                                ErrorCode::NotPending,
                                "approval id is not currently pending",
                            ));
                        }
                        *pending = None;
                        approval_tx.send((approval_id.to_owned(), decision))?;
                        Ok(json!({"received":true}))
                    })();
                    out.result(&id, result);
                }
                method @ ("auth_providers" | "login" | "auth_code" | "auth_cancel"
                | "remove_api_key" | "logout") => {
                    auth::setup_request(
                        &auth_state,
                        &out,
                        &auth_dir,
                        || admin.saved_config(),
                        method,
                        &id,
                        &request["params"],
                    );
                }
                "auth_accounts" => {
                    let result = (|| -> Result<Value> {
                        auth::ensure_v2(&out)?;
                        auth::accounts(&auth_state, &auth_dir, &request["params"])
                    })();
                    out.result(&id, result);
                }
                "usage" if !acp => {
                    // Each signed-in provider is asked over the network; answer off the
                    // controller so other requests keep flowing. The connection's cancel token
                    // reaches the fetch, and its answer is dropped if the connection ends first.
                    let (reply, answer_id, dir) = (out.clone(), id.clone(), auth_dir.clone());
                    if let Err(error) = read_jobs.spawn(
                        read_jobs::ReadLane::General,
                        move |cancel| {
                            let outcomes = crate::llm::usage_report::fetch_all(&dir, &cancel);
                            Ok(crate::llm::usage_report::outcomes_json(&outcomes))
                        },
                        move |result| reply.result(&answer_id, result),
                    ) {
                        out.result(&id, Err(error));
                    }
                }
                "share_session" if !acp => {
                    let (admin, reply, answer_id, params) = (
                        admin.clone(),
                        out.clone(),
                        id.clone(),
                        request["params"].clone(),
                    );
                    if let Err(error) = read_jobs.spawn(
                        read_jobs::ReadLane::General,
                        move |_| {
                            let layout = admin.layout();
                            let config = admin.saved_config()?;
                            integrations::share_session(&layout, &config, &params)
                        },
                        move |result| reply.result(&answer_id, result),
                    ) {
                        out.result(&id, Err(error));
                    }
                }
                "_fs_result" if acp => {
                    // Relayed by the ACP adapter from the client's response to an `fs/*` request;
                    // a stale or unknown call is dropped, since it has no response slot.
                    let params = &request["params"];
                    if let (Some(call_id), Some(output)) =
                        (params["call_id"].as_str(), params["output"].as_str())
                    {
                        let is_error = params["is_error"].as_bool().unwrap_or(true);
                        let _ = fs_calls.complete(call_id, output.to_owned(), is_error);
                    }
                }
                "host_uri_result" => {
                    let result = (|| -> Result<Value> {
                        let call_id = request["params"]["call_id"]
                            .as_str()
                            .context("call_id required")?;
                        let output = request["params"]["output"]
                            .as_str()
                            .context("output must be a string")?;
                        let is_error = request["params"]["is_error"].as_bool().unwrap_or(false);
                        uris.complete(call_id, output.to_owned(), is_error)?;
                        Ok(json!({"received":true}))
                    })();
                    out.result(&id, result);
                }
                "host_tool_result" => {
                    let result = (|| -> Result<Value> {
                        let (call_id, answer) = host_tools::parse_result(&request["params"])
                            .map_err(|error| {
                                coded(ErrorCode::InvalidParams, format!("{error:#}"))
                            })?;
                        host_bridge.answer(call_id, answer)?;
                        Ok(json!({"received":true}))
                    })();
                    out.result(&id, result);
                }
                "hello" => {
                    let result = (|| -> Result<Value> {
                        let hello = Hello::parse(&request["params"], acp)?;
                        out.negotiate(&hello)?;
                        Ok(hello.reply())
                    })();
                    out.result(&id, result);
                }
                "shutdown" => {
                    maintenance_control.cancel();
                    interrupt.store(true, Ordering::SeqCst);
                    if let Ok(mut pending) = pending_question.lock() {
                        *pending = None;
                    }
                    out.result(&id, Ok(json!({"closing":true})));
                    break;
                }
                "task_cancel" => {
                    let result = (|| -> Result<Value> {
                        let task_id = request["params"]["id"]
                            .as_str()
                            .context("task id required")?;
                        let result = task_control.cancel(task_id)?;
                        if let Ok(mut pending) = pending_question.lock()
                            && pending.as_ref().is_some_and(|question| {
                                question.request.owner_task_id.as_deref() == Some(task_id)
                            })
                        {
                            *pending = None;
                        }
                        Ok(result)
                    })();
                    out.result(&id, result);
                }
                "task_message" => {
                    let result = (|| -> Result<Value> {
                        let job = request["params"]["id"]
                            .as_str()
                            .context("task id required")?;
                        let text = request["params"]["text"]
                            .as_str()
                            .context("text required")?;
                        task_control.send(job, text)
                    })();
                    out.result(&id, result);
                }
                "task_configure" => {
                    #[derive(serde::Deserialize)]
                    #[serde(deny_unknown_fields)]
                    struct Update {
                        id: String,
                        axis: String,
                        value: String,
                    }
                    let result = (|| -> Result<Value> {
                        let update: Update = serde_json::from_value(request["params"].clone())?;
                        if update.axis == "model" {
                            task_control.configure(&update.id, Some(&update.value), None)
                        } else if update.axis == "thinking" {
                            task_control.configure(&update.id, None, Some(&update.value))
                        } else {
                            anyhow::bail!("worker setting must be model or thinking")
                        }
                    })();
                    out.result(&id, result);
                }
                "live_start" => {
                    let result = (|| -> Result<Value> {
                        anyhow::ensure!(!acp, "live voice is not available over ACP");
                        let params = &request["params"];
                        let wake_word = match params.get("wake_word") {
                            None => false,
                            Some(flag) => flag.as_bool().ok_or_else(|| {
                                coded(
                                    ErrorCode::InvalidParams,
                                    "live_start wake_word must be a boolean",
                                )
                            })?,
                        };
                        let listen = params["listen"] == true;
                        if wake_word && !listen {
                            return Err(coded(
                                ErrorCode::InvalidParams,
                                "wake_word requires listen: true",
                            ));
                        }
                        if wake_word {
                            identity_context::parse(params)
                                .map_err(|error| coded(ErrorCode::InvalidParams, error))?;
                        }
                        let wake_chats = match params.get("wake_chats") {
                            None => vec![],
                            Some(value) if wake_word => voice_stream::WakeChat::parse(value)?,
                            Some(_) => {
                                return Err(coded(
                                    ErrorCode::InvalidParams,
                                    "wake_chats requires wake_word",
                                ));
                            }
                        };
                        // Voice settings can be saved in a different Desktop tab/engine.
                        let voice_env = crate::voice::VoiceEnv::from_config(&admin.saved_config()?);
                        let mut session = crate::voice::live::start(
                            &voice_env,
                            params["voice"].as_str(),
                            params["instructions"].as_str(),
                        )?;
                        if wake_word {
                            session.require_local_standby().map_err(|error| {
                                coded(
                                    ErrorCode::Refused,
                                    format!("wake-word standby unavailable: {error:#}"),
                                )
                            })?;
                        }
                        anyhow::ensure!(
                            !listen || session.can_listen(),
                            "speech recognition is disabled (set voice.stt.enabled = true)"
                        );
                        let mut state = live_state(&live);
                        if state.reply_surface.speaker_toggle() {
                            if let Some(muted) = request["params"]["muted"].as_bool() {
                                set_spoken_replies(&mut state, !muted);
                            }
                            session.mute(!state.spoken_replies.load(Ordering::SeqCst));
                        } else if let Some(muted) = request["params"]["muted"].as_bool() {
                            session.mute(muted);
                        }
                        let mut info =
                            json!({"live":true,"voice":session.voice(),"muted":session.is_muted()});
                        stop_capture(&mut state);
                        if state.reply_surface.speaker_toggle() && state.session.is_none() {
                            // Opening the microphone must not cut off a speaker-only reply.
                            voice_stream::end_listening(&mut state, &out, "restarted");
                        } else {
                            voice_stream::end_live(&mut state, &out, "restarted");
                        }
                        state.session = Some(session);
                        state.last_progress = None;
                        state.listening = listen;
                        state.mic_closed = false;
                        state.listen_params = voice_stream::listen_params(&request["params"]);
                        state.wake_word = wake_word.then(voice_stream::WakeWord::default);
                        state.wake_chats = wake_chats;
                        if wake_word {
                            // The wake gate uses the active name and strips the lead-in. The
                            // request body must not be interpreted as a second address.
                            state.listen_params["resolve_voice_identity"] = json!(false);
                        }
                        info["listening"] =
                            json!(voice_stream::open_mic(&live, &mut state, &out, &busy)?);
                        Ok(info)
                    })();
                    out.result(&id, result);
                }
                "live_screen_change" if !acp => {
                    let (admin, reply, answer_id, params) = (
                        admin.clone(),
                        out.clone(),
                        id.clone(),
                        request["params"].clone(),
                    );
                    if let Err(error) = read_jobs.spawn(
                        read_jobs::ReadLane::ScreenChange,
                        move |cancel| {
                            live_screen_change::compare(&admin.saved_config()?, &params, cancel)
                        },
                        move |result| reply.result(&answer_id, result),
                    ) {
                        out.result(&id, Err(error));
                    }
                }
                "live_images" if !acp => {
                    let result = stage_live_images(&mut live_state(&live), &request["params"]);
                    out.result(&id, result);
                }
                "live_identity" if !acp => {
                    let result = (|| -> Result<Value> {
                        let params = &request["params"];
                        if !params.as_object().is_some_and(|fields| {
                            !fields.is_empty()
                                && fields.keys().all(|key| {
                                    matches!(key.as_str(), "identity_context" | "wake_chats")
                                })
                        }) {
                            return Err(coded(
                                ErrorCode::InvalidParams,
                                "expected identity_context or wake_chats",
                            ));
                        }
                        let identity = params.get("identity_context");
                        let wake_chats = params
                            .get("wake_chats")
                            .map(voice_stream::WakeChat::parse)
                            .transpose()?;
                        identity_context::parse(params)
                            .map_err(|error| coded(ErrorCode::InvalidParams, error))?;
                        let mut state = live_state(&live);
                        let updated = state.session.is_some() && state.listening;
                        if updated {
                            // Only queued/future utterances see this change; admission snapshots
                            // listen_params and does not touch the recorder or running turn.
                            let identity_changed = identity.is_some_and(|identity| {
                                state.listen_params["identity_context"] != *identity
                            });
                            if identity_changed {
                                state.bookmark = None;
                            }
                            let changed = wake_chats.is_some() || identity_changed;
                            if let Some(chats) = wake_chats {
                                state.wake_chats = chats;
                            }
                            if changed && let Some(wake) = &mut state.wake_word {
                                wake.reset(&out);
                            }
                            if let Some(identity) = identity {
                                state.listen_params["identity_context"] = identity.clone();
                            }
                        }
                        Ok(json!({"updated":updated}))
                    })();
                    out.result(&id, result);
                }
                "live_send_held" => {
                    let state = live_state(&live);
                    let token = request["params"]["token"].as_str().unwrap_or_default();
                    let result = if !acp
                        && state.wake_word.is_none()
                        && !state.mic_closed
                        && !crate::computer::replay::capture_paused()
                        && state.mic.as_ref().is_some_and(|mic| mic.send_held(token))
                    {
                        Ok(json!({"requested":true}))
                    } else {
                        Err(coded(ErrorCode::Refused, "No matching held speech"))
                    };
                    drop(state);
                    out.result(&id, result);
                }
                "live_mute" => {
                    let result = (|| -> Result<Value> {
                        anyhow::ensure!(!acp, "live voice is not available over ACP");
                        let params = &request["params"];
                        let (muted, microphone) =
                            (params["muted"].as_bool(), params["microphone"].as_bool());
                        anyhow::ensure!(
                            muted.is_some() || microphone.is_some(),
                            "live_mute requires params.muted or params.microphone"
                        );
                        let mut state = live_state(&live);
                        if state.session.is_none()
                            && state.reply_surface.speaker_toggle()
                            && let (Some(muted), None) = (muted, microphone)
                        {
                            set_spoken_replies(&mut state, !muted);
                            return Ok(json!({"muted":muted,"listening":false}));
                        }
                        let refresh_speaker =
                            muted == Some(false) && state.reply_surface.speaker_toggle();
                        let reopen_mic = microphone == Some(true) && state.mic.is_none();
                        if reopen_mic && state.capture.is_some() && state.wake_word.is_some() {
                            return Err(coded(
                                ErrorCode::Refused,
                                "push-to-talk is still recording",
                            ));
                        }
                        let refresh_recognizer = reopen_mic;
                        if (refresh_speaker || refresh_recognizer)
                            && let Some(session) = &mut state.session
                        {
                            let saved = crate::voice::VoiceEnv::from_config(&admin.saved_config()?);
                            if refresh_speaker {
                                session.update_speaker(&saved)?;
                            }
                            if refresh_recognizer {
                                session.update_recognizer(&saved)?;
                            }
                        }
                        let session = state
                            .session
                            .clone()
                            .context("no live voice session is active")?;
                        // `muted` silences replies; the microphone keeps listening, since there
                        // is no playback for it to hear.
                        if let Some(muted) = muted {
                            if state.reply_surface.speaker_toggle() {
                                set_spoken_replies(&mut state, !muted);
                            } else {
                                session.mute(muted);
                                if muted {
                                    stop_capture(&mut state);
                                    stop_speech(&mut state);
                                }
                            }
                        }
                        // `microphone: false` closes the session microphone; what it already
                        // heard is still transcribed and stays queued.
                        if let Some(open) = microphone {
                            state.mic_closed = !open;
                        }
                        let listening = if state.mic_closed {
                            stop_capture(&mut state);
                            voice_stream::close_mic(&mut state, &out, "muted");
                            false
                        } else {
                            voice_stream::open_mic(&live, &mut state, &out, &busy)?
                        };
                        Ok(json!({"muted":session.is_muted(),"listening":listening}))
                    })();
                    out.result(&id, result);
                }
                "live_stop" => {
                    let mut state = live_state(&live);
                    stop_capture(&mut state);
                    // Standby handoffs await a physical release, not just a stop flag.
                    // Join outside LiveState: listener callbacks also take this lock.
                    let mic =
                        if state.wake_word.is_some() || crate::computer::replay::capture_paused() {
                            state.mic.take()
                        } else {
                            None
                        };
                    if mic.is_some() {
                        out.emit(
                            json!({"event":"live_listening","listening":false,"reason":"stopped"}),
                        );
                    }
                    if state.reply_surface.speaker_toggle()
                        && request["params"]["keep_playback"] == true
                    {
                        voice_stream::end_listening(&mut state, &out, "stopped");
                    } else {
                        voice_stream::end_live(&mut state, &out, "stopped");
                    }
                    let stopped = state.session.take().is_some();
                    state.wake_word = None;
                    state.listening = false;
                    state.pending_images.clear();
                    state.accepted_image_ids.clear();
                    drop(state);
                    let capture_released = mic.is_some_and(voice_stream::Mic::cancel_and_wait);
                    out.result(
                        &id,
                        Ok(json!({"live":false,"stopped":stopped,
                        "capture_released":capture_released})),
                    );
                }
                "live_speak" => {
                    let result = (|| -> Result<Value> {
                        anyhow::ensure!(!acp, "live voice is not available over ACP");
                        let text = request["params"]["text"].as_str().unwrap_or_default();
                        let mut state = live_state(&live);
                        stop_speech(&mut state);
                        if text.trim().is_empty() {
                            return Ok(json!({"speaking":false}));
                        }
                        anyhow::ensure!(
                            state.capture.is_none(),
                            "cannot play speech while the microphone is recording"
                        );
                        // Asked for explicitly, so it is read even while replies are muted.
                        let voice = state.session.as_ref().and_then(|s| s.voice_override());
                        let voice_env = crate::voice::VoiceEnv::from_config(&admin.saved_config()?);
                        let session = crate::voice::live::start(&voice_env, voice, None)?;
                        let control = Arc::new(voice_stream::Control::default());
                        let cancel = control.attempt();
                        state.speech = Some(control.clone());
                        let audio = state.audio.clone();
                        drop(state);
                        let text = text.to_owned();
                        let out = out.clone();
                        let speech_request = id.clone();
                        let live = live.clone();
                        thread::spawn(move || {
                            let _audio = live_state(&audio);
                            voice_stream::read_aloud(
                                &live,
                                &control,
                                &session,
                                &text,
                                &cancel,
                                |mut event| {
                                    event["speech_request_id"] = speech_request.clone();
                                    out.emit(event);
                                },
                            );
                        });
                        Ok(json!({"speaking":true}))
                    })();
                    out.result(&id, result);
                }
                "skill_action" if !acp => {
                    let result = admin.saved_config().and_then(|config| {
                        skills::start(
                            &skill_jobs,
                            &out,
                            &admin.layout(),
                            config.skills.registries.clone(),
                            &id,
                            &request["params"],
                        )
                    });
                    if let Err(error) = result {
                        out.result(&id, Err(error));
                    }
                }
                "extension_action" if !acp => {
                    let result = admin.saved_config().and_then(|config| {
                        extensions::start(
                            &extension_jobs,
                            &out,
                            &admin.layout(),
                            config,
                            &id,
                            &request["params"],
                        )
                    });
                    if let Err(error) = result {
                        out.result(&id, Err(error));
                    }
                }
                "mcp_login" if !acp => {
                    auth::setup_request(
                        &auth_state,
                        &out,
                        &auth_dir,
                        || admin.saved_config(),
                        "mcp_login",
                        &id,
                        &request["params"],
                    );
                }
                "mcp_logout" if !acp => {
                    let result = auth::ensure_v2(&out).and_then(|()| {
                        auth::mcp_logout(&auth_state, &auth_dir, &request["params"])
                    });
                    out.result(&id, result);
                }
                "benchmark" if !acp => {
                    let params = &request["params"];
                    let action = params
                        .get("action")
                        .and_then(Value::as_str)
                        .unwrap_or("open");
                    let valid = params.is_null()
                        || params.as_object().is_some_and(|p| {
                            p.keys().all(|key| key == "action")
                                && p.get("action").is_none_or(Value::is_string)
                        });
                    let result = if !valid || !matches!(action, "open" | "status" | "stop") {
                        Err(coded(
                            ErrorCode::InvalidParams,
                            "benchmark requires action open, status or stop",
                        ))
                    } else if busy.load(Ordering::SeqCst) && action == "open" {
                        Err(coded(
                            ErrorCode::Busy,
                            "wait for the current turn before opening benchmarks",
                        ))
                    } else {
                        crate::benchmark::dashboard::handle(&admin.layout().project_root, action)
                            .map_err(|error| coded(ErrorCode::Failed, error))
                    };
                    out.result(&id, result);
                }
                "changelog" if !acp => out.result(&id, changelog_result(&request["params"])),
                "rename_session" if !acp => {
                    if private_print {
                        out.result(
                            &id,
                            Err(coded(
                                ErrorCode::Refused,
                                "session rename is unavailable in print mode",
                            )),
                        );
                        continue;
                    }
                    if session_rename.is_some() {
                        out.result(
                            &id,
                            Err(coded(ErrorCode::Busy, "a chat rename is already running")),
                        );
                        continue;
                    }
                    let params = match sessions::RenameParams::parse(&request["params"]) {
                        Ok(params) => params,
                        Err(error) => {
                            out.result(&id, Err(error));
                            continue;
                        }
                    };
                    let live = {
                        let projection = query_cache.lock().unwrap_or_else(|p| p.into_inner());
                        if !projection.turn_running
                            && !prompt_queued.load(Ordering::SeqCst)
                            && busy.load(Ordering::SeqCst)
                        {
                            out.result(&id, Err(coded(ErrorCode::Busy, "session is changing")));
                            continue;
                        }
                        (projection.state["session_id"].as_str() == Some(&params.session_id))
                            .then(|| projection.title.clone())
                    };
                    let layout = admin.layout();
                    match thread::Builder::new()
                        .name("rpc-session-rename".into())
                        .spawn(move || match live {
                            Some(Some(writer)) => params.rename_live(&writer),
                            Some(None) => {
                                Err(coded(ErrorCode::Busy, "session writer is unavailable"))
                            }
                            None => params.rename_saved(&layout),
                        }) {
                        Ok(job) => session_rename = Some((id, job)),
                        Err(error) => out.result(&id, Err(coded(ErrorCode::Failed, error))),
                    }
                }
                "export" | "pack_session" | "label_session" if !acp && !private_print => {
                    let method = request["method"].as_str().unwrap_or_default();
                    let job_slot = if method == "label_session" {
                        &mut session_bookmark
                    } else {
                        &mut session_snapshot
                    };
                    if job_slot.is_some() {
                        out.result(
                            &id,
                            Err(coded(
                                ErrorCode::Busy,
                                "another operation of this kind is already running",
                            )),
                        );
                        continue;
                    }
                    let params = &request["params"];
                    let target = match params.get("session_id") {
                        Some(Value::String(target)) if !target.is_empty() => Some(target.as_str()),
                        None => None,
                        Some(Value::Null) if method == "pack_session" => None,
                        _ => {
                            out.result(
                                &id,
                                Err(coded(
                                    ErrorCode::InvalidParams,
                                    "session_id must be a nonempty string",
                                )),
                            );
                            continue;
                        }
                    };
                    let live = (|| {
                        let projection = query_cache.lock().unwrap_or_else(|p| p.into_inner());
                        if !projection.turn_running
                            && !prompt_queued.load(Ordering::SeqCst)
                            && busy.load(Ordering::SeqCst)
                        {
                            return Err(coded(ErrorCode::Busy, "session is changing"));
                        }
                        let session_id = projection.state["session_id"]
                            .as_str()
                            .ok_or_else(|| coded(ErrorCode::Busy, "session is not ready"))?;
                        if target.is_some_and(|target| target != session_id) {
                            return Err(coded(
                                ErrorCode::Conflict,
                                "the requested session is no longer active",
                            ));
                        }
                        let lease = projection.title.clone().ok_or_else(|| {
                            coded(
                                ErrorCode::Refused,
                                "this operation requires a locally owned journal",
                            )
                        })?;
                        Ok((lease, session_id.to_owned()))
                    })();
                    let (lease, session_id) = match live {
                        Ok(live) => live,
                        Err(error) => {
                            out.result(&id, Err(error));
                            continue;
                        }
                    };
                    let layout = admin.layout();
                    let method = method.to_owned();
                    let params = params.clone();
                    match thread::Builder::new()
                        .name(format!("rpc-{method}"))
                        .spawn(move || match method.as_str() {
                            "pack_session" => maintenance::pack_live(&layout, &lease, &params),
                            "label_session" => {
                                maintenance::label_live(&lease, &session_id, &params)
                            }
                            _ => transcript_export::Request::parse(&session_id, &params)?
                                .snapshot(&layout, lease.snapshot()?),
                        }) {
                        Ok(job) => *job_slot = Some((id, job)),
                        Err(error) => out.result(&id, Err(coded(ErrorCode::Failed, error))),
                    }
                }
                // A check reads installed runtimes and may probe the network for minutes. It runs
                // beside the agent in its own bounded lane, so it takes neither the busy slot nor a
                // read slot. Review and apply still run on the actor, which owns the reviewed
                // plan's ordering.
                "runtime_update" if !acp && request["params"]["action"] == "check" => {
                    let (admin, reply, answer_id, params) = (
                        admin.clone(),
                        out.clone(),
                        id.clone(),
                        request["params"].clone(),
                    );
                    if let Err(error) = read_jobs.spawn_runtime_check(
                        move |cancel| admin.runtime_check(&params, &cancel),
                        move |result| reply.result(&answer_id, result),
                    ) {
                        out.result(&id, Err(error));
                    }
                }
                "verify_model_role" if !acp => {
                    let (admin, reply, answer_id, params) = (
                        admin.clone(),
                        out.clone(),
                        id.clone(),
                        request["params"].clone(),
                    );
                    let (_, current) =
                        Admin::current(&query_cache.lock().unwrap_or_else(|p| p.into_inner()));
                    if let Err(error) = read_jobs.spawn(
                        read_jobs::ReadLane::ModelVerification,
                        move |cancel| admin.verify_model_role(&params, current, cancel),
                        move |result| reply.result(&answer_id, result),
                    ) {
                        out.result(&id, Err(error));
                    }
                }
                "list_jobs"
                | "stop_job"
                | "persistent_job_log"
                | "stop_persistent_job"
                | "list_sessions"
                | "resolve_session"
                | "delete_session"
                | "pin_session"
                | "list_models"
                | "set_role_model"
                | "image_settings"
                | "delete_local_model"
                | "settings_schema"
                | "get_settings"
                | "get_default_thinking"
                | "set_default_thinking"
                | "set_setting"
                | "set_settings"
                | "reset_setting"
                | "list_extensions"
                | "list_mcp_servers"
                | "get_schema"
                | "list_checks"
                | "add_check"
                | "remove_check"
                | "list_skills"
                | "search_sessions"
                | "session_messages"
                | "code_history"
                | "stats"
                | "knowledge_report"
                | "project_understanding"
                | "project_experience"
                | "doctor"
                | "list_hooks"
                | "ssh_hosts"
                | "list_worktrees"
                | "list_changes"
                | "commit_preview"
                | "import_candidates"
                | "import_session"
                | "computer_status"
                | "replay_status"
                | "replay_save"
                | "read_image_artifact"
                | "get_available_commands"
                | "platform_capabilities"
                | "training_status"
                    if !acp =>
                {
                    let method = request["method"].as_str().unwrap_or_default().to_owned();
                    if method == "persistent_job_log" {
                        let layout = admin.layout();
                        let (params, reply, answer_id) =
                            (request["params"].clone(), out.clone(), id.clone());
                        if let Err(error) = read_jobs.spawn(
                            read_jobs::ReadLane::General,
                            move |_| jobs::persistent("persistent_job_log", &params, &layout),
                            move |result| reply.result(&answer_id, result),
                        ) {
                            out.result(&id, Err(error));
                        }
                        continue;
                    }
                    if method == "stop_persistent_job" {
                        out.result(
                            &id,
                            jobs::persistent(&method, &request["params"], &admin.layout()),
                        );
                        continue;
                    }
                    if matches!(method.as_str(), "list_jobs" | "stop_job") {
                        out.result(
                            &id,
                            jobs::handle(
                                background.as_ref(),
                                &method,
                                &request["params"],
                                &admin.layout(),
                            ),
                        );
                        continue;
                    }
                    let current =
                        Admin::current(&query_cache.lock().unwrap_or_else(|p| p.into_inner()));
                    if let Some(lane) = Admin::read_lane(&method, &request["params"]) {
                        let (admin, reply, answer_id, params) = (
                            admin.clone(),
                            out.clone(),
                            id.clone(),
                            request["params"].clone(),
                        );
                        if let Err(error) = read_jobs.spawn(
                            lane,
                            move |_| admin.handle(&method, &params, current),
                            move |result| reply.result(&answer_id, result),
                        ) {
                            out.result(&id, Err(error));
                        }
                    } else {
                        out.result(&id, admin.handle(&method, &request["params"], current));
                    }
                }
                _ => {
                    // An unknown method is refused here, before it takes the busy slot: queued
                    // behind the agent it would make `state` report busy and refuse the next
                    // request. ACP methods are translated and checked in `acp.rs` first.
                    if !acp && !known_method(request["method"].as_str().unwrap_or("")) {
                        out.result(&id, Err(unknown_method()));
                        continue;
                    }
                    if acp
                        && request["method"] == "close_session"
                        && request["params"]["_active"] == true
                        && busy.load(Ordering::SeqCst)
                    {
                        if closing.swap(true, Ordering::SeqCst) {
                            out.result(
                                &id,
                                Err(coded(ErrorCode::Busy, "session is already closing")),
                            );
                            continue;
                        }
                        interrupt.store(true, Ordering::SeqCst);
                        maintenance_control.cancel();
                        for (job, running) in task_control.list() {
                            if running {
                                let _ = task_control.cancel(&job);
                            }
                        }
                        if let Ok(mut pending) = pending_approval.lock() {
                            *pending = None;
                        }
                        if let Ok(mut pending) = pending_question.lock() {
                            *pending = None;
                        }
                        cancelling = Some(Instant::now());
                        if commands.send(request).is_err() {
                            break;
                        }
                        continue;
                    }
                    // Serialize idle and mid-turn changes on this reader, so rapid selections
                    // cannot race an earlier set_approval queued on the actor.
                    if !acp && request["method"] == "set_approval" {
                        out.result(
                            &id,
                            live_approval_change(
                                &query_cache,
                                &busy,
                                &prompt_queued,
                                &request["params"],
                            ),
                        );
                        continue;
                    }
                    // A background worker may block the actor on human input even when
                    // no foreground request owns the busy slot. Keep live worker controls
                    // usable while the user decides, without queueing behind that input.
                    let waiting_for_input = !acp
                        && (pending_approval.lock().is_ok_and(|p| p.is_some())
                            || pending_question.lock().is_ok_and(|p| p.is_some()));
                    let claim = || {
                        busy.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                            .is_ok()
                    };
                    // An idle client request (a task poll, tool registration) holds the slot
                    // only briefly. A prompt that arrives meanwhile waits for it instead of
                    // being refused; a running or queued turn still refuses at once.
                    let transient_holder = || {
                        !acp && !waiting_for_input
                            && matches!(
                                request["method"].as_str(),
                                Some("send" | "send_once" | "retry")
                            )
                            && !prompt_queued.load(Ordering::SeqCst)
                            && !query_cache
                                .lock()
                                .unwrap_or_else(|p| p.into_inner())
                                .turn_running
                    };
                    let claimed = !waiting_for_input
                        && (claim() || {
                            let deadline = Instant::now() + TRANSIENT_BUSY_WAIT;
                            let mut claimed = false;
                            while !claimed && Instant::now() < deadline && transient_holder() {
                                maintenance_control.note_input();
                                std::thread::sleep(Duration::from_millis(5));
                                claimed = claim();
                            }
                            claimed
                        });
                    if !claimed {
                        if let Some(
                            method @ ("task_status" | "task_transcript" | "task_activity"
                            | "task_board"),
                        ) = request["method"].as_str().filter(|_| !acp)
                        {
                            if let Err(error) = live_task_status(
                                &out,
                                &query_cache,
                                &id,
                                method,
                                &request["params"],
                                None,
                            ) {
                                out.result(&id, Err(error));
                            }
                            continue;
                        }
                        // A legacy one-shot listen needs an idle agent; the session
                        // microphone queues speech said during a turn instead.
                        // Ensure idle maintenance yields even if an earlier non-turn actor request
                        // took the busy slot while the actor was running `idle_tick`.
                        if matches!(
                            request["method"].as_str(),
                            Some("send" | "send_once" | "retry" | "live_listen")
                        ) {
                            maintenance_control.note_input();
                        } else {
                            maintenance_control.cancel_idle();
                        }
                        out.result(
                            &id,
                            Err(coded(
                                ErrorCode::Busy,
                                "agent busy; use steer, abort or approve",
                            )),
                        );
                        continue;
                    }
                    if matches!(
                        request["method"].as_str(),
                        Some("send" | "send_once" | "retry" | "live_listen")
                    ) {
                        wrap_up.store(false, Ordering::SeqCst);
                        prompt_queued.store(true, Ordering::SeqCst);
                        maintenance_control.note_input();
                    } else if matches!(
                        request["method"].as_str(),
                        Some(
                            "compact"
                                | "memory"
                                | "new_session"
                                | "resume"
                                | "fork_session"
                                | "close_session"
                        )
                    ) {
                        maintenance_control.cancel();
                    } else {
                        maintenance_control.cancel_idle();
                    }
                    interrupt.store(false, Ordering::SeqCst);
                    if out.unavailable() {
                        interrupt.store(true, Ordering::SeqCst);
                        prompt_queued.store(false, Ordering::SeqCst);
                        busy.store(false, Ordering::SeqCst);
                        break;
                    }
                    if !acp
                        && matches!(
                            request["method"].as_str(),
                            Some(
                                "new_session"
                                    | "resume"
                                    | "fork_session"
                                    | "move_session"
                                    | "set_mode"
                                    | "apply_settings"
                            )
                        )
                    {
                        peers.suspend();
                    }
                    if commands.send(request).is_err() {
                        prompt_queued.store(false, Ordering::SeqCst);
                        busy.store(false, Ordering::SeqCst);
                        break;
                    }
                }
            }
        }
        Ok(())
    })();
    input_disconnected.store(true, Ordering::SeqCst);
    // The connection is over: refuse further reads and drop answers still in flight.
    read_jobs.close();
    sides.cancel();
    interrupt.store(true, Ordering::SeqCst);
    {
        let mut state = live_state(&live);
        stop_capture(&mut state);
        voice_stream::end_live(&mut state, &out, "stopped");
    }
    if !acp {
        collaboration::disconnect();
    }
    maintenance_control.cancel();
    for (job, running) in task_control.list() {
        if running {
            let _ = task_control.cancel(&job);
        }
    }
    if let Ok(mut pending) = pending_approval.lock() {
        *pending = None;
    }
    if let Ok(mut pending) = pending_question.lock() {
        *pending = None;
    }
    drop(commands);
    drop(approval_tx);
    drop(question_tx);
    let cleanup = Instant::now();
    // Admitted journal mutations settle before disconnect, just like an actor mutation.
    let session_jobs = [
        saved_move,
        session_rename,
        session_bookmark,
        session_snapshot,
    ];
    while !worker.is_finished()
        || session_jobs
            .iter()
            .flatten()
            .any(|(_, job)| !job.is_finished())
    {
        if cleanup.elapsed() >= CLEANUP_TIMEOUT {
            eprintln!(
                "control disconnect cleanup did not settle within 10 seconds; terminating owned work"
            );
            let _ = crate::flush_stdout_on_exit();
            std::process::exit(1);
        }
        thread::sleep(Duration::from_millis(20));
    }
    for (_, job) in session_jobs.into_iter().flatten() {
        let _ = job.join();
    }
    let result = worker
        .join()
        .map_err(|_| anyhow::anyhow!("RPC worker panicked"))?;
    stop_speech(&mut live_state(&live));
    input_result?;
    if out.failed.load(Ordering::SeqCst) || out.writer.failed() {
        if let Some(error) = out.writer.failure() {
            return Err(error).context("control stdout failed");
        }
        anyhow::bail!(
            "{}",
            out.failure
                .get()
                .map_or("control transport disconnected", String::as_str)
        );
    }
    result?;
    Ok(())
}

#[cfg(test)]
mod tests;
