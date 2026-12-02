use crate::agent::Agent;
use crate::app::{App, AuthJob, Shell, Step};
use crate::config::paths::Layout;
use crate::llm::{chatgpt, oauth};
use crate::stats;
use crate::storage::session::{Session, SessionMeta, pack};
use crate::storage::session_pins;
use crate::ui::text::one_line;
use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

pub(super) fn run(
    shell: &mut Shell,
    app: &App,
    agent: &mut Agent<'_>,
    name: &str,
    args: &str,
) -> Option<Result<Step>> {
    let args = args.trim();
    let result = match name {
        "sessions" if args == "this" => tree(shell, agent),
        "sessions" if args == "branch" || args.starts_with("branch ") => branch(
            shell,
            app,
            agent,
            args.strip_prefix("branch").unwrap_or("").trim(),
        ),
        "sessions" if args == "label" || args.starts_with("label ") => label(
            shell,
            agent,
            args.strip_prefix("label").unwrap_or("").trim(),
        ),
        "branch" | "rewind" => branch(shell, app, agent, args),
        "label" => label(shell, agent, args),
        // `/tree forks` stays the cross-session fork browser, handled by the dispatcher.
        "tree" if args.is_empty() => tree(shell, agent),
        "retry" if args.is_empty() => retry(shell, app, agent),
        "retry" => {
            shell.note("Retry", "Usage: /retry");
            Ok(Step::Done)
        }
        "session" => session(shell, app, agent, args),
        "delete" => delete_current(shell, app, agent),
        "pin" => pin_current(shell, app, agent),
        "move" => move_current(shell, app, agent, args),
        "pack" => pack_current(shell, agent, args),
        "restart" => restart(shell),
        _ => return None,
    };
    Some(result)
}

/// Sign-in, sign-out, statistics, the changelog and the provider retry override run at once
/// even during a turn. Idle failed-turn retry remains in [`run`].
pub(super) fn run_live(
    shell: &mut Shell,
    app: &App,
    name: &str,
    args: &str,
) -> Option<Result<Step>> {
    let result = match name {
        "retry" => {
            let text = if !args.is_empty() {
                "Usage: /retry"
            } else if shell
                .retry_control
                .as_ref()
                .is_some_and(crate::llm::provider::RetryControl::request_now)
            {
                "Immediate provider retry requested."
            } else {
                "No pending provider retry wait."
            };
            shell.note("Retry", text);
            Ok(Step::Done)
        }
        "login" => login(shell, app, args),
        "logout" => logout(shell, app, args),
        "stats" => stats_command(shell, app, args),
        "changelog" => {
            shell.note("Changelog", crate::changelog::render(args));
            Ok(Step::Done)
        }
        _ => return None,
    };
    Some(result)
}

pub(super) fn completions(_config: &crate::config::types::Config) -> Vec<String> {
    oauth::flows()
        .flat_map(|flow| {
            [
                format!("/login {}", flow.id),
                format!("/logout {}", flow.id),
            ]
        })
        .collect()
}

/// Quit this session and relaunch the binary after the terminal is restored (`run_interactive`).
fn restart(shell: &mut Shell) -> Result<Step> {
    shell.restart_requested = true;
    Ok(Step::Quit)
}

/// Delete the current session file after confirmation, start a fresh session, and drop its pin
/// (`/delete` and `/session delete`). Cancelling changes nothing.
fn delete_current(shell: &mut Shell, app: &App, agent: &mut Agent<'_>) -> Result<Step> {
    let Some(old_path) = agent.session().path().map(|p| p.to_path_buf()) else {
        shell.note("Delete", "No session file to delete (in-memory session).");
        return Ok(Step::Done);
    };
    let old_id = agent.session().id().to_owned();
    let title = one_line(&agent.session().title());
    let named = if title.trim().is_empty() {
        format!("session {old_id}")
    } else {
        format!("\"{title}\" ({old_id})")
    };
    let body = format!(
        "Delete {named}? Its file and the unsent input saved for it are removed, and it cannot be resumed. A fresh session starts in its place."
    );
    if shell.ask(
        "Delete session?",
        &body,
        &[("Cancel", 'n'), ("Delete", 'd')],
    ) != Some(1)
    {
        shell.note("Delete", "Delete cancelled; the session was kept.");
        return Ok(Step::Done);
    }
    delete_confirmed(shell, app, agent, &old_path, &old_id)
}

