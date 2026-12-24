//! A queued pipe occupies a normal job slot and owns its reader and cancellation gate.
//! No child or mutable script file is left waiting for a build directory.
use super::{
    ArtifactSpool, Handle, Input, JoinHandle, ManagedProcess, ProcessGroup, Ring, Ticket,
    Workspace, lock, shell_command_mode, spawn_pipe_reader, wake,
};
use std::io;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

type Started = Result<(ProcessGroup, Instant), String>;
type Pipe = (ManagedProcess, JoinHandle<()>, Option<Arc<Input>>);

pub(super) fn watch(pid: u32, ticket: Option<&Arc<Ticket>>) {
    let Some(ticket) = ticket else {
        return wake::watch_exit(pid);
    };
    ticket.supervise(pid);
    // Release even if the owner is busy in inference. Refresh/drop remain the fallback.
    let ticket = Arc::downgrade(ticket);
    wake::on_exit(pid, move || {
        if let Some(ticket) = ticket.upgrade() {
            ticket.release();
        }
    });
}

pub(super) struct Pending {
    cancelled: AtomicBool,
    result: Mutex<Option<Started>>,
}

impl Pending {
    pub(super) fn take(&self) -> Option<Started> {
        lock(&self.result).take()
    }

    pub(super) fn stop(&self) {
        self.cancelled.store(true, Ordering::Release);
        // The launch and its final cancellation check share this gate. When stop returns
        // there can be no later spawn, including on job-table drop.
        if let Some(Ok((group, _))) = lock(&self.result).as_mut() {
            group.terminate();
        }
    }

    fn launch(
        &self,
        ws: &Workspace,
        cwd: PathBuf,
        script: &str,
        writer: io::PipeWriter,
    ) -> Started {
        if self.cancelled.load(Ordering::Acquire) {
            return Err("stopped before launch".into());
        }
        if cwd.canonicalize().as_ref().ok() != Some(&cwd) {
            return Err("working directory changed before launch".into());
        }
        if let Some(refusal) = crate::tools::exec::cargo_target::preflight(ws, script) {
            return Err(refusal.text);
        }
        let mut spawn = shell_command_mode(ws, script, &cwd, None)?;
        spawn.stdin(Stdio::null());
        let group = start(spawn, writer, ws)?;
        Ok((group, Instant::now()))
    }
}

fn start(
    mut spawn: Command,
    writer: io::PipeWriter,
    ws: &Workspace,
) -> Result<ProcessGroup, String> {
    let stderr = writer
        .try_clone()
        .map_err(|e| format!("cloning output pipe: {e}"))?;
    spawn.stdout(writer).stderr(stderr);
    crate::platform::process::spawn_group_limited(&mut spawn, ws.resource_limits())
        .map(ProcessGroup::new)
        .map_err(|e| {
            crate::tools::exec::shell::discard_unspawned_script(&spawn);
            format!("starting sandboxed shell: {e}")
        })
}

pub(super) fn enqueue(
    ws: &Workspace,
    cwd: &std::path::Path,
    command: &str,
    ring: &Arc<Mutex<Ring>>,
    spool: Option<ArtifactSpool>,
    stop: &Arc<AtomicBool>,
    ticket: Arc<Ticket>,
) -> Result<Pipe, String> {
    let (reader, writer) = io::pipe().map_err(|e| e.to_string())?;
    let pending = Arc::new(Pending {
        cancelled: AtomicBool::new(false),
        result: Mutex::new(None),
    });
    let job = pending.clone();
    let (ws, cwd, script) = (ws.clone(), cwd.to_owned(), command.to_owned());
    lock(ring).pending = true;
    let reader = spawn_pipe_reader(reader, false, ring.clone(), spool, stop.clone())
        .map_err(|e| e.to_string())?;
    std::thread::Builder::new()
        .name("dial-bg-admission".into())
        .spawn(move || {
            ticket.wait(|| job.cancelled.load(Ordering::Acquire));
            let mut slot = lock(&job.result);
            let result = job.launch(&ws, cwd, &script, writer);
            match &result {
                Ok((group, _)) => watch(group.id(), Some(&ticket)),
                Err(_) => ticket.release(),
            }
            *slot = Some(result);
            drop(slot);
            wake::notify();
        })
        .map_err(|e| format!("queueing build: {e}"))?;
    Ok((ManagedProcess::Pending(pending), reader, None))
}

pub(super) fn pipe(
    mut spawn: Command,
    ws: &Workspace,
    stdin: bool,
    ring: &Arc<Mutex<Ring>>,
    spool: Option<ArtifactSpool>,
    stop: &Arc<AtomicBool>,
) -> Result<Pipe, String> {
    let (reader, writer) = io::pipe().map_err(|e| format!("creating output pipe: {e}"))?;
    let input = if stdin {
        let (read, write) = io::pipe().map_err(|e| format!("creating stdin pipe: {e}"))?;
        spawn.stdin(read);
        Some(Arc::new(Input::new(Handle::pipe(write), stop.clone())?))
    } else {
        spawn.stdin(Stdio::null());
        None
    };
    let group = ManagedProcess::Group(start(spawn, writer, ws)?);
    let reader = spawn_pipe_reader(reader, false, ring.clone(), spool, stop.clone())
        .map_err(|e| format!("starting output reader: {e}"))?;
    Ok((group, reader, input))
}
