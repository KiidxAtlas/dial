//! Neutral command descriptor wire types shared across `dial-commands`, RPC, `dial-client`, and UIs.

use serde::{Deserialize, Serialize};

/// How a slash command behaves when an agent turn is already running.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandDuringTurn {
    Now,
    Stop,
    AfterTurn,
    Unavailable,
}

/// Contextual prerequisite for running a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandAvailability {
    Always,
    NeedsGit,
    NeedsIdle,
    NeedsSession,
}

/// One slash command alias and the category it appears under.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandAliasDescriptor {
    pub name: String,
    pub category: String,
}

/// Metadata for a command category shown in `/help` and the command palette.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandCategoryInfo {
    pub id: String,
    pub title: String,
    pub tab: String,
    pub blurb: String,
    pub advanced: bool,
}

/// Wire representation of a registered Dial command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandDescriptor {
    pub name: String,
    pub usage: String,
    pub description: String,
    pub category: String,
    pub aliases: Vec<CommandAliasDescriptor>,
    pub during_turn: CommandDuringTurn,
    pub availability: CommandAvailability,
    pub visible: bool,
    pub everyday: bool,
    pub expert_workflow: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cli: Option<String>,
    pub subcommands: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}