/// The confirmed half of `/delete`: a fresh session replaces the current one, whose journal, pin
/// and saved unsent input are then removed. A refusal leaves the current session in place and no
/// fresh journal behind.
pub(in crate::app) fn delete_confirmed(
    shell: &mut Shell,
    app: &App,
    agent: &mut Agent<'_>,
    old_path: &std::path::Path,
    old_id: &str,
) -> Result<Step> {
    // Unsent input that cannot be saved refuses the swap; refuse before a fresh journal exists.
    shell.poll_input_recovery(app);
    shell.prepare_input_session_change()?;
    let layout = agent
        .layout()
        .ok_or_else(|| anyhow::anyhow!("agent has no project layout"))?;
    let fresh = Session::create(
        layout,
        SessionMeta {
            model: agent.model().to_owned(),
        },
    )?;
    let fresh_id = fresh.id().to_owned();
    let fresh_path = fresh.path().map(ToOwned::to_owned);
    let old = match shell.swap_agent_session(app, agent, fresh) {
        Ok(old) => old,
        Err(error) => {
            // The refused swap dropped the unused session; its empty journal must not stay behind.
            if let Some(path) = fresh_path {
                let _ = Session::open(&path).and_then(Session::remove_file);
            }
            return Err(error);
        }
    };
    agent.set_plan_mode(false);
    shell.stop_loop_for_session_change();
    shell.set_session_id(&fresh_id);
    // The pin follows the journal: it is dropped once the file is gone, even if a companion failed.
    // So does the session's saved unsent input, which a kept journal keeps.
    let state_dir = &app.layout.state_dir;
    if let Err(error) = old.delete_with_pin(&app.layout.user_dir, old_id) {
        let outcome = if error.journal_removed {
            // The companion failure is the one reported.
            let _ = crate::app::remove_saved_input(state_dir, old_id);
            format!(
                "Started new session {fresh_id}; deleted session {old_id}, but cleanup failed: {error:#}"
            )
        } else {
            format!(
                "Started new session {fresh_id}; the old file was kept because deleting it failed: {error:#}"
            )
        };
        shell.note("Delete", outcome);
        return Ok(Step::Done);
    }
    if let Err(error) = crate::app::remove_saved_input(state_dir, old_id) {
        shell.note(
            "Delete",
            format!(
                "Started new session {fresh_id}; deleted session {old_id}, but its saved unsent input could not be removed: {error:#}"
            ),
        );
        return Ok(Step::Done);
    }
    shell.note(
        "Delete",
        format!(
            "Deleted session {old_id} ({}).\nStarted new session {fresh_id}.",
            old_path.display()
        ),
    );
    Ok(Step::Done)
}

/// Toggle this session's pin in the global pin list (`/pin`).
fn pin_current(shell: &mut Shell, app: &App, agent: &Agent<'_>) -> Result<Step> {
    let id = agent.session().id().to_owned();
    let text = if session_pins::toggle(&app.layout.user_dir, &id)? {
        format!("Pinned session {id}; it now sorts first in the session list.")
    } else {
        format!("Unpinned session {id}.")
    };
    shell.note("Pin", text);
    Ok(Step::Done)
}

