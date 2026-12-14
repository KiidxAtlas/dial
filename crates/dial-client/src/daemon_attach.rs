//! Auto-attach probe and local IPC control client for the shared `diald` daemon
//! (`$DIAL_HOME/run/diald.json` + `$DIAL_HOME/run/diald.sock`).
//!
//! Interactive CLI and Desktop probe `diald` before falling back to embedded stdio; `--no-daemon`,
//! `dial -p`, `dial acp`, and CI always stay on isolated embedded stdio.

use dial_protocol::{
    AttachRole, DaemonInfo, DaemonPoolKind, DaemonRequest, DaemonResponse, DaemonStatus,
    LeaseTransferMode, PROTOCOL_VERSION, SessionLeaseState,
};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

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

/// Error communicating with a local `diald` daemon over IPC.
#[derive(Debug, thiserror::Error)]
pub enum DaemonClientError {
    #[error("daemon IPC I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("daemon IPC serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("daemon closed connection without replying")]
    Closed,
    #[error("daemon returned error ({code}): {message}")]
    Daemon { code: String, message: String },
    #[error("unexpected daemon response: {0:?}")]
    UnexpectedResponse(DaemonResponse),
    #[error("local daemon IPC is not yet supported on this platform")]
    UnsupportedPlatform,
}

/// Persistent local IPC connection to a running `diald` daemon.
///
/// Keeping this connection open preserves the client's session leases and warm pool references;
/// dropping it causes `diald` to automatically detach any leases acquired on this connection.
#[derive(Debug)]
pub struct DaemonConnection {
    #[cfg(unix)]
    stream: std::os::unix::net::UnixStream,
    #[cfg(not(unix))]
    _private: (),
}

impl DaemonConnection {
    /// Connects to a running `diald` daemon at `endpoint` with read/write `timeout`.
    #[cfg(unix)]
    pub fn connect(endpoint: &Path, timeout: Duration) -> Result<Self, DaemonClientError> {
        use std::os::unix::net::UnixStream;

        let stream = UnixStream::connect(endpoint)?;
        stream.set_read_timeout(Some(timeout))?;
        stream.set_write_timeout(Some(timeout))?;
        Ok(Self { stream })
    }

    /// Connects to a running `diald` daemon at `endpoint` (Unix sockets currently supported).
    #[cfg(not(unix))]
    pub fn connect(_endpoint: &Path, _timeout: Duration) -> Result<Self, DaemonClientError> {
        Err(DaemonClientError::UnsupportedPlatform)
    }

    /// Probes `$DIAL_HOME/run/diald.json` and connects if a compatible daemon is listening.
    /// Returns `Ok(None)` when disabled, not running, version-mismatched, or the socket is stale.
    pub fn connect_if_ready(
        dial_home: &Path,
        enabled: bool,
        expected_build_rev: &str,
        timeout: Duration,
    ) -> Result<Option<(DaemonInfo, Self)>, DaemonClientError> {
        let DaemonAttachStatus::Ready(info) = probe_daemon(dial_home, enabled, expected_build_rev)
        else {
            return Ok(None);
        };
        match Self::connect(&info.endpoint, timeout) {
            Ok(mut conn) => {
                conn.ping()?;
                Ok(Some((info, conn)))
            }
            Err(DaemonClientError::Io(_)) => Ok(None),
            Err(err) => Err(err),
        }
    }

