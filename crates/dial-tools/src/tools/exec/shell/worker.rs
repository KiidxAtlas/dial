//! Client-side manager for the persistent sandboxed embedded shell worker.
//!
//! Each `Workspace` keeps at most one warm `dial __embedded-shell --worker` child process running
//! *inside* the OS sandbox. Commands travel over a bounded length-framed stdin/stdout pipe, so
//! sequential commands skip process startup, dynamic linking, and sandbox launcher setup (~14 ms)
//! while preserving full OS confinement and a separate process fd table.
//!
//! On timeout, cancellation, crash, or protocol error, the worker's process group is killed and
//! cleared so the next command transparently spawns a fresh worker.

use super::*;
use crate::embedded_shell::worker as proto;
use std::process::{ChildStdin, ChildStdout};
use std::sync::mpsc;

/// A live persistent worker process plus its framed stdin/stdout pipes.
#[derive(Debug)]
pub(in crate::tools) struct Worker {
    child: Child,
    stdin: io::BufWriter<ChildStdin>,
    stdout: Option<io::BufReader<ChildStdout>>,
    next_id: u64,
    /// Identifies the sandbox policy & root this worker was launched under.
    key: WorkerKey,
    diagnostics: LaunchDiagnostics,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct WorkerKey {
    root: PathBuf,
    unsandboxed: bool,
    #[cfg(not(windows))]
    policy_key: String,
    cargo_target: Option<PathBuf>,
}

impl WorkerKey {
    fn for_workspace(ws: &Workspace) -> Self {
        Self {
            root: ws.root.clone(),
            unsandboxed: ws.unsandboxed,
            #[cfg(not(windows))]
            policy_key: format!("{:?}", ws.sandbox_policy()),
            cargo_target: ws.cargo_target_dir(),
        }
    }
}

impl Worker {
    fn kill_and_reap(&mut self) {
        let pid = self.child.id();
        #[cfg(unix)]
        let _ = crate::platform::process::kill_group(pid);
        #[cfg(not(unix))]
        let _ = self.child.kill();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    fn is_dead(&mut self) -> bool {
        !matches!(self.child.try_wait(), Ok(None))
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.kill_and_reap();
    }
}

fn spawn_worker(ws: &Workspace, cwd: &Path) -> Result<Worker, String> {
    let ShellCommand {
        mut spawn,
        diagnostics,
    } = shell_command_with_state(ws, ShellInput::Worker, cwd, None, None, false, None)?;
    spawn
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = crate::platform::process::spawn_group_limited(&mut spawn, ws.resource_limits())
        .map_err(|e| format!("starting persistent embedded shell worker: {e}"))?;
    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| "persistent shell worker missing stdin pipe".to_string())?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "persistent shell worker missing stdout pipe".to_string())?;
    Ok(Worker {
        child,
        stdin: io::BufWriter::new(stdin),
        stdout: Some(io::BufReader::new(stdout)),
        next_id: 1,
        key: WorkerKey::for_workspace(ws),
        diagnostics,
    })
}

enum WorkerEvent {
    Output(Vec<u8>),
    Done(proto::Done),
    Error(String),
}

