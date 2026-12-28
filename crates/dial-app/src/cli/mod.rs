//! Reusable flag resolution and subcommands for the binary's dispatcher.
//!
//! `app/commands/` owns private interactive slash-command handlers. CLI subcommand and
//! flag logic lives here instead. Binary-only benchmark, improvement and update handlers
//! live in the root package's `src/cmd/`, not in this library module's public API.

mod commands;
pub use commands::{
    annotate, anonymize, browser_relay, commit, config_models, edit_bench, gc, images, lsp,
    models_recommend,
};
mod flags;
pub use flags::{cli_modes, mode_flags, model_flags, model_scope, session_flags, tool_flags};
pub mod fuzzy_match;
pub mod launch;
mod ops;
pub use ops::{provider_batches, ps, review, rules, search, session_import, watch};
pub mod out;
pub mod print_output;
pub mod run;
pub mod session_ref;
pub mod stats;

/// `--help` sections shared by the root command and the flattened flag groups. Global flags keep
/// their section in every subcommand's help, so a subcommand's own options stay listed first.
pub mod help_heading {
    pub const RUN: &str = "Running a prompt";
    pub const SESSIONS: &str = "Sessions";
    pub const MODEL: &str = "Model and provider";
    pub const SAFETY: &str = "Permissions and isolation";
    pub const MODES: &str = "Work modes";
    pub const CONTEXT: &str = "Context, prompts and tools";
    pub const EXTENSIONS: &str = "Extensions and hooks";
    pub const OUTPUT: &str = "Output";
    pub const PROTOCOL: &str = "Protocols and diagnostics";
}
