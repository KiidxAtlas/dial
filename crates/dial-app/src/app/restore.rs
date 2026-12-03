//! `--restore`: rebind the interrupted workers of a resumed session before the user takes control.
//!
//! Workers rebind parent-first through the live `task` resume path, which checks the saved
//! contract, workspace, history, and lease. Restoring never submits the main editor's prompt.

use crate::agent::Agent;
use crate::agent::workers::child_transcript::{self, TranscriptSummary};
use crate::app::bridge::Bridge;
use crate::app::core::App;
use crate::app::shell::Shell;
use crate::config::paths::Layout;
use anyhow::{Result, bail};
use serde_json::json;
use std::collections::HashSet;

/// Continuation sent to each restored worker. It resumes the saved assignment; it is not the
/// user's prompt.
const CONTINUE: &str = "The session was restored after an interruption. Continue your assigned task from the point it stopped. Do not repeat tool calls that already finished.";

/// Outcome of restoring one parent session's interrupted workers.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Report {
    pub(crate) restored: Vec<String>,
    /// Worker id and the reason it stayed interrupted.
    pub(crate) rejected: Vec<(String, String)>,
}

/// A worker is a restore candidate when it was interrupted: its transcript has no closing status
/// (the process died mid-run), or it persisted `interrupted`. Completed, failed and cancelled
/// workers never rerun.
fn interrupted(entry: &TranscriptSummary) -> bool {
    match &entry.status {
        None => true,
        Some(status) => status["status"] == "interrupted",
    }
}

/// Interrupted workers of `parent_session`, from each id's most recent transcript.
pub(crate) fn interrupted_workers(layout: &Layout, parent_session: &str) -> Vec<String> {
    interrupted_candidates(layout, parent_session)
        .into_iter()
        .map(|(id, _)| id)
        .collect()
}

pub(crate) fn interrupted_candidates(
    layout: &Layout,
    parent_session: &str,
) -> Vec<(String, TranscriptSummary)> {
    let mut decided = HashSet::new();
    child_transcript::scan(layout, parent_session)
        .into_iter()
        .filter_map(|entry| {
            let id = entry.header["id"].as_str()?.to_owned();
            // `scan` is newest first: only the most recent transcript of an id decides.
            (decided.insert(id.clone()) && interrupted(&entry)).then_some((id, entry))
        })
        .collect()
}

/// Review only existing interrupted workers; cancellation never invokes the resume path.
pub(super) fn reviewed_restore(
    app: &App,
    shell: &mut Shell,
    agent: &mut Agent<'_>,
) -> Result<Report> {
    let ids = interrupted_workers(&app.layout, agent.session().id());
    if ids.is_empty() {
        shell.note("Resume interrupted workers", "No interrupted workers in this session. Completed, failed and cancelled workers are not eligible.");
        return Ok(Report::default());
    }
    let body = review_body(agent, &ids);
    let choice = shell.ask(
        "Resume interrupted workers",
        &body,
        &[
            ("Cancel", 'c'),
            ("Resume eligible interrupted workers", 'r'),
        ],
    );
    reviewed_action(choice, || {
        let eligible: HashSet<_> = interrupted_workers(&app.layout, agent.session().id())
            .into_iter()
            .collect();
        restore_ids(
            app,
            shell,
            agent,
            ids.into_iter().filter(|id| eligible.contains(id)).collect(),
        )
    })
}

pub(crate) fn review_body(agent: &Agent<'_>, ids: &[String]) -> String {
    let todos = agent
        .todo()
        .tasks()
        .iter()
        .enumerate()
        .map(|(index, task)| format!("{:?}: {}", task.status, task.label(index + 1)))
        .collect::<Vec<_>>()
        .join("\n");
    let state = agent.session().control_state();
    let body = format!(
        "Candidate worker IDs: {}\n\nRetained todos:\n{}\n\nRecorded checks:\n{}\n\nResume revalidates each worker's saved contract, workspace, history and lease; candidates may be rejected. No completed-tool replay is requested. External effects and incomplete history remain uncertain: inspect before repeating work. The main prompt is never submitted.\n\nFile undo (/undo) restores checkpointed files; conversation rewind changes conversation context, not external effects. Settings are changed in /settings; this is not a settings-history restore.",
        ids.join(", "),
        if todos.is_empty() { "None" } else { &todos },
        crate::app::commands::evidence::check_list(&state["turn_summary"]),
    );
    crate::storage::redact::redact_text(&body).into_owned()
}

fn reviewed_action(
    choice: Option<usize>,
    resume: impl FnOnce() -> Result<Report>,
) -> Result<Report> {
    if choice == Some(1) {
        resume()
    } else {
        Ok(Report::default())
    }
}

/// Rebinds each interrupted worker of the agent's session through `start(action: "resume")`.
/// Rejections keep the worker interrupted and carry the reason the resume path gave.
pub(super) fn restore_interrupted(
    app: &App,
    shell: &mut Shell,
    agent: &mut Agent<'_>,
) -> Result<Report> {
    let ids = interrupted_workers(&app.layout, agent.session().id());
    restore_ids(app, shell, agent, ids)
}

fn restore_ids(
    app: &App,
    shell: &mut Shell,
    agent: &mut Agent<'_>,
    ids: Vec<String>,
) -> Result<Report> {
    let report = restore_with(ids, |args| {
        let mut bridge = Bridge::new(app, &mut *shell);
        let result = agent.start_subagents(args, &mut bridge);
        if bridge.failed {
            bail!("terminal draw failed");
        }
        Ok(result)
    })?;
    announce(shell, &report);
    Ok(report)
}

/// The caller supplies its own UI bridge, but candidate arguments and receipt rules are shared.
pub(crate) fn restore_with(
    ids: Vec<String>,
    mut start: impl FnMut(&serde_json::Value) -> Result<Result<serde_json::Value>>,
) -> Result<Report> {
    let mut report = Report::default();
    for id in ids {
        let args = json!({"action": "resume", "id": id, "message": CONTINUE});
        match start(&args)?.and_then(|value| check_started(&value, &id)) {
            Ok(()) => report.restored.push(id),
            Err(error) => report.rejected.push((id, format!("{error:#}"))),
        }
    }
    Ok(report)
}

/// An accepted API call may contain a per-worker setup failure; only an actual spawn is restored.
pub(super) fn check_started(value: &serde_json::Value, id: &str) -> Result<()> {
    let item = value
        .as_array()
        .and_then(|items| items.iter().find(|item| item["id"] == id))
        .ok_or_else(|| anyhow::anyhow!("worker {id} did not acknowledge a start"))?;
    if item["status"] != "running" {
        bail!(
            "{}",
            item["result"]
                .as_str()
                .unwrap_or("worker setup failed before starting")
        );
    }
    Ok(())
}

/// Shows the restored and rejected counts, with each rejection's reason.
fn announce(shell: &mut Shell, report: &Report) {
    let mut lines = Vec::new();
    if report.restored.is_empty() && report.rejected.is_empty() {
        lines.push("no interrupted workers in this session".to_owned());
    } else if !report.restored.is_empty() {
        lines.push(format!(
            "restored {}: {}",
            report.restored.len(),
            report.restored.join(", ")
        ));
    }
    if !report.rejected.is_empty() {
        lines.push(format!(
            "rejected {} (still interrupted):",
            report.rejected.len()
        ));
        for (id, reason) in &report.rejected {
            lines.push(format!("  {id}: {reason}"));
        }
    }
    shell.transcript.notice("Restore", &lines.join("\n"));
}

#[cfg(test)]
mod tests;
