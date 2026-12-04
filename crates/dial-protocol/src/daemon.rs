//! Wire types for the shared local `diald` daemon (`dial serve`) and session writer-lease handoff.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Metadata written to `$DIAL_HOME/run/diald.json` and returned by `dial serve --status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DaemonInfo {
    pub pid: u32,
    pub build_rev: String,
    pub protocol_version: u32,
    pub endpoint: PathBuf,
    pub started_at_epoch: u64,
    pub idle_timeout_secs: u64,
}

/// Client attachment role on an active daemon-hosted session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttachRole {
    Writer,
    Observer,
}

/// Policy when a client requests `session_claim_writer`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LeaseTransferMode {
    /// Succeed immediately when no turn is actively running; return Conflict while busy.
    IfIdle,
    /// Take writer ownership even if another client holds it (caller confirmed handoff).
    Force,
}

/// Current writer-lease and observer state for one session hosted by `diald`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionLeaseState {
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub writer_client_id: Option<String>,
    pub observer_count: usize,
    pub turn_running: bool,
}
