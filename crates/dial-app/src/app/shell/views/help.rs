//! Help text and the queue of commands typed while a turn is busy.

#[cfg(test)]
use crate::app::command_registry::{DuringTurn, during_turn};
use crate::app::command_registry::{command_entries, turn_help};
use crate::app::shell::Shell;
use crate::ui::composer::{CommandEntry, CommandKind};
use crate::ui::keys::Action;

/// One owner for topic names, documentation destinations and the introduction shown in chat.
const HELP_TOPICS: &[(&str, &str, &str)] = &[
    (
        "composer",
        "docs/terminal-composer.md#composer-and-transcript",
        "Write, paste and edit drafts without losing your place; understand the launch screen, transcript and status line.",
    ),
    (
        "command-reference",
        "docs/terminal-commands.md#commands-and-help",
        "Find actions through the goal-first palette, slash completion and command help.",
    ),
    (
        "shortcuts",
        "docs/terminal-shortcuts.md#keyboard-shortcuts",
        "Find the active keys, edit bindings and handle terminal-specific keyboard differences.",
    ),
    (
        "sessions",
        "docs/terminal-sessions.md#sessions-and-history",
        "Resume, search, branch, share and move conversations while preserving their recorded history.",
    ),
    (
        "models",
        "docs/terminal-models.md#models-and-roles",
        "Keep model selection, roles, favorites, downloads and per-model tuning together in the Models panel.",
    ),
    (
        "settings",
        "docs/terminal-settings.md#settings",
        "Search configuration, choose storage scope and review setup presets before saving.",
    ),
    (
        "turns",
        "docs/terminal-turns.md#turns-steering-and-review",
        "Steer running work, queue follow-ups and review recorded outcomes without confusing history with fresh verification.",
    ),
    (
        "terminal",
        "docs/terminal-integration.md#terminal-integration",
        "Use terminal links, titles, progress signals and the optional live side pane.",
    ),
    (
        "stop-scopes",
        "docs/terminal-turns.md#turns-steering-and-review",
        "Stop scope — reading this page stops nothing.\n\nCurrent answer: use the Interrupt key shown in /hotkeys. It requests a stop at the next safe point, not rollback. The agent also requests cancellation of its live workers and side questions when it observes that interruption; do not use it to stop only one worker. An admitted file mutation may finish.\n\nIndividual worker: open /workers, inspect the worker, then use its cancellation control (or /cancel <id>). Cancellation is requested for that worker; the main answer and other workers continue. Already completed edits and external effects remain.\n\nSession-owned shell jobs: open /processes to inspect jobs and output before explicitly killing a selected job. Interrupting an answer or a bg wait does not kill these background processes. They remain managed by bg until explicitly killed, finished, or their owning tool/session ends. Stopping one job does not stop the answer or other jobs.\n\nPersistent jobs: Unix bg jobs started with persist=true survive session exit/restarts until completion, explicit persistent kill, or their lifetime expires. Use bg list/output with persist=true to inspect them, and bg kill with persist=true and the exact name to stop one; ordinary session-job controls are not the persistent-job owner. Scheduled/learning work has separate controls in /activity and /learn; stopping an answer does not disable future scheduling.\n\nStopping is cooperative, not proof that every effect ceased immediately. Inspect results before retrying; no stop action promises to undo files, network requests or other external effects.",
    ),
    (
        "undo-meanings",
        "docs/terminal-turns.md#turns-steering-and-review",
        "Undo meanings — reading this page changes nothing.\n\nReview files first: /review files opens the checkpoint review owner. Inspect recorded changes and choose any revert there; existing overlap warnings and confirmations still apply.\n\nFiles only: /undo files [n] restores recorded file checkpoints from the latest n checkpoint turns, default 1. It keeps conversation history. This private-terminal command executes a restore, not a preview.\n\nFiles and conversation: /undo [n] restores the checkpoints linked to the selected conversation turns, then rewinds history. It keeps the conversation when restoration reports incomplete work; files may already be partly restored.\n\nConversation only: /branch (alias /rewind) opens the message picker; confirm the selected rewind there. It changes the active conversation path, retaining the abandoned branch, but does not restore files or reverse completed tool effects.\n\nSettings inheritance: open /settings and inspect the selected scope and source. Removing an override removes that scope's saved value so the lower-precedence value is inherited (or the built-in default is used). This is not file rollback or conversation rewind, and is not necessarily a reset to the built-in value. Higher-precedence overrides may still win. Saving and adopting agent settings can happen at different boundaries.\n\nCheckpoint limits: only captured file writes are recoverable, within checkpoint workspace roots. Arbitrary shell writes and external effects are not guaranteed to be captured. Missing checkpoints, changed files, overlapping writers and partial restore warnings require inspection. None of these actions promises to undo network requests, processes, commits, remote services or other external side effects. Stop conflicting work and review the owner's warnings before restoring.",
    ),
    (
        "context-cleanup",
        "docs/agent-loop.md#context-maintenance",
        "Make room in the context — reading this page changes nothing.\n\nSee what fills it: /context.\n\n/compact [focus]: summarize older conversation. Dial picks the method; add soft, remote, snapcompact, handoff or shake to choose one.\n\n/handoff [focus]: the same as /compact handoff. Replaces older conversation with a handoff document, in this session.\n\n/shake: the same as /compact shake. Replaces archived tool results with references and writes no summary.\n\nThese three show a preview and ask before changing anything.\n\n/fresh: does not free context. It resets the provider's stream so the next request starts a new chain; the conversation is unchanged.\n\nTo start over instead, use /new.",
    ),
    (
        "branching",
        "docs/terminal-sessions.md#sessions-and-history",
        "Go back or try another path — reading this page changes nothing.\n\n/fork: copy this conversation into a new session and continue there. The original session stays as it was.\n\n/branch [n]: go back to an earlier message in this session, after confirming. The path you leave is kept. Files do not change.\n\n/tree: browse the paths in this session. /tree forks browses sessions made by /fork.\n\n/undo [n]: restore recorded file changes and rewind the conversation. /undo files keeps the conversation.\n\nFork and branch share your working files. For separate files, use /wt create.",
    ),
    (
        "sharing",
        "docs/terminal-commands.md#hubs-and-panels",
        "Share or save this session — reading this page shares nothing.\n\nSend a link: /share upload.\n\nRead it elsewhere: /export [path] writes Markdown; add --html for a web page. /share copy copies the last answer.\n\nMove or back it up: /pack [path] writes an archive with side history, workers and artifacts.\n\nReport a problem: /anonymize writes an anonymized copy. /dump writes the transcript to a file; /dump anon anonymizes it. Read either one before you send it.\n\nInspect it yourself: /trace opens the session in the stats dashboard.",
    ),
    (
        "worker-commands",
        "docs/terminal-commands.md#hubs-and-panels",
        "Work with workers — reading this page starts and stops nothing.\n\n/worker <message>: start independent work, even while a turn runs.\n\n/workers (or /agents): open the panel with status and results. Message or stop a worker there.\n\n/message <id> <text> and /cancel <id>: the same two actions without opening the panel.\n\n/agents definitions: list the agent types you can use.\n\nBackground shell processes are separate: use /processes. For what Stop covers, see /help stop-scopes.",
    ),
    (
        "everyday",
        "docs/everyday.md",
        "Start, steer, review, undo and resume everyday work in Dial.",
    ),
    (
        "tools",
        "docs/tools.md",
        "Browse tools, safety boundaries and context sources.",
    ),
    (
        "setup",
        "docs/setup.md",
        "Configure optional capabilities and inspect missing dependencies.",
    ),
];

