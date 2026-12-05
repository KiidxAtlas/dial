//! Headless Git status, diff, hunk staging, revert, and commit service shared by TUI, RPC,
//! and Desktop without any `ratatui` or `crossterm` dependency.

pub(crate) use dial_agent::commit;
pub(crate) use dial_core::platform;
pub(crate) use dial_llm::config;
pub(crate) use dial_tools::tools;

pub mod git_panel;
pub use git_panel::*;