/// Pin a stored ChatGPT OAuth account to this session (`/session pin [account]`). With no
/// selector, lists stored accounts. The choice is written to the session's provider identity, so
/// it survives resume, and the live backend is rebound at once. A rebind refusal (for example a
/// different account over native replay history) restores the previous identity.
fn pin_account(
    shell: &mut Shell,
    app: &App,
    agent: &mut Agent<'_>,
    selector: &str,
) -> Result<Step> {
    if shell.status.phase != crate::ui::status::Phase::Idle {
        shell.note(
            "Pin",
            "Cannot pin an account while the session is streaming.",
        );
        return Ok(Step::Done);
    }
    let provider = app.config.selection().provider;
    if provider != chatgpt::PROVIDER {
        shell.note(
            "Pin",
            format!(
                "No pinnable OAuth accounts for {provider}; only ChatGPT keeps several stored accounts."
            ),
        );
        return Ok(Step::Done);
    }
    let accounts = chatgpt::accounts(&app.layout.user_dir)?;
    if selector.is_empty() {
        shell.note("Pin", account_list(&accounts));
        return Ok(Step::Done);
    }
    let account = match_account(&accounts, selector)?;
    if !account.signed_in {
        bail!(
            "{} is not signed in; sign in to it with /login before pinning",
            account.label
        );
    }
    let previous = agent.session().control_state();
    let mut state = if previous.is_object() {
        previous.clone()
    } else {
        serde_json::json!({})
    };
    let mut identity = state
        .get("provider_identity")
        .cloned()
        .filter(Value::is_object)
        .unwrap_or_else(|| serde_json::json!({}));
    let mut selection = identity
        .get("selection")
        .cloned()
        .filter(Value::is_object)
        .unwrap_or_else(|| serde_json::json!({}));
    selection["account_id"] = Value::String(account.client_id.clone());
    identity["selection"] = selection;
    state["provider_identity"] = identity;
    agent.session_mut().set_control_state(state)?;
    if let Err(error) = agent.rebind_session() {
        agent.session_mut().set_control_state(previous)?;
        let _ = agent.rebind_session();
        return Err(error.context("account pin not applied; previous account kept"));
    }
    shell.note(
        "Pin",
        format!("Pinned {} to this session for {provider}.", account.label),
    );
    Ok(Step::Done)
}

fn account_list(accounts: &[chatgpt::AccountInfo]) -> String {
    if accounts.is_empty() {
        return "No stored ChatGPT accounts. Sign in first with /login.".to_owned();
    }
    let mut out = String::from("Stored ChatGPT accounts:");
    for (index, account) in accounts.iter().enumerate() {
        out.push_str(&format!(
            "\n{}. {}{}{}",
            index + 1,
            account.label,
            if account.active { " (active)" } else { "" },
            if account.signed_in {
                ""
            } else {
                " (signed out)"
            },
        ));
    }
    out.push_str("\nPin one with /session pin <number|account id|active|email>.");
    out
}

/// Resolve a selector by 1-based position, `active`, account id, or a unique label substring.
fn match_account<'a>(
    accounts: &'a [chatgpt::AccountInfo],
    selector: &str,
) -> Result<&'a chatgpt::AccountInfo> {
    if let Ok(position) = selector.parse::<usize>() {
        return position
            .checked_sub(1)
            .and_then(|index| accounts.get(index))
            .with_context(|| format!("No ChatGPT account numbered {selector}"));
    }
    if selector.eq_ignore_ascii_case("active") {
        return accounts
            .iter()
            .find(|account| account.active)
            .context("No active ChatGPT account");
    }
    let needle = selector.to_lowercase();
    let found: Vec<&chatgpt::AccountInfo> = accounts
        .iter()
        .filter(|account| {
            account.client_id == selector || account.label.to_lowercase().contains(&needle)
        })
        .collect();
    match found.as_slice() {
        [one] => Ok(one),
        [] => bail!("No ChatGPT account matches '{selector}'; list them with /session pin"),
        _ => bail!("'{selector}' matches several ChatGPT accounts; use its number"),
    }
}

/// Relocate this session into another directory's project (`/move`). The journal is copied
/// with its header cwd rewritten and the original removed, then the live tool workspace is
/// re-rooted to the new directory through `Agent::reroot_workspace`.
fn move_current(shell: &mut Shell, app: &App, agent: &mut Agent<'_>, args: &str) -> Result<Step> {
    if args.is_empty() {
        shell.note("Move", "Usage: /move <path>");
        return Ok(Step::Done);
    }
    let (outcome, config) = move_project(app, agent, args)?;
    match outcome {
        MoveOutcome::Moved(root) => {
            shell.stop_loop_for_session_change();
            shell.note(
                "Move",
                format!("Moved to {}. Tools now operate there.", root.display()),
            );
            return Ok(Step::Rebuild(Box::new(
                config.expect("moved project validated"),
            )));
        }
        MoveOutcome::Refused(reason) => shell.note("Move", reason),
    }
    Ok(Step::Done)
}