/// Project the canonical topic metadata into the optional palette mode.
pub(in crate::app::shell) fn palette_topics() -> Vec<crate::ui::overlay::palette::UnifiedEntry> {
    use crate::ui::overlay::palette::{UnifiedEntry, UnifiedKind};
    HELP_TOPICS
        .iter()
        .map(|(name, path, introduction)| UnifiedEntry {
            kind: UnifiedKind::Help,
            label: (*name).into(),
            description: format!(
                "{} · {path}",
                introduction.lines().next().unwrap_or_default()
            ),
            command: format!("help {name}"),
            session: None,
        })
        .collect()
}

#[cfg(test)]
mod tests;

/// Topic help is plain text: no editor, model request or runtime dependency on a source checkout.
pub(in crate::app::shell) fn topic_help(topic: &str) -> Option<String> {
    HELP_TOPICS.iter().find_map(|(name, path, introduction)| {
        topic
            .eq_ignore_ascii_case(name)
            .then(|| format!("{path}\n\n{introduction}"))
    })
}

/// Keep command usage first, including when the same name also identifies a guide.
fn command_help(name: &str) -> Option<String> {
    let spec = crate::ui::command_surface::command_spec(name)?;
    let mut text = format!("/{}", spec.name);
    if !spec.usage.is_empty() {
        text.push(' ');
        text.push_str(spec.usage);
    }
    text.push_str(&format!("\n\n{}", spec.description));
    if spec.name == "goal" {
        text.push_str(
            "\n\nStart: /goal set <objective>. Type /goal to see the current goal.\n\n\
             Use /goal guided <idea> to start an interview before setting a goal, or \
             /goal contract <task> to start a task with constraints and checkable deliverables.",
        );
    }
    if let Some(cli) = spec.cli {
        text.push_str(&format!("\n\nalso: dial {cli}"));
    }
    if let Some(note) = spec.note {
        text.push_str(&format!("\n\n{note}"));
    }
    if let Some(guide) = topic_help(spec.name)
        .or_else(|| spec.aliases.iter().find_map(|alias| topic_help(alias.name)))
    {
        text.push_str("\n\n");
        text.push_str(&guide);
    }
    Some(text)
}