    /// Sends one [`DaemonRequest`] and waits for its [`DaemonResponse`].
    #[cfg(unix)]
    pub fn request(
        &mut self,
        request: &DaemonRequest,
    ) -> Result<DaemonResponse, DaemonClientError> {
        use std::io::{BufRead, BufReader, Write};

        let encoded = serde_json::to_string(request)?;
        self.stream.write_all(encoded.as_bytes())?;
        self.stream.write_all(b"\n")?;
        self.stream.flush()?;

        let mut reader = BufReader::new(&self.stream);
        let mut line = String::new();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            return Err(DaemonClientError::Closed);
        }
        let resp: DaemonResponse = serde_json::from_str(line.trim())?;
        if let DaemonResponse::Error { code, message } = resp {
            return Err(DaemonClientError::Daemon { code, message });
        }
        Ok(resp)
    }

    #[cfg(not(unix))]
    pub fn request(
        &mut self,
        _request: &DaemonRequest,
    ) -> Result<DaemonResponse, DaemonClientError> {
        Err(DaemonClientError::UnsupportedPlatform)
    }

    /// Pings the daemon, returning `(pid, protocol_version)`.
    pub fn ping(&mut self) -> Result<(u32, u32), DaemonClientError> {
        match self.request(&DaemonRequest::Ping)? {
            DaemonResponse::Pong {
                pid,
                protocol_version,
            } => Ok((pid, protocol_version)),
            other => Err(DaemonClientError::UnexpectedResponse(other)),
        }
    }

    /// Queries the live daemon status snapshot.
    pub fn status(&mut self) -> Result<DaemonStatus, DaemonClientError> {
        match self.request(&DaemonRequest::Status)? {
            DaemonResponse::Status(status) => Ok(status),
            other => Err(DaemonClientError::UnexpectedResponse(other)),
        }
    }

    /// Attaches `client_id` to `session_id` with `role`.
    pub fn attach(
        &mut self,
        session_id: &str,
        client_id: &str,
        role: AttachRole,
    ) -> Result<SessionLeaseState, DaemonClientError> {
        match self.request(&DaemonRequest::Attach {
            session_id: session_id.to_owned(),
            client_id: client_id.to_owned(),
            role,
        })? {
            DaemonResponse::Lease(lease) => Ok(lease),
            other => Err(DaemonClientError::UnexpectedResponse(other)),
        }
    }

    /// Transfers the session writer lease to `client_id`.
    pub fn claim_writer(
        &mut self,
        session_id: &str,
        client_id: &str,
        mode: LeaseTransferMode,
    ) -> Result<SessionLeaseState, DaemonClientError> {
        match self.request(&DaemonRequest::ClaimWriter {
            session_id: session_id.to_owned(),
            client_id: client_id.to_owned(),
            mode,
        })? {
            DaemonResponse::Lease(lease) => Ok(lease),
            other => Err(DaemonClientError::UnexpectedResponse(other)),
        }
    }

    /// Releases the writer lease held by `client_id`, demoting it to observer.
    pub fn release_writer(
        &mut self,
        session_id: &str,
        client_id: &str,
    ) -> Result<SessionLeaseState, DaemonClientError> {
        match self.request(&DaemonRequest::ReleaseWriter {
            session_id: session_id.to_owned(),
            client_id: client_id.to_owned(),
        })? {
            DaemonResponse::Lease(lease) => Ok(lease),
            other => Err(DaemonClientError::UnexpectedResponse(other)),
        }
    }

    /// Detaches `client_id` from `session_id`.
    pub fn detach(
        &mut self,
        session_id: &str,
        client_id: &str,
    ) -> Result<Option<SessionLeaseState>, DaemonClientError> {
        match self.request(&DaemonRequest::Detach {
            session_id: session_id.to_owned(),
            client_id: client_id.to_owned(),
        })? {
            DaemonResponse::Detached { lease } => Ok(lease),
            other => Err(DaemonClientError::UnexpectedResponse(other)),
        }
    }

    /// Acquires a warm service pool reference for `workspace_root` and `kind`.
    pub fn pool_acquire(
        &mut self,
        workspace_root: PathBuf,
        kind: DaemonPoolKind,
        client_id: &str,
    ) -> Result<(bool, usize), DaemonClientError> {
        match self.request(&DaemonRequest::PoolAcquire {
            workspace_root,
            kind,
            client_id: client_id.to_owned(),
        })? {
            DaemonResponse::PoolAcquired {
                newly_opened,
                ref_count,
            } => Ok((newly_opened, ref_count)),
            other => Err(DaemonClientError::UnexpectedResponse(other)),
        }
    }

    /// Releases all warm service pool references held by `client_id`.
    pub fn pool_release_client(&mut self, client_id: &str) -> Result<usize, DaemonClientError> {
        match self.request(&DaemonRequest::PoolReleaseClient {
            client_id: client_id.to_owned(),
        })? {
            DaemonResponse::PoolReleased { drained_count } => Ok(drained_count),
            other => Err(DaemonClientError::UnexpectedResponse(other)),
        }
    }

    /// Requests graceful daemon shutdown.
    pub fn stop(&mut self) -> Result<(), DaemonClientError> {
        match self.request(&DaemonRequest::Stop)? {
            DaemonResponse::Stopping => Ok(()),
            other => Err(DaemonClientError::UnexpectedResponse(other)),
        }
    }
}
