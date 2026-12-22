//! Session maintenance and project schedules through the same owners as the terminal.
use super::{coded, decode_params_or_empty as request, invalid};
use crate::agent::Agent;
use crate::config::{paths::Layout, types::Config};
use crate::schedule::{Entry, Store};
use crate::storage::{archive::Archive, session::pack as session_pack};
use anyhow::Result;
use dial_protocol::ErrorCode;
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::{Arc, atomic::AtomicBool};

fn owner_error(error: anyhow::Error) -> anyhow::Error {
    if error.downcast_ref::<super::RequestError>().is_some() {
        return error;
    }
    let code = match error
        .downcast_ref::<std::io::Error>()
        .map(std::io::Error::kind)
    {
        Some(std::io::ErrorKind::AlreadyExists) => ErrorCode::Conflict,
        Some(std::io::ErrorKind::WouldBlock) => ErrorCode::Busy,
        _ => ErrorCode::Failed,
    };
    coded(code, error)
}

fn consent(confirmed: bool) -> Result<()> {
    if !confirmed {
        return Err(invalid("ask the user, then send confirm: true"));
    }
    Ok(())
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ArchiveRequest {
    view: ArchiveView,
    project: Option<PathBuf>,
    query: Option<String>,
    limit: Option<usize>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ArchiveView {
    #[default]
    Projects,
    Sessions,
    Prompts,
}

/// Read user-wide history; this never moves or deletes a session.
pub(in crate::rpc) fn archive(layout: &Layout, params: &Value) -> Result<Value> {
    let params: ArchiveRequest = request(params)?;
    let limit = params.limit.unwrap_or(30);
    if !(1..=crate::storage::archive::MAX_LIMIT).contains(&limit) {
        return Err(invalid("limit must be between 1 and 500"));
    }
    let project = params.project.map(|path| layout.project_root.join(path));
    let archive = Archive::new(&layout.user_dir);
    match params.view {
        ArchiveView::Projects => {
            if project.is_some() || params.query.is_some() {
                return Err(invalid("projects does not accept project or query"));
            }
            Ok(serde_json::to_value(archive.projects(limit)?)?)
        }
        ArchiveView::Sessions => {
            if params.query.is_some() {
                return Err(invalid("sessions does not accept query"));
            }
            Ok(serde_json::to_value(
                archive.sessions(project.as_deref(), limit)?,
            )?)
        }
        ArchiveView::Prompts => Ok(serde_json::to_value(archive.prompts(
            params.query.as_deref(),
            project.as_deref(),
            limit,
        )?)?),
    }
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct PackRequest {
    path: Option<PathBuf>,
    session_id: Option<String>,
}

/// Actor wrapper for transports that still dispatch this operation through the idle actor.
pub(in crate::rpc) fn pack(agent: &Agent<'_>, params: &Value) -> Result<Value> {
    let layout = agent
        .layout()
        .ok_or_else(|| invalid("agent has no project layout"))?;
    let lease = agent
        .session()
        .live_title()
        .ok_or_else(|| invalid("session has no journal"))?;
    pack_live(layout, &lease, params)
}

/// Atomically rewrite the active session's JSONL journal to drop abandoned branches and
/// superseded pre-compaction records. Normal writes remain strictly append-only.
pub(in crate::rpc) fn repack(agent: &mut Agent<'_>, params: &Value) -> Result<Value> {
    let _: serde::de::IgnoredAny = request(params)?;
    let report = agent.session_mut().repack().map_err(owner_error)?;
    Ok(serde_json::to_value(report)?)
}

/// Pack the exact attached journal without entering the turn's actor mailbox.
pub(in crate::rpc) fn pack_live(
    layout: &Layout,
    lease: &crate::storage::session::LiveTitle,
    params: &Value,
) -> Result<Value> {
    let params: PackRequest = request(params)?;
    let (report, output) = session_pack::pack_live_project_session(
        layout,
        lease,
        params.session_id.as_deref(),
        params.path.as_deref(),
    )
    .map_err(|error| {
        if error
            .downcast_ref::<std::io::Error>()
            .is_some_and(|io| io.kind() == std::io::ErrorKind::InvalidInput)
        {
            invalid(error)
        } else {
            owner_error(error)
        }
    })?;
    Ok(
        json!({"session_id":report.session_id,"path":output,"members":report.members,
        "artifacts":report.artifacts,"subagents":report.subagents,"bytes":report.bytes}),
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BranchRequest {
    turns: usize,
    entry_id: Option<String>,
    #[serde(default)]
    confirm: bool,
}

/// Rewind conversation only, with the shared session-change gate and abandoned-branch summary.
pub(in crate::rpc) fn branch(
    config: &Config,
    interrupt: &Arc<AtomicBool>,
    agent: &mut Agent<'_>,
    params: &Value,
) -> Result<Value> {
    let params: BranchRequest = request(params)?;
    consent(params.confirm)?;
    let turns = agent.session().branchable_user_messages();
    if params.turns == 0 || params.turns > turns.len() {
        return Err(invalid(format!(
            "turns must be between 1 and {}",
            turns.len()
        )));
    }
    if params
        .entry_id
        .as_ref()
        .is_some_and(|entry| entry != &turns[turns.len() - params.turns].0)
    {
        return Err(coded(
            ErrorCode::Conflict,
            "branch target changed; preview and confirm again",
        ));
    }
    let approval = crate::rewind::preflight_rewind(agent, params.turns)
        .map_err(|error| coded(ErrorCode::Refused, error))?;
    agent.cancel_background_compaction();
    let result = crate::rewind::rewind_approved(config, interrupt, agent, approval)?;
    Ok(
        json!({"session_id":agent.session().id(),"turns":params.turns,
        "dropped":result.dropped,"note":result.note,"files_restored":false}),
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LabelRequest {
    label: String,
}

pub(in crate::rpc) fn label_live(
    lease: &crate::storage::session::LiveTitle,
    session_id: &str,
    params: &Value,
) -> Result<Value> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct LiveRequest {
        action: Option<String>,
        session_id: Option<String>,
        entry_id: Option<String>,
        label: Option<String>,
    }
    let params: LiveRequest = request(params)?;
    match (
        params.action.as_deref(),
        params.entry_id.as_deref(),
        params.label,
    ) {
        (Some("target"), None, None) if params.session_id.is_some() => {
            let snapshot = lease
                .snapshot()
                .and_then(|snapshot| snapshot.read())
                .map_err(owner_error)?;
            Ok(json!({"session_id":session_id,"entry_id":snapshot.label_target()}))
        }
        (None, target, Some(label))
            if target.is_none() || (params.session_id.is_some() && target != Some("")) =>
        {
            let (target, label) = lease.label(target, &label).map_err(owner_error)?;
            Ok(json!({"session_id":session_id,"entry_id":target,"label":label}))
        }
        _ => Err(invalid(
            "select a bookmark target or supply a label; an exact entry requires a session id",
        )),
    }
}

/// Label the active leaf; an empty label clears its existing label.
pub(in crate::rpc) fn label(agent: &mut Agent<'_>, params: &Value) -> Result<Value> {
    let params: LabelRequest = request(params)?;
    let target = agent
        .session_mut()
        .label_leaf(&params.label)
        .map_err(invalid)?;
    let label = params
        .label
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    Ok(json!({"session_id":agent.session().id(),"entry_id":target,"label":label}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MoveRequest {
    path: String,
    session_id: Option<String>,
    #[serde(default)]
    confirm: bool,
}

/// Move using the terminal's transactional relocation owner, validating settings before mutation.
/// The actor must rebuild with the returned configuration and adopt `agent.layout()` afterward.
pub(in crate::rpc) fn move_session(
    agent: &mut Agent<'_>,
    overlay: &toml::Table,
    params: &Value,
) -> Result<Config> {
    let params = move_request(params)?;
    let mut config = None;
    let outcome = crate::app::move_session_checked(agent, &params.path, |target| {
        let next = crate::config::settings_store::load_session_config(target, overlay, None)
            .map_err(invalid)?
            .for_coding();
        next.require_model().map_err(invalid)?;
        super::make_backend(&next).map_err(invalid)?;
        config = Some(next);
        Ok(())
    })
    .map_err(owner_error)?;
    match outcome {
        crate::app::MoveOutcome::Refused(reason) => Err(invalid(reason)),
        crate::app::MoveOutcome::Moved(_) => config.ok_or_else(|| {
            coded(
                ErrorCode::InternalError,
                "moved project has no validated configuration",
            )
        }),
    }
}

fn move_request(params: &Value) -> Result<MoveRequest> {
    let params: MoveRequest = request(params)?;
    consent(params.confirm)?;
    if params.path.trim().is_empty() {
        return Err(invalid("path must not be empty"));
    }
    Ok(params)
}

/// Explicit-id moves keep this RPC connection in its source project. Only an unowned
/// journal can be claimed here, and contention must never create a fork.
pub(in crate::rpc) fn move_saved_session(layout: &Layout, params: &Value) -> Result<Value> {
    let params = move_request(params)?;
    let id = params
        .session_id
        .as_deref()
        .ok_or_else(|| invalid("session_id is required"))?;
    let info = super::sessions::find(layout, id)?;
    let target = crate::app::relocation_target(layout, &params.path)
        .map_err(owner_error)?
        .map_err(invalid)?;
    let source =
        crate::storage::session::Session::open_exact(layout, &info.path).map_err(owner_error)?;
    let moved = source.relocate_to(&target).map_err(owner_error)?;
    crate::app::finish_relocation(layout, &target, source, true);
    Ok(json!({"session_id": moved.id(), "path": target.project_root, "moved": true}))
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct EmptyRequest {}

/// List persisted schedule definitions with their most recently recorded run timestamp.
pub(in crate::rpc) fn schedule_list(layout: &Layout, params: &Value) -> Result<Value> {
    let _: EmptyRequest = request(params)?;
    let store = Store::new(layout)?;
    let runs = store.last_runs()?;
    let now = crate::schedule::now();
    let entries: Vec<Value> = store
        .load()?
        .into_iter()
        .map(|entry| {
            let last_run = runs.get(&entry.id).copied();
            // An unavailable log must not prevent managing the saved schedule.
            let (ids, latest) = Store::run_sessions(layout, &entry.id).unwrap_or_default();
            json!({"last_run":last_run,"next_run":crate::schedule::next_run(&entry, last_run, now),
            "session_ids":ids,"last_session_id":latest,
            "access":entry.access_description(),"entry":entry})
        })
        .collect();
    Ok(json!({"schedules":entries}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScheduleLogRequest {
    id: String,
}

/// Read only the bounded retained log from the attached project, never an arbitrary path.
pub(in crate::rpc) fn schedule_log(layout: &Layout, params: &Value) -> Result<Value> {
    let params: ScheduleLogRequest = request(params)?;
    if !Entry::valid_id(&params.id) {
        return Err(invalid("invalid schedule id"));
    }
    let log = Store::log_tail(layout, &params.id).map_err(owner_error)?;
    Ok(match log {
        Some((text, truncated)) => {
            json!({"id":params.id,"found":true,"text":text,"truncated":truncated})
        }
        None => json!({"id":params.id,"found":false,"text":"","truncated":false}),
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AddScheduleRequest {
    id: Option<String>,
    prompt: String,
    every: Option<String>,
    #[serde(default)]
    watch: Vec<String>,
    /// Times of day (`08:00`, `8am`), in the computer's local time zone.
    #[serde(default)]
    at: Vec<String>,
    /// Weekdays for `at` (`mon`..`sun`, `weekdays`, `weekends`); empty means every day.
    #[serde(default)]
    days: Vec<String>,
    #[serde(default)]
    allow: Vec<String>,
    #[serde(default)]
    approve_all: bool,
    /// Save it switched off; it never runs until saved again without `paused`.
    #[serde(default)]
    paused: bool,
    /// Replace the schedule with this `id` (edit, pause or resume) instead of adding one.
    #[serde(default)]
    replace: bool,
    #[serde(default)]
    confirm: bool,
}

/// Save a schedule with explicit consent. Read-only is the default, not blanket approval.
pub(in crate::rpc) fn schedule_add(layout: &Layout, params: &Value) -> Result<Value> {
    let params: AddScheduleRequest = request(params)?;
    consent(params.confirm)?;
    if params.replace && params.id.is_none() {
        return Err(invalid("replace needs the id of a saved schedule"));
    }
    let mut entry = Entry::new(
        params.id,
        params.prompt,
        params.every.as_deref(),
        params.watch,
        params.allow,
        params.approve_all,
    )
    .and_then(|entry| entry.with_times(&params.at, &params.days))
    .map_err(invalid)?;
    entry.paused = params.paused;
    let access = entry.access_description();
    let store = Store::new(layout)?;
    let id = if params.replace {
        if !store.load()?.iter().any(|saved| saved.id == entry.id) {
            return Err(coded(ErrorCode::NotFound, "schedule id not found"));
        }
        let id = entry.id.clone();
        store.replace(entry).map_err(invalid)?;
        id
    } else {
        // Store::add assigns an omitted id and validates under its update lock.
        store.add(entry).map_err(invalid)?
    };
    Ok(json!({"id":id,"saved":true,"access":access,"paused":params.paused,"requires_runner":true}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RemoveScheduleRequest {
    id: String,
    #[serde(default)]
    confirm: bool,
}

/// Remove a persisted definition, never interrupting an already running child.
pub(in crate::rpc) fn schedule_remove(layout: &Layout, params: &Value) -> Result<Value> {
    let params: RemoveScheduleRequest = request(params)?;
    consent(params.confirm)?;
    let store = Store::new(layout)?;
    if !store.load()?.iter().any(|entry| entry.id == params.id) {
        return Err(coded(ErrorCode::NotFound, "schedule id not found"));
    }
    store.remove(&params.id)?;
    Ok(json!({"id":params.id,"removed":true}))
}

/// Report scheduler lease ownership, without launching unattended work.
pub(in crate::rpc) fn schedule_status(layout: &Layout, params: &Value) -> Result<Value> {
    let _: EmptyRequest = request(params)?;
    let store = Store::new(layout)?;
    Ok(
        json!({"running":store.running()?,"entries":store.load()?.len(),
        "last_runs":store.last_runs()?}),
    )
}

#[cfg(test)]
mod tests;