/// The one-line usage of a built-in command, from the metadata `/help <command>` shows.
pub(in crate::app::shell) fn usage_line(name: &str) -> String {
    match crate::ui::command_surface::command_spec(name) {
        Some(spec) if !spec.usage.is_empty() => format!("Usage: /{} {}", spec.name, spec.usage),
        Some(spec) => format!("Usage: /{}", spec.name),
        None => format!("Usage: /{name}"),
    }
}

fn topic_index() -> String {
    let names: Vec<_> = HELP_TOPICS.iter().map(|(name, ..)| *name).collect();
    format!("/help <topic>: {}.", names.join(", "))
}

impl Shell {
    pub(in crate::app::shell) const SEARCH_USAGE: &str = "Search past sessions in this project.\nUsage: /search <words>\nExample: /search parser error\nUse /search to reopen results, /search more to load more, or /search back to return after opening a hit.";

    pub(in crate::app) fn help_response(&self, args: &str) -> String {
        match args.trim() {
            "all" => self.help_text(true),
            "" | "text" => self.help_text(false),
            query => {
                let name = query.trim_start_matches('/').to_ascii_lowercase();
                command_help(&name).or_else(|| topic_help(&name)).unwrap_or_else(|| {
                    format!("No matching built-in command or help topic. Use /help to search actions or /help commands for custom commands.\n\n{}", topic_index())
                })
            }
        }
    }

