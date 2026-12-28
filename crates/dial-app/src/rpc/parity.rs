//! Where each slash command lives for an RPC client. Every declared command is classified here,
//! and a test fails when a new command is added without a classification, so a GUI always
//! knows whether to call a method, render the feature itself, or tell the user it is terminal-only.
//! `get_available_commands` reports the classification next to each command as `rpc`.
use serde_json::{Value, json};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Parity {
    /// The command's engine operation is this RPC method.
    Method(&'static str),
    /// Presentation the client owns (panels, themes, keys, clipboard, its own process).
    Client(&'static str),
    /// Only the terminal serves it today; the reason says why or what to use instead.
    Terminal(&'static str),
}

impl Parity {
    pub(super) fn json(self) -> Value {
        match self {
            Self::Method(method) => json!({"surface":"method","method":method}),
            Self::Client(reason) => json!({"surface":"client","reason":reason}),
            Self::Terminal(reason) => json!({"surface":"terminal","reason":reason}),
        }
    }
}

const PRESENTATION: &str = "presentation the client renders itself";
const PANEL: &str = "terminal panel or workflow; not an RPC method yet";
const LEARNING: &str = "learning and evaluation tooling runs from the terminal or the `dial` CLI";
const COLLAB: &str =
    "relay administration remains terminal-only; use collaboration_status for room metadata";

/// The RPC surface of the canonical command `name`; `None` for a command not classified yet.
pub(super) fn parity(name: &str) -> Option<Parity> {
    use Parity::{Client, Method, Terminal};
    Some(match name {
        "worker" => Method("task_start"),
        "workers" | "agents" => Method("task_status"),
        "message" => Method("task_message"),
        "cancel" => Method("task_cancel"),
        "processes" => Method("list_jobs"),
        "benchmark" => Method("benchmark"),
        "undo" => Method("undo"),
        "model" | "switch" => Method("set_model"),
        "effort" => Method("set_thinking"),
        "settings" => Method("get_settings"),
        "model-settings" => Method("set_model_setting"),
        "set" | "roles" | "profile" => Method("set_setting"),
        "reload" => Method("apply_settings"),
        "new" => Method("new_session"),
        "usage" => Method("usage"),
        "sessions" => Method("list_sessions"),
        "search" => Method("search_sessions"),
        "fork" => Method("fork_session"),
        "rename" => Method("rename"),
        "export" => Method("export"),
        "plan" => Method("plan"),
        "cost" | "context" | "tools" | "status" | "session" => Method("session_panel"),
        "compact" => Method("compact"),
        "memory" => Method("memory"),
        "commands" => Method("get_available_commands"),
        "approval" => Method("set_approval"),
        "permissions" => Method("list_permission_rules"),
        "add-dir" => Method("add_dir"),
        "remove-dir" => Method("remove_dir"),
        "dirs" => Method("list_dirs"),
        "delete" => Method("delete_session"),
        "pin" => Method("pin_session"),
        "retry" => Method("retry"),
        "login" => Method("login"),
        "logout" => Method("logout"),
        "extensions" | "marketplace" => Method("extension_action"),
        "mcp" => Method("list_mcp_servers"),
        "exit" => Method("shutdown"),
        "checks" => Method("list_checks"),
        "evidence" => Method("evidence"),
        "policy" => Method("policy"),
        "reliability" => Method("reliability"),
        "code-history" => Method("code_history"),
        "stats" => Method("stats"),
        "skills" => Method("list_skills"),
        "archive" => Method("archive"),
        "pack" => Method("pack_session"),
        "branch" => Method("branch_session"),
        "label" => Method("label_session"),
        "move" => Method("move_session"),
        "schedule" => Method("list_schedules"),
        "btw" => Method("side_thread"),
        "handoff" | "shake" => Method("compact"),
        "goal" => Method("goal"),
        "seance" => Method("seance"),
        "compute" => Method("compute_status"),
        "join" => Method("collaboration_join"),
        "leave" => Method("collaboration_leave"),
        "collab" => Method("collaboration_start"),
        "mode" => Client("mode navigation hub; use get_modes, set_mode and set_approval"),
        "drafter" | "advisor" | "external-thinking" | "fast" | "slow" | "extended-context" => {
            Method("set_mode")
        }
        "activity" | "controls" | "help" | "theme" | "hotkeys" | "copy" | "queue" | "draft"
        | "attachments" | "watch" => Client(PRESENTATION),
        "restart" => Client("restart the `dial rpc` process; `resume` reopens the session"),
        "inbox" => Client("session notifications collected and marked read by the frontend"),
        // `/computer on|off` is a set_setting `integrations` write followed by apply_settings.
        "computer" => Method("computer_status"),
        "tree" => Method("session_tree"),
        "doctor" => Method("doctor"),
        "changelog" => Method("changelog"),
        "setup" => Terminal("interactive repair and setup flows; use `dial doctor`"),
        "update" => Terminal("installs a new binary; use `dial update`"),
        "providers" => Method("auth_providers"),
        "commit" | "git" => Method("git_panel"),
        // `/image settings` reads `image_settings` and writes `set_setting`.
        "image" => Method("generate_image"),
        // `create_worktree` and `remove_worktree` change them; `move_session` is `/wt switch`.
        "wt" => Method("list_worktrees"),
        "changes" => Method("list_changes"),
        "understanding" => Method("project_understanding"),
        "experience" => Method("project_experience"),
        "learn" => Client(
            "learning navigation hub; use learning_status, research_action and training_action",
        ),
        "improve" | "steering" | "laya" => Method("learning_status"),
        "weights" | "autoresearch" => Terminal(LEARNING),
        "peers" => Method("list_peers"),
        // `/ssh add|remove` and hook edits are `set_setting`/`reset_setting` writes.
        "hooks" => Method("list_hooks"),
        "ssh" => Method("ssh_hosts"),
        "relay" => Terminal(COLLAB),
        "accounts" => Method("auth_accounts"),
        "share" => Method("share_session"),
        "dump" | "trace" | "anonymize" => Method("session_diagnostic"),
        "todo" => Method("work_plan"),
        "fresh" => Method("reset_provider_stream"),
        "plan-review" => Method("review_plan"),
        "review" => Method("review"),
        "loop" => Method("loop_condition"),
        "security" => Method("security_scan"),
        "modelpreset" => Terminal(PANEL),
        "debug" => Terminal(
            "terminal panel; use `diagnostic_report` for `/debug report` and `session_diagnostic` for a dump or transcript",
        ),
        "gc" => Terminal("terminal panel; use `dial dev gc`"),
        "images" => Terminal("terminal panel; use `dial images`"),
        "cleanse" => Method("cleanse"),
        "rule" => Method(super::rule_author::METHOD),
        _ => return None,
    })
}

#[cfg(test)]
mod tests;
