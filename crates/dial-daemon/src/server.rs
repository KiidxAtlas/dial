//! Local IPC control server for `diald` (`dial serve`).
//!
//! Serves line-delimited JSON [`DaemonRequest`] / [`DaemonResponse`] frames over a local
//! Unix domain socket (with `0o600` permissions), coordinating [`SessionHub`] single-writer
//! leases and [`WarmPoolRegistry`] references across concurrent clients.

use crate::hub::{LeaseError, SessionHub};
use crate::lifecycle::DaemonLockfile;
use crate::pools::{WarmPoolKey, WarmPoolKind, WarmPoolRegistry};
use anyhow::{Context, Result, bail};
use dial_protocol::{DaemonInfo, DaemonRequest, DaemonResponse, DaemonStatus, PROTOCOL_VERSION};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[cfg(unix)]
const MAX_LINE_BYTES: usize = 64 * 1024;
#[cfg(unix)]
const ACCEPT_POLL_INTERVAL: Duration = Duration::from_millis(50);

/// In-memory coordination state owned by a running [`DaemonServer`].
#[derive(Debug)]
pub struct DaemonState {
    info: DaemonInfo,
    hub: SessionHub,
    pools: WarmPoolRegistry,
    last_activity: Instant,
}

impl DaemonState {
    pub fn new(info: DaemonInfo) -> Self {
        Self {
            info,
            hub: SessionHub::new(),
            pools: WarmPoolRegistry::new(),
            last_activity: Instant::now(),
        }
    }

    pub fn info(&self) -> &DaemonInfo {
        &self.info
    }

    pub fn is_idle(&self) -> bool {
        self.hub.active_session_count() == 0 && self.pools.active_pools() == 0
    }

    pub fn last_activity(&self) -> Instant {
        self.last_activity
    }

    /// Dispatches one [`DaemonRequest`], returning `(response, should_stop)`.
    pub fn handle_request(&mut self, request: DaemonRequest) -> (DaemonResponse, bool) {
        self.last_activity = Instant::now();
        match request {
            DaemonRequest::Ping => (
                DaemonResponse::Pong {
                    pid: self.info.pid,
                    protocol_version: PROTOCOL_VERSION,
                },
                false,
            ),
            DaemonRequest::Status => (
                DaemonResponse::Status(DaemonStatus {
                    daemon: self.info.clone(),
                    active_sessions: self.hub.active_session_count(),
                    active_pools: self.pools.active_pools(),
                    sessions: self.hub.snapshots(),
                }),
                false,
            ),
            DaemonRequest::Attach {
                session_id,
                client_id,
                role,
            } => match self.hub.attach(&session_id, &client_id, role) {
                Ok(lease) => (DaemonResponse::Lease(lease), false),
                Err(err) => (lease_error_response(&err), false),
            },
            DaemonRequest::ClaimWriter {
                session_id,
                client_id,
                mode,
            } => match self.hub.claim_writer(&session_id, &client_id, mode) {
                Ok(lease) => (DaemonResponse::Lease(lease), false),
                Err(err) => (lease_error_response(&err), false),
            },
            DaemonRequest::ReleaseWriter {
                session_id,
                client_id,
            } => match self.hub.release_writer(&session_id, &client_id) {
                Ok(lease) => (DaemonResponse::Lease(lease), false),
                Err(err) => (lease_error_response(&err), false),
            },
            DaemonRequest::SetTurnRunning {
                session_id,
                running,
            } => {
                self.hub.set_turn_running(&session_id, running);
                (DaemonResponse::Ok, false)
            }
            DaemonRequest::Detach {
                session_id,
                client_id,
            } => {
                let lease = self.hub.detach(&session_id, &client_id);
                (DaemonResponse::Detached { lease }, false)
            }
            DaemonRequest::DetachAll { client_id } => {
                self.hub.detach_client_all(&client_id);
                (DaemonResponse::Ok, false)
            }
            DaemonRequest::PoolAcquire {
                workspace_root,
                kind,
                client_id,
            } => {
                let key = WarmPoolKey::new(workspace_root, WarmPoolKind::from(kind));
                let newly_opened = self.pools.acquire(key.clone(), &client_id);
                let ref_count = self.pools.ref_count(&key);
                (
                    DaemonResponse::PoolAcquired {
                        newly_opened,
                        ref_count,
                    },
                    false,
                )
            }
            DaemonRequest::PoolReleaseClient { client_id } => {
                let drained = self.pools.release_client(&client_id);
                (
                    DaemonResponse::PoolReleased {
                        drained_count: drained.len(),
                    },
                    false,
                )
            }
            DaemonRequest::Stop => (DaemonResponse::Stopping, true),
        }
    }

