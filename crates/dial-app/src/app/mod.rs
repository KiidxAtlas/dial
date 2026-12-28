//! Interactive controller: owns the terminal, the conversation view, the composer and the overlays, and
//! runs agent turns. Rendering is inline (scrollback-native, see `ui::term`): finished messages are
//! committed to the terminal's own scrollback, and only the live tail and the composer are repainted.
//!
//! Configuration is never edited here. Overlays emit semantic events (`OverlayEvent`); this module
//! persists them through `settings_store` (which validates the merged configuration before writing),
//! reloads the effective config, and applies the result at a safe boundary. External edits retain
//! last-good layers on failure; changes found during a turn are staged. Adoption rebuilds the
//! immutable agent configuration around the same session, task list, permissions and cost.

mod commands;
pub(crate) mod direct_image;
pub(crate) use commands::AgentReviewer;
pub(crate) use commands::contract_kickoff;
pub(crate) use commands::extensions::{mcp_scope_in, valid_server_name};
pub(crate) use commands::{cleanse_args, cleanse_run};

use crate::app::bridge::Bridge;
use crate::app::core::App;
use crate::app::display::short;
use crate::app::drive::{Step, drive};
use crate::app::overlay::auth::AuthJob;
use crate::app::overlay::{Which, start_streaming_job};
use crate::app::selection::{reasoning_changes, reasoning_profile, thinking_label};
use crate::app::shell::Shell;
use crate::config::paths::Layout;
use crate::config::types::Config;
use crate::storage::session::Session;
use anyhow::Result;

mod command_registry;
#[cfg(test)]
pub(crate) use command_registry::command_names;
pub(crate) use command_registry::{discoverable_commands, expand_prompt_command, prompt_commands};
/// Extension rows (configured and curated MCP servers, skill packages) for `dial rpc`.
pub(crate) use commands::extensions_browser::{
    run_and_save as extensions_run_and_save, snapshot as extensions_snapshot,
};
/// Engine owners shared by slash commands and `dial rpc` methods.
pub(crate) use commands::session::{
    MoveOutcome, RetryPrompt, failed_prompt, finish_relocation, move_session_checked,
    relocation_target,
};
pub(crate) use commands::workspace::{add_workspace_dir, remove_workspace_dir};
mod completions;
pub(crate) use display::config_key;
pub(crate) mod improve_view;
mod overlay;
pub(crate) mod presets;
mod print_attachments;
pub(crate) use print_attachments::{PreparedTurn, prepare_attached_turn};
pub(crate) mod restore;
mod runtime;
use runtime::{bridge, core, drive, notices, panel, replay};
mod support;
pub(crate) use selection::{main_thinking_changes, model_settings_profile};
pub(crate) use support::git;
pub(crate) use support::suggestion;
use support::{clipboard, discovery, display, learning, resources, selection};
mod shell;
pub(crate) use commands::extensions::tools_report;
pub(crate) use commands::session_info_text;
pub(crate) use shell::command::session_cost_text;
pub(crate) use shell::context_decision::render_compaction_preflight;
pub(crate) use shell::context_decision::render_context;
/// Saved unsent terminal input of a deleted session, shared with `delete_session` in `dial rpc`.
pub(crate) use shell::remove_saved_input;
pub(crate) use shell::turn_report::outcome as recorded_turn_outcome;
mod side;

/// How long a `!command` may run when its caller names no limit.
pub(crate) const USER_SHELL_TIMEOUT_SECS: u64 = 120;
/// The longest limit a caller may ask for, long enough for an ordinary test suite.
pub(crate) const USER_SHELL_MAX_TIMEOUT_SECS: u64 = 600;

pub struct Options {
    pub session: Option<Session>,
    pub prompt: String,
    /// `--restore`: rebind the resumed session's interrupted workers before the user takes control.
    pub restore: bool,
    /// Command-line flag overrides, layered on top of the config files every time the config is reloaded.
    pub overlay: toml::Table,
    /// CLI launch overrides (`--tools`, `--skills`, system prompt, `--max-time`) applied to every agent in this process.
    pub launch: crate::agent::modes::Launch,
    /// `--add-dir`: extra workspace roots added to every agent in this process.
    pub add_dirs: Vec<std::path::PathBuf>,
    /// Startup mode flags; `drive` applies them to the first agent.
    pub mode_flags: crate::cli::mode_flags::ModeFlags,
}

/// Run the scrollback-native terminal interface.
pub fn run_interactive(layout: Layout, config: Config, options: Options) -> Result<()> {
    let mut app = App::new(
        layout,
        config,
        options.overlay,
        options.launch,
        options.add_dirs,
        options.mode_flags,
    )?;
    // Servers connect while the terminal and home screen are set up; the first agent adopts them.
    crate::tools::integrations::mcp::prefetch(&app.config);
    #[cfg(unix)]
    let startup_prompt = options.prompt.clone();
    let mut shell = Shell::new(&app, options.prompt)?;
    let outcome = drive(&mut app, &mut shell, options.session, options.restore);
    crate::app::commands::maintenance::stop_relay();
    let resume = shell.finish();
    crate::stats::sync_after_session(&app.config);
    #[cfg(unix)]
    if shell.restart_requested && outcome.is_ok() {
        let launch: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
        let launch = crate::agent::modes::relaunch::without_prompt(&launch, &startup_prompt);
        let args = crate::agent::modes::relaunch::relaunch_args(&launch, resume.as_deref());
        crate::telemetry::shutdown();
        return Err(crate::agent::modes::relaunch::exec(&args).into());
    }
    if let Some(id) = resume {
        eprintln!("dial: session {} · continue with `dial -c`", short(&id));
    }
    outcome
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod retry_notice_tests;

#[cfg(test)]
mod group_digits_tests;

#[cfg(test)]
mod command_registry_tests;