    /// `/help`: how to start, then keys, then turn behaviour, then every command. Rows are
    /// `name  description` pairs so the transcript lays them out as aligned columns.
    pub(in crate::app::shell) fn help_text(&self, all: bool) -> String {
        const LEFT: usize = 24;
        let row = |left: &str, right: &str| format!("  {left:<LEFT$}  {right}");
        let palette = self.keys.label(Action::CommandPalette);
        let mut lines = vec![
            "Getting started".to_owned(),
            row(
                "Type and press Enter",
                "ask for anything: explain, fix, build, review",
            ),
            row(
                "/goal set <objective>",
                "keep working toward a session goal",
            ),
            row("/", "open the command menu; keep typing to filter"),
            row(&palette, "search slash commands"),
            row("@path", "attach a file to the message"),
            row(
                "!command",
                "run a shell command yourself; output joins the conversation",
            ),
            row("!!command", "run a shell command without adding its output"),
            String::new(),
            "Keys".to_owned(),
        ];
        for action in [
            Action::CommandPalette,
            Action::ModelSelect,
            Action::ProviderSetup,
            Action::Settings,
            Action::HistorySearch,
            Action::Newline,
            Action::ToolsExpand,
            Action::ApprovalCycle,
            Action::DisplayReset,
            Action::EditExternal,
            Action::Interrupt,
            Action::Exit,
        ] {
            lines.push(row(&self.keys.label(action), action.describe()));
        }
        lines.push(row("/hotkeys", "view and rebind every shortcut"));
        lines.push(String::new());
        lines.push("While a turn is running".to_owned());
        lines.push(row(
            &self.keys.label(Action::Submit),
            &self.composer.busy_send_hint(),
        ));
        lines.push(row(
            &self.keys.label(Action::FollowUp),
            "queue a follow-up for when the turn ends",
        ));
        lines.push(row(
            &self.keys.label(Action::SelectUp),
            "edit the last queued message (Esc cancels the edit)",
        ));
        lines.push(row(
            "Stops the turn",
            &turn_help(true)
                .iter()
                .map(|name| format!("/{name}"))
                .collect::<Vec<_>>()
                .join(" "),
        ));
        lines.push(row(
            "Runs at once",
            &turn_help(false)
                .iter()
                .map(|name| format!("/{name}"))
                .collect::<Vec<_>>()
                .join(" "),
        ));
        lines.push(row(
            &format!("/model or {}", self.keys.label(Action::ModelSelect)),
            "all model panels open now; saved choices apply after the turn",
        ));
        lines.push(row(
            "/model restart",
            "unavailable while busy; never stops inference",
        ));
        lines.push(row("Anything else", "runs when the turn finishes"));
        // Commands, grouped the same way as the action palette. Advanced sections stay folded
        // unless asked for, so the first screen of help is about everyday work.
        use crate::ui::command_surface::{Category, category, expert_workflow};
        let entries = command_entries(&self.commands, &self.skills);
        let command_row = |entry: &CommandEntry| -> String {
            let name = format!("/{}", entry.name);
            let description = crate::ui::command_surface::command_spec(&entry.name)
                .and_then(|spec| spec.cli)
                .map_or_else(
                    || entry.description.clone(),
                    |cli| format!("{} · also: dial {cli}", entry.description),
                );
            match &entry.args_hint {
                Some(hint) if name.len() + 1 + hint.len() <= LEFT => {
                    row(&format!("{name} {hint}"), &description)
                }
                Some(hint) => format!(
                    "{}\n{}",
                    row(&name, &description),
                    row("", &format!("Usage: {name} {hint}"))
                ),
                None => row(&name, &description),
            }
        };
        let mut folded = Vec::new();
        for section in Category::ALL {
            let members: Vec<&CommandEntry> = entries
                .iter()
                .filter(|entry| {
                    entry.kind == CommandKind::Builtin
                        && !expert_workflow(&entry.name)
                        && category(&entry.name) == section
                })
                .collect();
            if members.is_empty() {
                continue;
            }
            if section.advanced() && !all {
                folded.push(format!("{} ({})", section.title(), members.len()));
                continue;
            }
            lines.push(String::new());
            lines.push(section.title().to_owned());
            lines.extend(members.into_iter().map(command_row));
        }
        let expert: Vec<_> = entries
            .iter()
            .filter(|entry| entry.kind == CommandKind::Builtin && expert_workflow(&entry.name))
            .collect();
        if !expert.is_empty() {
            if all {
                lines.push(String::new());
                lines.push("Expert workflows".to_owned());
                lines.extend(expert.into_iter().map(command_row));
            } else {
                folded.push(format!("Expert workflows ({})", expert.len()));
            }
        }
        let custom: Vec<&CommandEntry> = entries
            .iter()
            .filter(|entry| entry.kind != CommandKind::Builtin)
            .collect();
        if !custom.is_empty() {
            lines.push(String::new());
            lines.push("Your commands and skills".to_owned());
            lines.extend(custom.into_iter().map(command_row));
        }
        if !folded.is_empty() {
            lines.push(String::new());
            let search = if palette.is_empty() {
                String::new()
            } else {
                format!(" {palette} searches everything.")
            };
            lines.push(format!(
                "More commands in {}. /help all lists them;{search}",
                folded.join(" and ")
            ));
        }
        lines.push(String::new());
        lines.push(topic_index());
        lines.push("/sessions browses all sessions; Ctrl+T opens this session's branches and labels. /sessions branch rewinds; /sessions label bookmarks a message; /sessions fork copies the conversation.".into());
        lines.push("/review offers AI review or keep/revert files; /review files opens checkpoint review directly. /undo files restores files without removing conversation turns.".into());
        lines.push("/todo inspects Plan and Progress tabs. /btw browses side questions. /help commands lists custom commands.".into());
        lines.push(
            "/reload re-reads settings, commands, skills and themes from disk (files are also checked every two seconds; invalid edits keep the last good settings).".into(),
        );
        lines.join("\n")
    }