    /// Cleans up all session leases and warm pool refs for a disconnected client.
    pub fn disconnect_client(&mut self, client_id: &str) {
        self.last_activity = Instant::now();
        self.hub.detach_client_all(client_id);
        let _ = self.pools.release_client(client_id);
    }
}

fn lease_error_response(err: &LeaseError) -> DaemonResponse {
    let code = match err {
        LeaseError::LeaseHeld { .. } => "lease_held",
        LeaseError::TurnActive { .. } => "turn_active",
        LeaseError::NotAttached => "not_attached",
    };
    DaemonResponse::Error {
        code: code.to_owned(),
        message: err.to_string(),
    }
}

/// Local IPC server hosting [`DaemonState`] and managing lockfile + socket lifecycle.
#[derive(Debug)]
pub struct DaemonServer {
    state: Arc<Mutex<DaemonState>>,
    lock: DaemonLockfile,
    shutdown: Arc<AtomicBool>,
    active_connections: Arc<AtomicUsize>,
    #[cfg(unix)]
    listener: std::os::unix::net::UnixListener,
}

impl DaemonServer {
    /// Returns a shutdown handle that stops the accept loop cleanly when set to `true`.
    pub fn shutdown_handle(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.shutdown)
    }

    /// Binds the local IPC endpoint and atomically writes the daemon lockfile.
    #[cfg(unix)]
    pub fn bind(info: DaemonInfo, lock: DaemonLockfile) -> Result<Self> {
        use std::fs;
        use std::os::unix::fs::PermissionsExt;
        use std::os::unix::net::UnixListener;

        if let Some(parent) = info.endpoint.parent() {
            fs::create_dir_all(parent).with_context(|| {
                format!("failed to create daemon socket dir {}", parent.display())
            })?;
            let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
        }
        if info.endpoint.exists() {
            if send_request(&info.endpoint, &DaemonRequest::Ping).is_ok() {
                bail!("diald is already listening on {}", info.endpoint.display());
            }
            let _ = fs::remove_file(&info.endpoint);
        }
        let listener = UnixListener::bind(&info.endpoint)
            .with_context(|| format!("failed to bind daemon socket {}", info.endpoint.display()))?;
        let _ = fs::set_permissions(&info.endpoint, fs::Permissions::from_mode(0o600));
        listener
            .set_nonblocking(true)
            .context("failed to set daemon listener non-blocking")?;
        lock.write_atomic(&info)?;
        Ok(Self {
            state: Arc::new(Mutex::new(DaemonState::new(info))),
            lock,
            shutdown: Arc::new(AtomicBool::new(false)),
            active_connections: Arc::new(AtomicUsize::new(0)),
            listener,
        })
    }

    /// Binds the local IPC endpoint (Unix domain sockets are currently supported).
    #[cfg(not(unix))]
    pub fn bind(_info: DaemonInfo, _lock: DaemonLockfile) -> Result<Self> {
        bail!("diald local IPC server is not yet implemented on this platform")
    }

    /// Runs the accept loop until `Stop` is requested, `shutdown_handle()` is signaled,
    /// or the idle timeout expires with zero active sessions, pools, or connections.
    #[cfg(unix)]
    pub fn run(self, on_ready: impl FnOnce(&DaemonInfo)) -> Result<()> {
        use std::os::unix::io::AsRawFd;

        let info = {
            let guard = self
                .state
                .lock()
                .map_err(|_| anyhow::anyhow!("daemon state lock poisoned"))?;
            guard.info().clone()
        };
        on_ready(&info);

        let idle_timeout =
            (info.idle_timeout_secs > 0).then(|| Duration::from_secs(info.idle_timeout_secs));
        let mut workers = Vec::new();
        let listener_fd = self.listener.as_raw_fd();

        loop {
            if self.shutdown.load(Ordering::Acquire) {
                break;
            }
            match self.listener.accept() {
                Ok((stream, _addr)) => {
                    prune_finished_workers(&mut workers);
                    let state = Arc::clone(&self.state);
                    let shutdown = Arc::clone(&self.shutdown);
                    let active = Arc::clone(&self.active_connections);
                    active.fetch_add(1, Ordering::AcqRel);
                    let handle = std::thread::spawn(move || {
                        handle_unix_connection(stream, state, shutdown);
                        active.fetch_sub(1, Ordering::AcqRel);
                    });
                    workers.push(handle);
                }
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    if !workers.is_empty() {
                        prune_finished_workers(&mut workers);
                    }
                    if let Some(timeout) = idle_timeout
                        && self.active_connections.load(Ordering::Acquire) == 0
                        && let Ok(guard) = self.state.lock()
                        && guard.is_idle()
                        && guard.last_activity().elapsed() >= timeout
                    {
                        break;
                    }
                    poll_readable(listener_fd, ACCEPT_POLL_INTERVAL);
                }
                Err(err) => {
                    return Err(err).context("daemon accept failed");
                }
            }
        }

        for worker in workers {
            let _ = worker.join();
        }
        let _ = std::fs::remove_file(&info.endpoint);
        let _ = self.lock.remove_if_owned(info.pid);
        Ok(())
    }

    #[cfg(not(unix))]
    pub fn run(self, _on_ready: impl FnOnce(&DaemonInfo)) -> Result<()> {
        let _ = (&self.state, &self.lock, &self.active_connections);
        bail!("diald local IPC server is not yet implemented on this platform")
    }
}

