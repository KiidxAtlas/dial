pub mod acp;
pub mod app;
pub mod benchmark;
pub mod changelog;
pub(crate) mod checks;
pub mod cli;
pub mod collab;
mod editor;
pub(crate) mod peer_board;
mod policy_history;
pub mod release;
pub mod repl;
pub(crate) mod rewind;
pub mod rpc;
pub mod schedule;
pub(crate) mod side;
pub mod support_report;

pub(crate) use dial_agent::telemetry;
pub(crate) use dial_agent::{adaptive, agent, commit, reliability, stats, steering, weights};
pub(crate) use dial_build_info::build_info;
pub(crate) use dial_computer::computer;
pub(crate) use dial_core::{
    flush_stdout_on_exit, output, platform, runtime, units, workspace_copy,
};
pub(crate) use dial_llm::{config, llm};
pub(crate) use dial_storage::storage;
pub(crate) use dial_tools::{browser_relay, security, setup, tools, voice};
pub(crate) use dial_training as learn;
pub(crate) use dial_ui::{git_panel, ui};