/// Writes this session to a portable archive (`/pack [path]`), the same format `dial session pack`
/// writes. The default path is `session-<id>.dialpack` in the project root.
fn pack_current(shell: &mut Shell, agent: &Agent<'_>, args: &str) -> Result<Step> {
    let Some(source) = agent.session().path().map(ToOwned::to_owned) else {
        shell.note("Pack", "No session file yet — send a message first.");
        return Ok(Step::Done);
    };
    let layout = agent
        .layout()
        .ok_or_else(|| anyhow::anyhow!("agent has no project layout"))?;
    let output = if args.is_empty() {
        layout
            .project_root
            .join(format!("session-{}.dialpack", agent.session().id()))
    } else {
        layout.project_root.join(args)
    };
    match pack::pack_session(layout, &source, &output) {
        Ok(report) => shell.note(
            "Pack",
            format!(
                "packed {} ({} member(s), {} artifact(s), {} subagent transcript(s)) to {}",
                report.session_id,
                report.members,
                report.artifacts,
                report.subagents,
                output.display()
            ),
        ),
        Err(error) => shell.note("Pack", format!("{error:#}")),
    }
    Ok(Step::Done)
}

/// Whether the project transition moved the session, or refused and left it where it was.
pub(crate) enum MoveOutcome {
    /// The session now lives in this project root.
    Moved(PathBuf),
    /// Nothing moved; the message says why.
    Refused(String),
}

/// Relocate this session into the directory `args` names: the journal is copied with its header
/// cwd rewritten and the original removed, then the live tool workspace is re-rooted through
/// `Agent::reroot_workspace`. Refusals come back as [`MoveOutcome::Refused`], never as success.
pub(super) fn move_project(
    app: &App,
    agent: &mut Agent<'_>,
    args: &str,
) -> Result<(MoveOutcome, Option<crate::config::types::Config>)> {
    let mut config = None;
    // The shell holds this session's recovery writer and carries its saved input itself once the
    // new project is adopted (`Shell::poll_input_recovery`).
    let outcome = relocate_session(agent, args, false, |target| {
        config = Some(crate::config::settings_store::load_session_config(
            target,
            &app.overlay,
            app.models.borrow().as_ref(),
        )?);
        Ok(())
    })?;
    Ok((outcome, config))
}

#[cfg(test)]
pub(super) fn move_session(agent: &mut Agent<'_>, args: &str) -> Result<MoveOutcome> {
    move_session_checked(agent, args, |_| Ok(()))
}

/// The move for callers without a terminal shell (`dial rpc`): unsent input a terminal saved for
/// the session is carried to the destination project as part of the move.
pub(crate) fn move_session_checked(
    agent: &mut Agent<'_>,
    args: &str,
    validate: impl FnOnce(&Layout) -> Result<()>,
) -> Result<MoveOutcome> {
    relocate_session(agent, args, true, validate)
}

fn relocate_session(
    agent: &mut Agent<'_>,
    args: &str,
    carry_input: bool,
    validate: impl FnOnce(&Layout) -> Result<()>,
) -> Result<MoveOutcome> {
    let current = agent
        .layout()
        .ok_or_else(|| anyhow::anyhow!("agent has no project layout"))?
        .clone();
    let target = match relocation_target(&current, args)? {
        Ok(target) => target,
        Err(reason) => return Ok(MoveOutcome::Refused(reason)),
    };
    if agent.session().path().is_none() {
        return Ok(MoveOutcome::Refused(
            "No session file to move (in-memory session).".to_owned(),
        ));
    }
    validate(&target).context("destination settings invalid; session not moved")?;
    let moved = agent.session().relocate_to(&target)?;
    agent.cancel_background_compaction();
    let old = std::mem::replace(agent.session_mut(), moved);
    if let Err(error) = agent.reroot_workspace(&target) {
        // The source is the authoritative writer until the reroot publishes. Roll back the ledger
        // entry before the copied journal is deleted, so the original path is not treated as moved.
        let failed = std::mem::replace(agent.session_mut(), old);
        let destination = failed.path().map(ToOwned::to_owned);
        return Err(match failed.rollback_relocation(&target, agent.session()) {
            Ok(()) => error.context("session not moved; original workspace retained"),
            Err(rollback) => error.context(format!(
                "session not moved; original retained, but transfer rollback or copied journal cleanup could not be fully acknowledged at {}: {rollback:#}",
                destination.map_or_else(|| "an unknown path".to_owned(), |p| p.display().to_string()),
            )),
        });
    }
    finish_relocation(&current, &target, old, carry_input);
    Ok(MoveOutcome::Moved(target.project_root.clone()))
}