#[cfg(unix)]
fn prune_finished_workers(workers: &mut Vec<std::thread::JoinHandle<()>>) {
    let mut i = 0;
    while i < workers.len() {
        if workers[i].is_finished() {
            let handle = workers.swap_remove(i);
            let _ = handle.join();
        } else {
            i += 1;
        }
    }
}

#[cfg(unix)]
fn poll_readable(fd: std::os::unix::io::RawFd, timeout: Duration) {
    #[repr(C)]
    struct PollFd {
        fd: std::ffi::c_int,
        events: std::ffi::c_short,
        revents: std::ffi::c_short,
    }

    #[cfg(target_os = "linux")]
    type Nfds = std::ffi::c_ulong;
    #[cfg(all(unix, not(target_os = "linux")))]
    type Nfds = std::ffi::c_uint;

    const POLLIN: std::ffi::c_short = 0x0001;

    // SAFETY: POSIX `poll(2)` is provided by libc on all Unix targets with `struct pollfd`,
    // `nfds_t`, and `int timeout`.
    unsafe extern "C" {
        fn poll(fds: *mut PollFd, nfds: Nfds, timeout: std::ffi::c_int) -> std::ffi::c_int;
    }

    let timeout_ms = std::ffi::c_int::try_from(timeout.as_millis()).unwrap_or(std::ffi::c_int::MAX);
    let mut pfd = PollFd {
        fd,
        events: POLLIN,
        revents: 0,
    };
    // SAFETY: `pfd` is a valid, properly aligned `PollFd` describing the single live listener
    // file descriptor (`nfds == 1`) owned by `DaemonServer::listener` for the duration of this call.
    let _ = unsafe { poll(&mut pfd, 1, timeout_ms) };
}