    /// Commands whose purpose is to end or replace what the running turn is doing, so typing one during a turn
    /// stops it. Every other command leaves the turn alone: it runs at once or right after the turn.
    #[cfg(test)]
    pub(in crate::app) fn stops_turn(line: &str) -> bool {
        let name = line
            .trim()
            .trim_start_matches('/')
            .split_whitespace()
            .next()
            .unwrap_or("");
        during_turn(name, "") == DuringTurn::Stop
    }

    /// Bare `/queue` opens Activity. Text actions resolve one current row or picker handle.
    pub(in crate::app) fn queue_command(&mut self, args: &str) {
        let mut words = args.split_whitespace();
        let (Some(action @ ("edit" | "remove" | "send" | "up" | "down")), Some(target), None) =
            (words.next(), words.next(), words.next())
        else {
            self.note(
                "Queue",
                "Use /queue edit, remove, send, up or down with a message number. Queue unchanged.",
            );
            return;
        };
        let index = if let Some(handle) = target.strip_prefix('@') {
            handle
                .parse()
                .ok()
                .and_then(|id| self.composer.queued_index(id))
        } else {
            target
                .parse::<usize>()
                .ok()
                .and_then(|n| n.checked_sub(1))
                .filter(|&i| i < self.composer.queued_count())
        };
        let Some(index) = index else {
            self.note(
                "Queue",
                "No matching queued message. Queue unchanged; reopen /queue.",
            );
            return;
        };
        if action == "remove" {
            self.composer.remove_queued(index);
            self.note("Queue", "Removed only the selected queued message.");
        } else if action == "send" {
            self.send_queued(index);
        } else if matches!(action, "up" | "down") {
            let text = match self.composer.move_queued(index, action == "up") {
                Some(to) => format!("Message {} is now number {}.", index + 1, to + 1),
                None if action == "up" => "That message is already first.".to_owned(),
                None => "That message is already last.".to_owned(),
            };
            self.note("Queue", text);
        } else if self.composer.edit_queued(index) {
            self.note("Queue", "Message moved to the composer for editing. Your other queued messages are unchanged.");
        } else {
            self.note(
                "Queue",
                "Draft kept. Finish or cancel the current draft before editing a queued message.",
            );
        }
    }

    /// Working: redirect the current turn with the message at its next step. Idle: send it next.
    fn send_queued(&mut self, index: usize) {
        if self.composer.is_busy() {
            if self.composer.steer_queued(index) {
                self.note(
                    "Queue",
                    "Sending to the current turn after its current step. Other queued messages are unchanged.",
                );
            } else {
                self.note(
                    "Queue",
                    "Not sent; the queue is unchanged. Release recovered input with /draft resume, or wait for pending steers.",
                );
            }
        } else if let Some(text) = self.composer.take_queued(index) {
            self.deferred.push_front(text);
        } else {
            self.note("Queue", "Not sent; the queue is unchanged.");
        }
    }
}
