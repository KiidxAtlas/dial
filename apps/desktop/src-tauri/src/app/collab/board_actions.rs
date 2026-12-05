//! Main-window actions on the Companion board. Targets are resolved under the project lock.

use super::{
    Chat, Command, Request, Shared, Stage, State, Tab, Tabs, Webview, active_chat, check_project,
    now, route_locked, text_command,
};
use crate::engine::RpcReply;
use dial_desktop_companion::mind::{Mind, proposal_prompt};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(in crate::app) enum BoardAction {
    AddNote { category: String, text: String },
    EditNote { id: i64, text: String },
    DismissLead { id: i64 },
    ResearchLead { id: i64 },
    ResolveProposal { id: i64, accepted: bool },
    RemoveQueuedTask { id: i64 },
    RemoveReport { id: i64 },
    RemoveDelegation { id: i64 },
    StopResearch { id: i64 },
    StopDelegation { id: i64 },
}

#[tauri::command]
pub(in crate::app) async fn collab_manage(
    webview: Webview,
    shared: State<'_, Shared>,
    workspace_root: String,
    action: BoardAction,
) -> Result<(), String> {
    check_project(&webview, &shared, &workspace_root)?;
    if let Some(reply) = manage(&shared, &workspace_root, action)? {
        super::super::control_reply(reply).await?;
    }
    Ok(())
}

fn manage(shared: &Shared, root: &str, action: BoardAction) -> Result<Option<RpcReply>, String> {
    let mut inner = shared.lock();
    if matches!(
        action,
        BoardAction::ResearchLead { .. } | BoardAction::ResolveProposal { .. }
    ) {
        inner.sessions.allow_work()?;
    }
    let (chat, tabs) = active_chat(&mut inner, root)?;
    let reply = match action {
        BoardAction::ResolveProposal { id, accepted } => {
            if !chat.matches(tabs.active()) || tabs.active().transitioning() {
                return Err("Open the Companion chat before responding to a proposal".into());
            }
            let proposal = mind(chat)?
                .resolve(id, accepted)
                .map_err(db_error)?
                .ok_or("That proposal is no longer pending")?;
            let request =
                Request::Send(Box::new(text_command(proposal_prompt(&proposal, accepted))));
            if let Err(send_error) = route_locked(shared, &mut inner, root, request, None) {
                let (chat, _) = active_chat(&mut inner, root)?;
                mind(chat)?.reopen_proposal(id).map_err(db_error)?;
                return Err(send_error);
            }
            None
        }
        BoardAction::StopResearch { id } => stop_research(chat, tabs, id)?,
        BoardAction::StopDelegation { id } => stop_delegation(chat, tabs, id)?,
        action => {
            let restarts_research = matches!(action, BoardAction::ResearchLead { .. });
            write_board(mind(chat)?, action, now())?;
            if restarts_research {
                chat.self_steps = 0;
            }
            None
        }
    };
    drop(inner);
    shared.poke();
    Ok(reply)
}

fn db_error(error: impl std::fmt::Display) -> String {
    error.to_string()
}

fn mind(chat: &mut Chat) -> Result<&mut Mind, String> {
    chat.mind()
        .ok_or_else(|| "Companion could not open memory for this project".into())
}

fn write_board(mind: &mut Mind, action: BoardAction, at: u64) -> Result<(), String> {
    let changed = match action {
        BoardAction::AddNote { category, text } => return mind.add_note(&category, &text, at),
        BoardAction::EditNote { id, text } => mind.edit_note(id, &text, at)?,
        BoardAction::DismissLead { id } => mind.dismiss(id).map_err(db_error)?,
        BoardAction::ResearchLead { id } => mind.research_lead(id, at).map_err(db_error)?,
        BoardAction::RemoveQueuedTask { id } => mind.remove_queued_task(id).map_err(db_error)?,
        BoardAction::RemoveReport { id } => mind.remove_report(id).map_err(db_error)?,
        BoardAction::RemoveDelegation { id } => mind.remove_delegation(id).map_err(db_error)?,
        _ => unreachable!("live commands do not write through the board dispatcher"),
    };
    if changed {
        Ok(())
    } else {
        Err("That item is no longer available for this action".into())
    }
}

fn abort_tab(tab: &Tab) -> Result<Option<RpcReply>, String> {
    if !tab.protects_work() || tab.transitioning() {
        return Err("That turn is no longer running or is still starting".into());
    }
    tab.engine
        .as_ref()
        .ok_or("Dial is not connected")?
        .submit(Command::Abort)
        .map(Some)
}

fn stop_research(chat: &mut Chat, tabs: &Tabs, id: i64) -> Result<Option<RpcReply>, String> {
    let worker = chat
        .worker
        .as_ref()
        .filter(|worker| worker.task == id)
        .ok_or("That research is no longer running")?;
    if worker.stage == Stage::Running {
        let tab = tabs
            .iter()
            .find(|tab| tab.id == worker.tab)
            .ok_or("The research session closed")?;
        return abort_tab(tab);
    }
    mind(chat)?
        .finish_task(id, Err("Research stopped before it started"), now())
        .map_err(db_error)?;
    chat.worker = None;
    Ok(None)
}

fn stop_delegation(chat: &mut Chat, tabs: &Tabs, id: i64) -> Result<Option<RpcReply>, String> {
    let index = chat
        .delegations
        .iter()
        .position(|runner| runner.delegation_id == id)
        .ok_or("That delegated session is no longer running")?;
    let runner = &chat.delegations[index];
    if runner.prompt_submitted() {
        let tab = tabs
            .iter()
            .find(|tab| tab.id == runner.tab && tab.session() == runner.session_id.as_deref())
            .ok_or("The delegated session changed")?;
        return abort_tab(tab);
    }
    mind(chat)?
        .update_delegation(
            id,
            "cancelled",
            Some("Stopped before the task started"),
            now(),
        )
        .map_err(db_error)?;
    chat.delegations.remove(index);
    Ok(None)
}

#[cfg(test)]
mod tests;
