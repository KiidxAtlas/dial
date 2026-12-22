//! Shared engine-emitted operation lifecycle view types consumed by every frontend.
//!
//! Clients render `state`, optional `reason`, and `available_actions` directly instead of
//! parsing prose summaries to infer status or interactive buttons.

use serde::{Deserialize, Serialize};

/// High-level frontend state emitted directly by the engine so UIs never parse prose.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperationState {
    Running,
    Waiting,
    Completed,
    Failed,
    Interrupted,
    Cancelled,
}

/// Structured reason an operation is waiting.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaitingReason {
    ApprovalRequired,
    UserInputRequired,
    DependencyPending,
    RateLimitBackoff,
}

/// Typed action a frontend may present and submit back to the engine.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperationAction {
    ApproveOnce,
    Deny,
    Reply,
    Cancel,
    Retry,
    Inspect,
}

/// Engine-emitted view state consumed directly by Desktop, TUI, CLI, RPC, and mobile clients.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OperationView {
    pub state: OperationState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<WaitingReason>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub available_actions: Vec<OperationAction>,
}