pub(crate) fn relocation_target(current: &Layout, args: &str) -> Result<Result<Layout, String>> {
    let resolved = current.project_root.join(args);
    let target_dir = match resolved.canonicalize() {
        Ok(dir) if dir.is_dir() => dir,
        _ => {
            return Ok(Err(format!(
                "Directory does not exist: {}",
                resolved.display()
            )));
        }
    };
    let target = Layout::with_user_dir(&target_dir, current.user_dir.clone())?;
    if target.sessions_dir() == current.sessions_dir() {
        return Ok(Err(format!(
            "The session already belongs to {}.",
            current.project_root.display()
        )));
    }
    Ok(Ok(target))
}

/// Cleanup after publication. Neither a stale source file nor a draft migration failure can
/// turn a committed relocation into a reported refusal.
pub(crate) fn finish_relocation(
    current: &Layout,
    target: &Layout,
    old: Session,
    carry_input: bool,
) {
    if carry_input
        && let Err(error) = crate::app::shell::carry_saved_input(current, target, old.id())
    {
        eprintln!(
            "dial: session moved to {}, but its saved unsent input stayed in {}: {error:#}",
            target.project_root.display(),
            current.project_root.display()
        );
    }
    if let Err(error) = old.remove_file() {
        eprintln!(
            "dial: session moved to {}, but source journal cleanup failed: {error:#}",
            target.project_root.display()
        );
    }
}

