//! Auto-attach probe for the shared local `diald` daemon (`$DIAL_HOME/run/diald.json`).
//!
//! Interactive CLI and Desktop probe `diald` before falling back to embedded stdio; `--no-daemon`,
//! `dial -p`, `dial acp`, and CI always stay on isolated embedded stdio.

use dial_protocol::{DaemonInfo, PROTOCOL_VERSION};
use std::fs;
use std::path::Path;

#[cfg(test)]
mod tests;

/// Result of probing `$DIAL_HOME/run/diald.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DaemonAttachStatus {
    Ready(DaemonInfo),
    VersionMismatch {
        running: DaemonInfo,
        expected_rev: String,
    },
    ProtocolMismatch {
        running: DaemonInfo,
        expected_protocol: u32,
    },
    NotRunning,
    Disabled,
}

/// Probes `$DIAL_HOME/run/diald.json` to decide whether to attach to a running `diald` daemon.
pub fn probe_daemon(
    dial_home: &Path,
    enabled: bool,
    expected_build_rev: &str,
) -> DaemonAttachStatus {
    if !enabled {
        return DaemonAttachStatus::Disabled;
    }
    let metadata_path = dial_home.join("run").join("diald.json");
    let Ok(raw) = fs::read_to_string(&metadata_path) else {
        return DaemonAttachStatus::NotRunning;
    };
    let Ok(info) = serde_json::from_str::<DaemonInfo>(&raw) else {
        return DaemonAttachStatus::NotRunning;
    };
    if info.protocol_version != PROTOCOL_VERSION {
        return DaemonAttachStatus::ProtocolMismatch {
            running: info,
            expected_protocol: PROTOCOL_VERSION,
        };
    }
    if info.build_rev != expected_build_rev {
        return DaemonAttachStatus::VersionMismatch {
            running: info,
            expected_rev: expected_build_rev.to_owned(),
        };
    }
    DaemonAttachStatus::Ready(info)
}