#[cfg(unix)]
fn handle_unix_connection(
    stream: std::os::unix::net::UnixStream,
    state: Arc<Mutex<DaemonState>>,
    shutdown: Arc<AtomicBool>,
) {
    use std::collections::BTreeSet;
    use std::io::{BufRead, BufReader, Read};

    let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let Ok(mut writer) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(stream);
    let mut owned_clients = BTreeSet::new();

    loop {
        let mut line = String::new();
        let read_res = (&mut reader)
            .take((MAX_LINE_BYTES + 1) as u64)
            .read_line(&mut line);
        match read_res {
            Ok(0) => break,
            Ok(n) if n > MAX_LINE_BYTES => {
                let resp = DaemonResponse::Error {
                    code: "request_too_large".to_owned(),
                    message: format!("request exceeded {MAX_LINE_BYTES} byte limit"),
                };
                if write_response(&mut writer, &resp).is_err() {
                    break;
                }
                break;
            }
            Ok(_) => {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let (resp, should_stop) = match serde_json::from_str::<DaemonRequest>(trimmed) {
                    Ok(req) => {
                        record_connection_client(&req, &mut owned_clients);
                        match state.lock() {
                            Ok(mut guard) => guard.handle_request(req),
                            Err(_) => (
                                DaemonResponse::Error {
                                    code: "internal_error".to_owned(),
                                    message: "daemon state lock poisoned".to_owned(),
                                },
                                false,
                            ),
                        }
                    }
                    Err(err) => (
                        DaemonResponse::Error {
                            code: "invalid_request".to_owned(),
                            message: format!("invalid daemon request: {err}"),
                        },
                        false,
                    ),
                };
                if write_response(&mut writer, &resp).is_err() {
                    break;
                }
                if should_stop {
                    shutdown.store(true, Ordering::Release);
                    break;
                }
            }
            Err(err)
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                if shutdown.load(Ordering::Acquire) {
                    break;
                }
            }
            Err(_) => break,
        }
    }

    if !owned_clients.is_empty()
        && let Ok(mut guard) = state.lock()
    {
        for client_id in owned_clients {
            guard.disconnect_client(&client_id);
        }
    }
}

#[cfg(unix)]
fn record_connection_client(req: &DaemonRequest, owned: &mut std::collections::BTreeSet<String>) {
    match req {
        DaemonRequest::Attach { client_id, .. } | DaemonRequest::PoolAcquire { client_id, .. } => {
            owned.insert(client_id.clone());
        }
        _ => {}
    }
}

#[cfg(unix)]
fn write_response(writer: &mut impl std::io::Write, resp: &DaemonResponse) -> std::io::Result<()> {
    let encoded = serde_json::to_string(resp)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    writer.write_all(encoded.as_bytes())?;
    writer.write_all(b"\n")?;
    writer.flush()
}

/// Sends a single control request to a running `diald` instance over its local IPC endpoint.
#[cfg(unix)]
pub fn send_request(endpoint: &Path, request: &DaemonRequest) -> Result<DaemonResponse> {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixStream;

    let mut stream = UnixStream::connect(endpoint)
        .with_context(|| format!("failed to connect to daemon socket {}", endpoint.display()))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let encoded = serde_json::to_string(request)?;
    stream.write_all(encoded.as_bytes())?;
    stream.write_all(b"\n")?;
    stream.flush()?;

    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    let n = reader.read_line(&mut line)?;
    if n == 0 {
        bail!("daemon closed connection without replying");
    }
    serde_json::from_str::<DaemonResponse>(line.trim()).context("failed to parse daemon response")
}

/// Sends a single control request to a running `diald` instance (Unix IPC currently supported).
#[cfg(not(unix))]
pub fn send_request(_endpoint: &Path, _request: &DaemonRequest) -> Result<DaemonResponse> {
    bail!("diald local IPC client is not yet implemented on this platform")
}