/// Text of a session message: plain string content or joined `text` parts.
fn message_text(message: &Value) -> String {
    match &message["content"] {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|part| part["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

fn preview(text: &str) -> String {
    one_line(text).chars().take(80).collect()
}

/// How many recent user messages the bare `/branch` picker lists (keys 1-9).
const BRANCH_CHOICES: usize = 9;

fn branch(shell: &mut Shell, app: &App, agent: &mut Agent<'_>, args: &str) -> Result<Step> {
    let turns = agent.session().branchable_user_messages();
    if turns.is_empty() {
        shell.note("Branch", "No user messages to branch from.");
        return Ok(Step::Done);
    }
    let n: usize = if args.is_empty() {
        // Newest first, so choice 1 is the most recent message, as `/branch 1` means.
        let labels: Vec<String> = turns
            .iter()
            .rev()
            .take(BRANCH_CHOICES)
            .enumerate()
            .map(|(index, (_, text))| format!("{}  {}", index + 1, preview(text)))
            .collect();
        let options: Vec<(&str, char)> = labels
            .iter()
            .enumerate()
            .map(|(index, label)| {
                let key = char::from_digit(index as u32 + 1, 10).unwrap_or(' ');
                (label.as_str(), key)
            })
            .collect();
        let mut body = "Choose the user message to rewind to (1 = most recent). Messages after it leave the conversation view; the old path is kept as a branch.".to_owned();
        if turns.len() > BRANCH_CHOICES {
            body.push_str(&format!(
                " Only the {BRANCH_CHOICES} most recent are listed; use /branch <n> for older ones."
            ));
        }
        let Some(choice) = shell.ask("Branch", &body, &options) else {
            return Ok(Step::Done);
        };
        choice + 1
    } else {
        match args.parse() {
            Ok(n) if (1..=turns.len()).contains(&n) => n,
            _ => {
                shell.note(
                    "Branch",
                    format!("Expected a message number from 1 to {}.", turns.len()),
                );
                return Ok(Step::Done);
            }
        }
    };
    let target = preview(&turns[turns.len() - n].1);
    let dropped = dropped_on_rewind(agent, n);
    let body = format!(
        "Rewind to: {target}\n{dropped} message{} will leave the conversation view. The old path is kept as a branch.",
        if dropped == 1 { "" } else { "s" }
    );
    if shell.ask("Branch", &body, &[("Cancel", 'n'), ("Rewind", 'r')]) != Some(1) {
        shell.note("Branch", "Rewind cancelled; the conversation is unchanged.");
        return Ok(Step::Done);
    }
    shell.poll_input_recovery(app);
    shell.prepare_input_session_change()?;
    agent.cancel_background_compaction();
    match super::branch::rewind(app, agent, n) {
        Ok(rewound) => {
            shell.show_session(agent.session());
            let mut body = format!(
                "rewound {n} turn(s), dropped {} message(s); old path kept as a branch\nat: {target}",
                rewound.dropped
            );
            if let Some(note) = rewound.note {
                body.push('\n');
                body.push_str(&note);
            }
            shell.note("Branch", body);
        }
        Err(error) => shell.note("Branch", format!("rewind: {error:#}")),
    }
    Ok(Step::Done)
}

fn label(shell: &mut Shell, agent: &mut Agent<'_>, args: &str) -> Result<Step> {
    match agent.session_mut().label_leaf(args) {
        Ok(_) if args.is_empty() => shell.note("Label", "Label cleared."),
        Ok(_) => shell.note(
            "Label",
            format!(
                "Labeled the latest message \"{}\". /tree shows it.",
                one_line(args)
            ),
        ),
        Err(error) => shell.note("Label", format!("{error:#}")),
    }
    Ok(Step::Done)
}

/// `/tree`: pick any user message or labeled entry of this session, including abandoned branches,
/// and continue from there. Nothing is deleted: the move appends a branch marker.
pub(in crate::app) fn tree(shell: &mut Shell, agent: &mut Agent<'_>) -> Result<Step> {
    let Some(id) = shell.pick_tree_node(agent.session())? else {
        return Ok(Step::Done);
    };
    agent.cancel_background_compaction();
    match agent.session_mut().navigate_to(&id) {
        Ok(nav) if !nav.moved => {
            shell.note("Tree", "Already there; the conversation is unchanged.")
        }
        Ok(nav) => {
            crate::collab::room::sync_host(agent.session());
            shell.show_session(agent.session());
            let mut body =
                "Moved the conversation here; the previous path is kept as a branch in /tree."
                    .to_owned();
            if let Some(text) = nav.prefill {
                if shell.composer.draft().trim().is_empty() {
                    shell.composer.set_draft(&text);
                    body.push_str("\nThe message is in the composer to edit and resend.");
                } else {
                    body.push_str(
                        "\nYour unsent draft is kept; the selected message was not loaded into the composer.",
                    );
                }
            }
            shell.note("Tree", body);
        }
        Err(error) => shell.note("Tree", format!("{error:#}")),
    }
    Ok(Step::Done)
}

/// Messages that leave the view when `n` user turns are rewound: from the n-th latest user message
/// to the end of the view.
fn dropped_on_rewind(agent: &Agent<'_>, n: usize) -> usize {
    let messages = agent.session().messages();
    messages
        .iter()
        .enumerate()
        .rev()
        .filter(|(_, message)| message["role"].as_str() == Some("user"))
        .nth(n.saturating_sub(1))
        .map_or(0, |(index, _)| messages.len() - index)
}

pub(crate) enum RetryPrompt {
    Replay(String),
    Continue,
}

impl RetryPrompt {
    pub(crate) fn into_text(self) -> String {
        match self {
            Self::Replay(text) => text,
            Self::Continue => "Continue the unfinished turn from the saved conversation. Use the existing tool results; do not repeat completed work.".into(),
        }
    }
}

/// A partial turn can end with committed tool work rather than the original user prompt.
pub(crate) fn failed_prompt(session: &Session) -> Result<RetryPrompt, &'static str> {
    let messages = session.messages();
    let Some(last) = messages.last() else {
        return Err("Nothing to retry: the session is empty.");
    };
    if last["role"] == "user" && last["dial_compaction_summary"] != true {
        return Ok(RetryPrompt::Replay(message_text(last)));
    }
    // A prior failed turn must not authorize continuing a newer, answered prompt.
    let summary = &session.control_state()["turn_summary"];
    if matches!(summary["outcome"].as_str(), Some("failed" | "interrupted"))
        && let Some(turn) = summary["checkpoint_turn"].as_u64()
        && let Some(prompt) = messages.iter().rev().find(|m| m["role"] == "user")
        && prompt["dial_checkpoint"]["turn"].as_u64() == Some(turn)
        && prompt["dial_checkpoint"]["session"].as_str() == Some(session.id())
    {
        return Ok(RetryPrompt::Continue);
    }
    Err("No failed turn: the last message is not an unanswered prompt.")
}

fn retry(shell: &mut Shell, app: &App, agent: &mut Agent<'_>) -> Result<Step> {
    let prompt = match failed_prompt(agent.session()) {
        Ok(text) => text,
        Err(reason) => {
            shell.note("Retry", reason);
            return Ok(Step::Done);
        }
    };
    if matches!(prompt, RetryPrompt::Continue) {
        return shell.run_turn(app, agent, &prompt.into_text());
    }
    if let Err(error) = crate::rewind::rewind_for_retry(agent) {
        shell.note("Retry", format!("rewind: {error:#}"));
        return Ok(Step::Done);
    }
    shell.show_session(agent.session());
    shell.run_turn(app, agent, &prompt.into_text())
}

fn session(shell: &mut Shell, app: &App, agent: &mut Agent<'_>, args: &str) -> Result<Step> {
    let (sub, rest) = args
        .split_once(char::is_whitespace)
        .map_or((args, ""), |(sub, rest)| (sub, rest.trim()));
    match sub {
        "" | "info" => {
            let session = agent.session();
            let path = session.path().map_or_else(
                || "not saved (in-memory session)".to_owned(),
                |path| {
                    let home = crate::config::paths::home_dir()
                        .map(|home| home.to_string_lossy().into_owned());
                    crate::ui::statusline::tilde(&path.display().to_string(), home.as_deref())
                },
            );
            let title = session.title();
            let title = if title.trim().is_empty() {
                "untitled (name it with /rename <title>)".to_owned()
            } else {
                title
            };
            shell.note(
                "Session",
                format!(
                    "id: {} · title: {title}\nfile: {path}\n/rename names it · /tree browses branches · /label bookmarks a message · /session delete removes it",
                    session.id(),
                ),
            );
        }
        "delete" => return delete_current(shell, app, agent),
        "pin" => return pin_account(shell, app, agent, rest),
        other => shell.note(
            "Session",
            format!("Unknown subcommand '{other}'. Usage: /session [info|delete|pin]"),
        ),
    }
    Ok(Step::Done)
}

fn login(shell: &mut Shell, app: &App, args: &str) -> Result<Step> {
    let user_dir = app.layout.user_dir.clone();
    if args.is_empty() {
        let lines: Vec<String> = oauth::flows()
            .map(|flow| {
                let state = if oauth::signed_in(&user_dir, flow.id) {
                    "signed in"
                } else {
                    "signed out"
                };
                format!("{}  {}  {state}", flow.id, flow.name)
            })
            .collect();
        shell.note(
            "Login",
            format!("Usage: /login <provider>\n{}", lines.join("\n")),
        );
        return Ok(Step::Done);
    }
    let Some(target) = oauth::flow(args) else {
        shell.note(
            "Login",
            format!("Unknown provider '{args}'. Run /login to list providers."),
        );
        return Ok(Step::Done);
    };
    if shell.auth_job.is_some() {
        shell.note("Login", "An authentication action is already running");
        return Ok(Step::Done);
    }
    let cancel = Arc::new(AtomicBool::new(false));
    let worker_cancel = Arc::clone(&cancel);
    let (send, receiver) = std::sync::mpsc::channel();
    let id = target.id;
    std::thread::spawn(move || {
        let ui = oauth::BannerInteraction { id };
        let _ = send.send(oauth::login(&user_dir, id, &ui, worker_cancel));
    });
    shell.auth_job = Some(AuthJob {
        label: target.name,
        receiver,
        cancel,
        lines: None,
        model: None,
    });
    shell.note(
        target.name,
        format!(
            "Waiting for {} sign-in in your browser; sign-in continues if you dismiss this message",
            target.name
        ),
    );
    Ok(Step::Done)
}

fn logout(shell: &mut Shell, app: &App, args: &str) -> Result<Step> {
    let user_dir = app.layout.user_dir.clone();
    if args.is_empty() {
        let lines: Vec<String> = oauth::flows()
            .filter(|flow| oauth::signed_in(&user_dir, flow.id))
            .map(|flow| format!("{}  {}", flow.id, flow.name))
            .collect();
        let body = if lines.is_empty() {
            "No signed-in providers.".to_owned()
        } else {
            format!("Usage: /logout <provider>\n{}", lines.join("\n"))
        };
        shell.note("Logout", body);
        return Ok(Step::Done);
    }
    let Some(target) = oauth::flow(args) else {
        shell.note(
            "Logout",
            format!("Unknown provider '{args}'. Run /logout to list signed-in providers."),
        );
        return Ok(Step::Done);
    };
    // A sign-in still waiting for its callback must not publish a grant after sign-out. Dropping
    // the job cancels it.
    if shell
        .auth_job
        .as_ref()
        .is_some_and(|job| job.label == target.name)
    {
        shell.auth_job.take();
    }
    let text = match oauth::sign_out(&user_dir, target.id) {
        Ok(message) => message,
        Err(error) => format!("error: {error:#}"),
    };
    shell.note(target.name, text);
    Ok(Step::Done)
}

fn stats_command(shell: &mut Shell, app: &App, args: &str) -> Result<Step> {
    let mut port = None;
    let mut range = Vec::new();
    let mut tokens = args.split_whitespace();
    while let Some(token) = tokens.next() {
        match token {
            "--port" => {
                let value = tokens.next().context("--port needs a value")?;
                port = Some(
                    value
                        .parse::<u16>()
                        .context("--port must be a port number")?,
                );
            }
            "--host" => bail!("--host is not supported: the stats dashboard binds 127.0.0.1 only"),
            other => range.push(other),
        }
    }
    let user_dir = app.layout.user_dir.clone();
    if let Some(port) = port {
        let listener = stats::server::bind_loopback(port)?;
        let address = listener.local_addr()?;
        let serve_dir = user_dir;
        std::thread::spawn(move || {
            let _ = stats::server::serve_listener(listener, serve_dir);
        });
        shell.note("Stats", format!("Dashboard: http://{address}"));
        return Ok(Step::Done);
    }
    let report = stats::ReportRange::parse(&range.join(" "))?.report(&user_dir)?;
    shell.note("Stats", stats::render_text(&report));
    Ok(Step::Done)
}

/// The same persisted report as `/stats <range>`; no provider requests or runtime counters.
pub(in crate::app) fn stats_overlay(
    app: &App,
    range: &str,
) -> Result<crate::ui::overlay::stats::StatsOverlay> {
    let report = stats::ReportRange::parse(range)?.report(&app.layout.user_dir)?;
    Ok(crate::ui::overlay::stats::StatsOverlay::new(stats_tabs(
        &report,
    )))
}

fn stats_tabs(report: &stats::Report) -> Vec<(&'static str, String)> {
    let o = &report.overall;
    let s = &report.sessions;
    let tokens = format!(
        "Recorded cross-session tokens\nInput: {}\nOutput: {}\nCache read: {}\nCache write: {}\nReasoning: {}\nRequests with complete usage: {} / {}\nCounts reflect recorded provider reports, not quota limits.",
        o.input, o.output, o.cache_read, o.cache_write, o.reasoning, o.reported, o.requests,
    );
    let sessions = format!(
        "Synced session transcripts\nSessions: {}\nProjects: {}\nUser messages: {}\nAssistant messages: {}\nTool calls: {}\nActive time: {} ms\nActive time is the first-to-last entry span, not model latency.",
        s.sessions, s.projects, s.user_messages, s.assistant_messages, s.tool_calls, s.active_ms,
    );
    let mut tools = String::from("Tools timed at runtime\n");
    for tool in &report.by_tool {
        tools.push_str(&format!(
            "{}: {} calls · {} · {} ms total\n",
            tool.tool, tool.calls, tool.error_breakdown, tool.duration_ms
        ));
    }
    if report.by_tool.is_empty() {
        tools.push_str("No timed tool calls recorded.\n");
    }
    tools.push_str("\nTool calls in synced transcripts (includes older history)\n");
    for tool in &report.transcript_tools {
        tools.push_str(&format!("{}: {}\n", tool.name, tool.count));
    }
    vec![
        ("Usage / cost", stats::render_text(report)),
        ("Tokens", tokens),
        ("Sessions", sessions),
        ("Tools", tools),
    ]
}

#[cfg(test)]
mod relocation_tests;

#[cfg(test)]
mod stats_tests;