/// Runs a foreground stateless embedded-shell command on the workspace's persistent sandboxed
/// worker. Returns `Err` only if the worker could not be spawned/used before running the command
/// (callers may fall back to the one-shot path in that case), or if setup failed.
#[allow(clippy::too_many_arguments)]
pub(super) fn run(
    ws: &Workspace,
    command: &str,
    cwd: &Path,
    timeout_secs: u64,
    expected_codes: &[i32],
    on_output: &(dyn Fn(&[u8]) + Sync),
    cancel: &AtomicBool,
    focus: Option<&output_focus::Focus>,
) -> Result<ToolOutput, String> {
    let cwd_str = cwd
        .to_str()
        .ok_or("working directory is not UTF-8")?
        .to_owned();
    let entries_before = super::directory_entries(cwd);
    let (mut spool, mut artifact_error) = super::command_spool(
        ws.artifacts().map(|store| store.spool()).transpose(),
        "creating command output artifact",
    )?;

    let desired_key = WorkerKey::for_workspace(ws);
    // Take ownership of the cached worker for the duration of the command so concurrent callers
    // never interleave frames on the same pipe.
    let mut worker = {
        let mut slot = ws
            .shell_worker
            .lock()
            .map_err(|_| "shell worker lock poisoned".to_string())?;
        slot.take()
    };
    if let Some(existing) = worker.as_mut()
        && (existing.key != desired_key || existing.is_dead())
    {
        drop(worker.take());
    }
    let mut worker = match worker {
        Some(existing) => existing,
        None => spawn_worker(ws, cwd)?,
    };

    let req_id = worker.next_id;
    worker.next_id = worker.next_id.wrapping_add(1).max(1);
    let req = proto::Request {
        id: req_id,
        cwd: cwd_str,
        script: command.to_owned(),
        exported: Vec::new(),
        return_exports: false,
    };
    let req_bytes =
        serde_json::to_vec(&req).map_err(|e| format!("encoding worker request: {e}"))?;
    if proto::write_frame(&mut worker.stdin, proto::TAG_REQ, &req_bytes).is_err() {
        // Stale worker died between commands; respawn once transparently.
        drop(worker);
        worker = spawn_worker(ws, cwd)?;
        let req_id_retry = worker.next_id;
        worker.next_id = worker.next_id.wrapping_add(1).max(1);
        let retry_req = proto::Request {
            id: req_id_retry,
            ..req
        };
        let retry_bytes =
            serde_json::to_vec(&retry_req).map_err(|e| format!("encoding worker request: {e}"))?;
        proto::write_frame(&mut worker.stdin, proto::TAG_REQ, &retry_bytes)
            .map_err(|e| format!("writing to persistent shell worker: {e}"))?;
    }

    let timeout = Duration::from_secs(timeout_secs);
    let started = Instant::now();
    let mut capture = Capture::new();
    let mut capture_error: Option<String> = None;
    let mut code: Option<i32> = None;
    let mut timed_out = false;
    let mut cancelled = false;
    let mut worker_healthy = true;
    let mut eof = false;

    let mut stdout = worker
        .stdout
        .take()
        .ok_or_else(|| "persistent shell worker stdout pipe already taken".to_string())?;
    let (tx, rx) = mpsc::channel::<WorkerEvent>();
    let reader_handle = std::thread::Builder::new()
        .name("dial-shell-worker-rx".into())
        .spawn(move || -> io::BufReader<ChildStdout> {
            loop {
                match proto::read_frame(&mut stdout) {
                    Ok(Some((proto::TAG_OUTPUT, data))) => {
                        if tx.send(WorkerEvent::Output(data)).is_err() {
                            break;
                        }
                    }
                    Ok(Some((proto::TAG_DONE, data))) => {
                        match serde_json::from_slice::<proto::Done>(&data) {
                            Ok(done) => {
                                let _ = tx.send(WorkerEvent::Done(done));
                            }
                            Err(err) => {
                                let _ = tx.send(WorkerEvent::Error(format!(
                                    "invalid worker done frame: {err}"
                                )));
                            }
                        }
                        break;
                    }
                    Ok(Some((proto::TAG_ERROR, data))) => {
                        let msg = serde_json::from_slice::<proto::ProtocolError>(&data)
                            .map(|e| e.message)
                            .unwrap_or_else(|_| "unknown worker protocol error".into());
                        let _ = tx.send(WorkerEvent::Error(msg));
                        break;
                    }
                    Ok(Some((tag, _))) => {
                        let _ = tx.send(WorkerEvent::Error(format!(
                            "unexpected frame tag {tag} from shell worker"
                        )));
                        break;
                    }
                    Ok(None) => {
                        let _ = tx.send(WorkerEvent::Error(
                            "persistent shell worker exited unexpectedly".into(),
                        ));
                        break;
                    }
                    Err(err) => {
                        let _ = tx.send(WorkerEvent::Error(format!(
                            "reading from persistent shell worker: {err}"
                        )));
                        break;
                    }
                }
            }
            stdout
        })
        .map_err(|e| format!("starting worker reader thread: {e}"))?;

    loop {
        if cancel.load(Ordering::Acquire) {
            cancelled = true;
            worker_healthy = false;
            break;
        }
        let wait = if !timeout.is_zero() {
            let elapsed = started.elapsed();
            if elapsed >= timeout {
                timed_out = true;
                worker_healthy = false;
                break;
            }
            (timeout - elapsed).min(Duration::from_millis(20))
        } else {
            Duration::from_millis(20)
        };
        match rx.recv_timeout(wait) {
            Ok(WorkerEvent::Output(bytes)) => {
                if !bytes.is_empty() {
                    capture.push(&bytes);
                    if let Some(sp) = spool.as_mut()
                        && let Err(err) = sp.write(&bytes)
                    {
                        artifact_error
                            .get_or_insert_with(|| format!("writing output artifact: {err}"));
                        spool = None;
                    }
                    on_output(&bytes);
                }
            }
            Ok(WorkerEvent::Done(done)) => {
                code = Some(done.exit_code);
                eof = true;
                break;
            }
            Ok(WorkerEvent::Error(msg)) => {
                capture_error = Some(msg);
                worker_healthy = false;
                break;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                if code.is_none() {
                    capture_error = Some("persistent shell worker channel closed".into());
                    worker_healthy = false;
                }
                break;
            }
        }
    }

    let diagnostics = worker.diagnostics;
    if !worker_healthy {
        worker.kill_and_reap();
    }
    let returned_stdout = reader_handle.join().ok();
    if worker_healthy
        && let Some(stdout) = returned_stdout
        && !worker.is_dead()
    {
        worker.stdout = Some(stdout);
        if let Ok(mut slot) = ws.shell_worker.lock()
            && slot.is_none()
        {
            *slot = Some(worker);
        }
    } else {
        // Ensure child is reaped if we aren't putting it back.
        worker.kill_and_reap();
    }

    let original = capture.total as u64;
    let inline_retained = (capture.head.len() + capture.tail.len().min(BASH_TAIL)) as u64;
    let elided = spool.as_ref().map(|sp| sp.elided_bytes());
    let mut text = captured_text(capture);
    let body_len = text.len();
    let success = !timed_out && !cancelled && code.is_some_and(|c| expected_codes.contains(&c));
    if timed_out {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&format!(
            "[command timed out after {timeout_secs}s; worker terminated]\n"
        ));
    } else if cancelled {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str("[command cancelled; worker terminated]\n");
    } else if let Some(c) = code {
        super::append_exit_note(&mut text, command, c, expected_codes);
    }
    let notes_start = text.len();
    let artifact = append_output_notes(&mut text, spool, &capture_error, &mut artifact_error);
    let complete_capture = eof && capture_error.is_none();
    let successful_zero = success && code == Some(0);
    let has_failure_source = !success && !cancelled && !timed_out && code.is_some();
    let full = if complete_capture
        && elided == Some(0)
        && ((has_failure_source && original != inline_retained)
            || (focus.is_some() && successful_zero))
    {
        read_full_output(ws, artifact.as_deref())
    } else {
        None
    };
    let failure_source = if has_failure_source {
        super::failure_source_pointer(cwd, full.as_deref().unwrap_or(&text[..body_len]))
    } else {
        None
    };
    if has_failure_source
        && code != Some(0)
        && complete_capture
        && let Some(hint) =
            scratch_write_hint(ws.root(), full.as_deref().unwrap_or(&text[..body_len]))
    {
        text.push_str(hint);
        text.push('\n');
    }
    let minimized = if let Some(focus) = focus {
        let source = if !successful_zero {
            Err("the command did not settle successfully with exit 0")
        } else {
            full.as_deref()
                .ok_or("no complete readable raw artifact within 4 MiB")
        };
        focus.apply(command, body_len, &mut text, source)
    } else {
        minimize_body(
            ws,
            command,
            body_len,
            &mut text,
            complete_capture && original == inline_retained,
            None,
        )
    };
    let integrity = output_integrity(
        original,
        inline_retained,
        elided,
        artifact,
        complete_capture,
        minimized,
    );
    if successful_zero {
        super::omit_inline_link(&mut text, notes_start, &integrity);
    }
    let mut output = ToolOutput {
        execution: Default::default(),
        data: Some(diagnostics.data()),
        text,
        is_error: !success || capture_error.is_some() || artifact_error.is_some(),
    }
    .with_process(crate::runtime::execution::ProcessOutcome {
        started: true,
        exit_code: code.filter(|_| !timed_out && !cancelled),
        signal: None,
        timed_out,
        cancelled,
        output_complete: capture_error.is_none()
            && artifact_error.is_none()
            && eof
            && integrity.retention == crate::runtime::execution::Completeness::Complete,
    })
    .with_output_integrity(integrity)
    .with_shell_launch(crate::runtime::execution::ShellLaunch {
        stdin: crate::runtime::execution::ShellStdin::Eof,
        terminal_allocated: false,
        job: None,
    });
    if let Some(pointer) = failure_source {
        output.text.push_str(&format!("\n{pointer}\n"));
    }
    let _ = entries_before;
    Ok(output)
}
