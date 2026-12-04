//! Configuration for the shared local `diald` daemon (`dial serve`).

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Default idle shutdown timeout for auto-spawned `diald` instances (30 minutes).
pub const DEFAULT_DAEMON_IDLE_TIMEOUT_SECS: u64 = 30 * 60;

/// Local daemon lifecycle and transport configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DaemonConfig {
    /// Whether interactive CLI and Desktop auto-attach to a shared local `diald` daemon.
    pub enabled: bool,
    /// Seconds with zero attached clients before an auto-spawned daemon exits cleanly.
    pub idle_timeout_secs: u64,
    /// Optional explicit socket/pipe path override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<PathBuf>,
}

impl Default for DaemonConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            idle_timeout_secs: DEFAULT_DAEMON_IDLE_TIMEOUT_SECS,
            endpoint: None,
        }
    }
}

impl DaemonConfig {
    /// Default Unix domain socket path inside `$DIAL_HOME/run/diald.sock`.
    pub fn default_socket_path(dial_home: &Path) -> PathBuf {
        dial_home.join("run").join("diald.sock")
    }

    /// Default lock/metadata path inside `$DIAL_HOME/run/diald.json`.
    pub fn default_metadata_path(dial_home: &Path) -> PathBuf {
        dial_home.join("run").join("diald.json")
    }
}
