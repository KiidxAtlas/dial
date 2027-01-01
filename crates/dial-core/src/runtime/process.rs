//! Bounded operator subprocesses. Callers own environment and effect policy; this module owns
//! pipes, deadlines, cancellation and process-group cleanup, including unwinding callbacks.
use std::{
    io::{self, Write},
    process::{Child, ChildStdin, Command, ExitStatus, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

/// Descendants of an interrupted command that a signal to its process group would miss.
struct Regrouped(#[cfg(unix)] Vec<crate::platform::procinfo::ProcId>);
impl Regrouped {
    /// Empty once `leader` has exited: a command that ended by itself keeps what it left running.
    #[cfg(unix)]
    fn of(leader: &Child) -> Self {
        Self(match crate::platform::process::exited(leader) {
            Ok(false) => crate::platform::tree_usage::regrouped_descendants(leader.id()),
            _ => Vec::new(),
        })
    }
    /// The Job Object already contains every descendant.
    #[cfg(windows)]
    fn of(_: &Child) -> Self {
        Self()
    }
    #[cfg(unix)]
    fn stop(&self, force: bool) {
        let signal = if force { libc::SIGKILL } else { libc::SIGTERM };
        for process in &self.0 {
            // A group leader's whole group is signalled, including members forked since the scan.
            let _ = process.signal_group(signal) || process.signal(signal);
        }
    }
    #[cfg(windows)]
    fn stop(&self, _force: bool) {}
}

/// Kills the whole process group on drop so nothing outlives its owning operation.
pub struct ProcessGroup {
    child: Child,
    terminated: bool,
}
impl ProcessGroup {
    pub fn new(child: Child) -> Self {
        Self {
            child,
            terminated: false,
        }
    }
    pub fn id(&self) -> u32 {
        self.child.id()
    }
    /// Shared handle for non-reaping observation. Mutable access stays private so callers
    /// cannot release the leader PID before process-group cleanup.
    pub fn child(&self) -> &Child {
        &self.child
    }
    pub fn take_stdin(&mut self) -> Option<ChildStdin> {
        self.child.stdin.take()
    }
    pub fn take_stdout(&mut self) -> Option<std::process::ChildStdout> {
        self.child.stdout.take()
    }
    pub fn take_stderr(&mut self) -> Option<std::process::ChildStderr> {
        self.child.stderr.take()
    }
    /// Clean up descendants while the leader PID is reserved, then reap the leader.
    pub fn wait(&mut self) -> io::Result<ExitStatus> {
        // Observe exit without reaping: signalling after Child::wait would risk PID reuse.
        while !self.terminated && !self.exited()? {
            crate::platform::process::wait_exited(&self.child, Duration::from_millis(100))?;
        }
        self.terminate();
        let status = self.child.wait()?;
        crate::platform::process::forget_group(self.child.id());
        Ok(status)
    }
    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        if self.terminated || self.exited()? {
            self.wait().map(Some)
        } else {
            Ok(None)
        }
    }
    pub fn terminate(&mut self) {
        if !self.terminated {
            let regrouped = Regrouped::of(&self.child);
            let _ = crate::platform::process::terminate_group(self.child.id());
            regrouped.stop(false);
            let _ = crate::platform::process::wait_exited(&self.child, Duration::from_millis(100));
            let _ = crate::platform::process::kill_group(self.child.id());
            regrouped.stop(true);
            self.terminated = true;
        }
    }
    /// Transfers ownership without killing or forgetting the process group.
    pub fn release(mut self) -> Child {
        self.terminated = true;
        let group = std::mem::ManuallyDrop::new(self);
        // SAFETY: ManuallyDrop prevents Drop from running; child is moved exactly once.
        unsafe { std::ptr::read(&group.child) }
    }
    /// The exited leader is not reaped, keeping its PID reserved until cleanup.
    pub fn exited(&self) -> io::Result<bool> {
        crate::platform::process::exited(&self.child)
    }
}
impl Drop for ProcessGroup {
    fn drop(&mut self) {
        self.terminate();
        let _ = self.child.wait();
        crate::platform::process::forget_group(self.child.id());
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stream {
    Stdout,
    Stderr,
}

#[derive(Debug, Clone, Copy)]
pub struct Policy {
    pub timeout: Duration,
    pub stdout_cap: usize,
    pub stderr_cap: usize,
    /// Diagnostics normally retain their tail; protocol hooks can explicitly retain the prefix.
    pub stderr_tail: bool,
    /// Observational hooks may exit deliberately without consuming their event payload.
    pub allow_unconsumed_stdin: bool,
    /// SSH connection masters may survive a successful leader; ordinary commands must not.
    pub retain_descendants: bool,
    /// Detach from the controlling terminal; SSH must never wait for a /dev/tty prompt.
    pub detached: bool,
    pub fail_on_output_limit: bool,
    /// Unknown external commands are conservatively effectful; fixed read operations opt out.
    pub may_mutate: bool,
}
impl Policy {
    pub fn bounded(timeout: Duration, stdout_cap: usize) -> Self {
        Self {
            timeout,
            stdout_cap,
            stderr_cap: 64 * 1024,
            stderr_tail: true,
            allow_unconsumed_stdin: false,
            retain_descendants: false,
            detached: false,
            fail_on_output_limit: false,
            may_mutate: true,
        }
    }
    pub fn ssh(timeout: Duration, stdout_cap: usize) -> Self {
        Self {
            retain_descendants: true,
            detached: true,
            ..Self::bounded(timeout, stdout_cap)
        }
    }
}

#[derive(Debug)]
pub struct Finished {
    pub status: Option<ExitStatus>,
    pub stdout: Vec<u8>,
    pub stdout_total: usize,
    pub stderr: Vec<u8>,
    pub stderr_total: usize,
    pub timed_out: bool,
    pub cancelled: bool,
    pub started: bool,
    pub output_limited: bool,
    pub output_incomplete: bool,
    pub io_error: Option<String>,
}
impl Finished {
    pub fn success(&self) -> bool {
        !self.timed_out
            && !self.cancelled
            && !self.output_limited
            && self.io_error.is_none()
            && self.status.is_some_and(|status| status.success())
    }
    pub fn code(&self) -> Option<i32> {
        self.status.and_then(|status| status.code())
    }
    pub fn tool_status(&self) -> super::execution::ToolStatus {
        use super::execution::ToolStatus;
        if self.cancelled {
            ToolStatus::Aborted
        } else if self.timed_out {
            ToolStatus::Timeout
        } else if self.success() {
            ToolStatus::Ok
        } else {
            ToolStatus::Error
        }
    }
    pub fn execution(&self, may_mutate: bool) -> super::execution::Execution {
        // A timeout whose leader was reaped after the group kill is an ordinary failure: nothing
        // still runs and any partial effects are on disk to inspect, like a non-zero exit.
        let reaped_timeout = self.timed_out && self.status.is_some();
        super::execution::Execution {
            status: Some(self.tool_status()),
            effects: if !self.started || !may_mutate {
                super::execution::Effects::None
            } else if self.cancelled
                || (self.timed_out && !reaped_timeout)
                || self.output_limited
                || self.io_error.is_some()
            {
                super::execution::Effects::Unknown
            } else {
                super::execution::Effects::Known
            },
            changed_paths: Vec::new(),
            process: Some(self.outcome()),
            output: Some(self.output_integrity()),
            ..Default::default()
        }
    }
    pub fn stdout_text(&self) -> String {
        self.text(Stream::Stdout)
    }
    pub fn text(&self, stream: Stream) -> String {
        let (bytes, total) = match stream {
            Stream::Stdout => (&self.stdout, self.stdout_total),
            Stream::Stderr => (&self.stderr, self.stderr_total),
        };
        let mut text = String::from_utf8_lossy(bytes).into_owned();
        if total > bytes.len() {
            text.push_str(&format!(
                "\n[{} bytes omitted by the capture limit]",
                total - bytes.len()
            ));
        }
        if self.output_incomplete {
            text.push_str("\n[output may be incomplete: a background process kept the pipe open]");
        }
        text
    }
    pub fn stderr_text(&self, max: usize) -> String {
        let text = String::from_utf8_lossy(&self.stderr);
        let text = text.trim();
        if text.len() <= max {
            return text.to_owned();
        }
        let start = text.ceil_char_boundary(text.len() - max);
        format!("…{}", &text[start..])
    }
    pub fn output_integrity(&self) -> super::execution::OutputIntegrity {
        use super::execution::{Completeness, OutputIntegrity};
        let original = (self.stdout_total + self.stderr_total) as u64;
        let retained = (self.stdout.len() + self.stderr.len()) as u64;
        OutputIntegrity {
            capture: if !self.started {
                Completeness::Unknown
            } else if self.output_incomplete || self.io_error.is_some() {
                Completeness::Partial
            } else {
                Completeness::Complete
            },
            retention: if original == retained {
                Completeness::Complete
            } else {
                Completeness::Partial
            },
            original_bytes: Some(original),
            retained_bytes: Some(retained),
            omitted_bytes: Some(original.saturating_sub(retained)),
            ..Default::default()
        }
    }
    pub fn outcome(&self) -> super::execution::ProcessOutcome {
        super::execution::ProcessOutcome {
            started: self.started,
            exit_code: self.code(),
            signal: self
                .status
                .as_ref()
                .and_then(crate::platform::process::exit_signal),
            timed_out: self.timed_out,
            cancelled: self.cancelled,
            output_complete: !self.output_incomplete
                && !self.output_limited
                && self.stdout_total == self.stdout.len()
                && self.stderr_total == self.stderr.len()
                && self.io_error.is_none(),
        }
    }
    pub fn failure(&self, what: &str, timeout: Duration) -> String {
        if self.cancelled {
            return format!("{what}: cancelled");
        }
        if self.timed_out {
            return format!("{what}: timed out after {}s", timeout.as_secs());
        }
        if self.output_limited {
            return format!("{what}: output exceeds the capture limit");
        }
        if let Some(error) = &self.io_error {
            return format!("{what}: {error}");
        }
        let detail = self.stderr_text(2000);
        let code = self.code().map_or_else(
            || "terminated by a signal".into(),
            |n| format!("exit code {n}"),
        );
        if detail.is_empty() {
            format!("{what}: {code}")
        } else {
            format!("{what}: {detail} ({code})")
        }
    }
}

struct OwnedChild {
    child: Child,
    reaped: bool,
}
impl OwnedChild {
    fn kill(&mut self) {
        let regrouped = Regrouped::of(&self.child);
        let _ = crate::platform::process::kill_group(self.child.id());
        let _ = self.child.kill();
        regrouped.stop(true);
    }
    /// Kills the group, then signals it again once the leader has exited but is still unreaped
    /// (its PID, and so the group, stays reserved). A descendant forked while the first
    /// `killpg` was being delivered can miss it on macOS and keep the output pipes open.
    fn kill_and_reap(&mut self) -> Option<ExitStatus> {
        self.kill();
        let _ = crate::platform::process::wait_exited(&self.child, Duration::from_millis(100));
        let _ = crate::platform::process::kill_group(self.child.id());
        self.reap()
    }
    fn reap(&mut self) -> Option<ExitStatus> {
        let status = self.child.wait().ok();
        self.reaped = status.is_some();
        if self.reaped {
            crate::platform::process::forget_group(self.child.id());
        }
        status
    }
}
impl Drop for OwnedChild {
    fn drop(&mut self) {
        if !self.reaped {
            let _ = self.kill_and_reap();
        }
    }
}

#[cfg(unix)]
type Input = ChildStdin;
#[cfg(windows)]
type Input = crate::platform::io::QueuedWriter<ChildStdin>;
fn input(pipe: ChildStdin) -> io::Result<Input> {
    #[cfg(unix)]
    {
        crate::platform::io::set_nonblocking(&pipe)?;
        Ok(pipe)
    }
    #[cfg(windows)]
    {
        Ok(crate::platform::io::QueuedWriter::new(pipe, 64 * 1024))
    }
}

pub fn run(
    command: Command,
    stdin: Option<Vec<u8>>,
    timeout: Duration,
    stdout_cap: usize,
    cancel: &AtomicBool,
    on_chunk: &mut dyn FnMut(Stream, &[u8]),
) -> Result<Finished, String> {
    run_with_policy(
        command,
        stdin,
        Policy::bounded(timeout, stdout_cap),
        cancel,
        on_chunk,
    )
}

pub fn run_with_policy(
    command: Command,
    stdin: Option<Vec<u8>>,
    policy: Policy,
    cancel: &AtomicBool,
    on_chunk: &mut dyn FnMut(Stream, &[u8]),
) -> Result<Finished, String> {
    run_with_control(
        command,
        stdin,
        policy,
        &|| cancel.load(Ordering::Acquire),
        on_chunk,
    )
}

/// Waits between polls of a quiet child: short at first, so a command that finishes in a few
/// milliseconds is not held for a full interval, then doubling to the ceiling for long ones.
const MIN_IDLE_POLL: Duration = Duration::from_micros(250);
const MAX_IDLE_POLL: Duration = Duration::from_millis(5);

pub fn run_with_control(
    command: Command,
    stdin: Option<Vec<u8>>,
    policy: Policy,
    cancelled: &dyn Fn() -> bool,
    on_chunk: &mut dyn FnMut(Stream, &[u8]),
) -> Result<Finished, String> {
    run_observed(command, stdin, policy, cancelled, &mut |_| {}, on_chunk)
}

/// [`run_with_control`] that also reports the process id once the command has started.
pub fn run_observed(
    mut command: Command,
    stdin: Option<Vec<u8>>,
    policy: Policy,
    cancelled: &dyn Fn() -> bool,
    on_start: &mut dyn FnMut(u32),
    on_chunk: &mut dyn FnMut(Stream, &[u8]),
) -> Result<Finished, String> {
    let mut result = Finished {
        status: None,
        stdout: Vec::new(),
        stdout_total: 0,
        stderr: Vec::new(),
        stderr_total: 0,
        timed_out: false,
        cancelled: false,
        started: false,
        output_limited: false,
        output_incomplete: false,
        io_error: None,
    };
    if cancelled() {
        result.cancelled = true;
        super::execution::process_status(super::execution::ToolStatus::Aborted);
        return Ok(result);
    }
    let program = command.get_program().to_string_lossy().into_owned();
    command
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    if policy.detached {
        use std::os::unix::process::CommandExt;
        // SAFETY: setsid is async-signal-safe; no parent memory is touched.
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() == -1 {
                    Err(io::Error::last_os_error())
                } else {
                    Ok(())
                }
            });
        }
    }
    #[cfg(unix)]
    let child = if policy.detached {
        crate::platform::process::spawn(&mut command)
    } else {
        crate::platform::process::spawn_group(&mut command)
    };
    #[cfg(not(unix))]
    let child = crate::platform::process::spawn_group(&mut command);
    let mut owner = OwnedChild {
        child: child.map_err(|error| format!("starting {program}: {error}"))?,
        reaped: false,
    };
    result.started = true;
    on_start(owner.child.id());
    let mut out = owner.child.stdout.take();
    let mut err = owner.child.stderr.take();
    let setup = (|| -> io::Result<Option<Input>> {
        if let Some(pipe) = &out {
            crate::platform::io::set_nonblocking(pipe)?;
        }
        if let Some(pipe) = &err {
            crate::platform::io::set_nonblocking(pipe)?;
        }
        owner.child.stdin.take().map(input).transpose()
    })();
    let mut writer = match setup {
        Ok(writer) => writer,
        Err(error) => {
            result.io_error = Some(format!("preparing pipes: {error}"));
            result.output_incomplete = true;
            result.status = owner.kill_and_reap();
            if policy.may_mutate {
                super::execution::process_failure(result.tool_status());
            }
            return Ok(result);
        }
    };
    let bytes = stdin.unwrap_or_default();
    let mut written = 0;
    let started = Instant::now();
    let mut exited_at = None;
    let mut buffer = [0u8; 16 * 1024];
    let mut failed_at: Option<Instant> = None;
    let mut idle = MIN_IDLE_POLL;
    loop {
        let mut progress = false;
        for stream in [Stream::Stdout, Stream::Stderr] {
            let read = match stream {
                Stream::Stdout => out
                    .as_mut()
                    .map(|pipe| crate::platform::io::read_nonblocking(pipe, &mut buffer)),
                Stream::Stderr => err
                    .as_mut()
                    .map(|pipe| crate::platform::io::read_nonblocking(pipe, &mut buffer)),
            };
            match read {
                Some(Ok(0)) => match stream {
                    Stream::Stdout => out = None,
                    Stream::Stderr => err = None,
                },
                Some(Ok(n)) => {
                    progress = true;
                    match stream {
                        Stream::Stdout => {
                            result.stdout_total = result.stdout_total.saturating_add(n);
                            let keep = n.min(policy.stdout_cap.saturating_sub(result.stdout.len()));
                            result.stdout.extend_from_slice(&buffer[..keep]);
                        }
                        Stream::Stderr => {
                            result.stderr_total = result.stderr_total.saturating_add(n);
                            if policy.stderr_tail {
                                result.stderr.extend_from_slice(&buffer[..n]);
                                let excess = result.stderr.len().saturating_sub(policy.stderr_cap);
                                if excess != 0 {
                                    result.stderr.drain(..excess);
                                }
                            } else {
                                let keep =
                                    n.min(policy.stderr_cap.saturating_sub(result.stderr.len()));
                                result.stderr.extend_from_slice(&buffer[..keep]);
                            }
                        }
                    }
                    on_chunk(stream, &buffer[..n]);
                }
                Some(Err(error))
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                    ) => {}
                Some(Err(error)) => result.io_error = Some(format!("reading {stream:?}: {error}")),
                None => {}
            }
        }
        let mut ignore_input = false;
        if let Some(pipe) = &mut writer {
            if written < bytes.len() {
                match pipe.write(&bytes[written..]) {
                    Ok(0) if policy.allow_unconsumed_stdin => ignore_input = true,
                    Ok(0) => result.io_error = Some("stdin closed before delivery".into()),
                    Ok(n) => {
                        written += n;
                        progress = true;
                    }
                    Err(error)
                        if matches!(
                            error.kind(),
                            io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                        ) => {}
                    Err(error)
                        if policy.allow_unconsumed_stdin
                            && error.kind() == io::ErrorKind::BrokenPipe =>
                    {
                        ignore_input = true
                    }
                    Err(error) => result.io_error = Some(format!("writing stdin: {error}")),
                }
            }
            if !ignore_input && written == bytes.len() {
                match pipe.flush() {
                    Ok(()) => writer = None,
                    Err(error)
                        if matches!(
                            error.kind(),
                            io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                        ) => {}
                    Err(error)
                        if policy.allow_unconsumed_stdin
                            && error.kind() == io::ErrorKind::BrokenPipe =>
                    {
                        ignore_input = true;
                    }
                    Err(error) => result.io_error = Some(format!("flushing stdin: {error}")),
                }
            }
        }
        if ignore_input {
            writer = None;
        }
        if exited_at.is_none() {
            match crate::platform::process::exited(&owner.child) {
                Ok(true) => {
                    if writer.is_some() && !policy.allow_unconsumed_stdin {
                        result.io_error = Some("process exited before stdin delivery".into());
                    }
                    // Reserve the leader PID until descendants are cleaned up.
                    result.status = if policy.retain_descendants {
                        owner.reap()
                    } else {
                        owner.kill_and_reap()
                    };
                    exited_at = Some(Instant::now());
                    writer = None;
                }
                Ok(false) => {}
                Err(error) => result.io_error = Some(format!("observing {program}: {error}")),
            }
        }
        result.cancelled |= cancelled();
        result.timed_out |=
            exited_at.is_none() && !policy.timeout.is_zero() && started.elapsed() >= policy.timeout;
        result.output_limited |= policy.fail_on_output_limit
            && (result.stdout_total > policy.stdout_cap || result.stderr_total > policy.stderr_cap);
        if result.cancelled
            || result.timed_out
            || result.output_limited
            || result.io_error.is_some()
        {
            if failed_at.is_none() {
                if !owner.reaped {
                    result.status = owner.kill_and_reap();
                    exited_at = Some(Instant::now());
                }
                writer = None;
                failed_at = Some(Instant::now());
            }
            if out.is_none() && err.is_none() {
                break;
            }
            if failed_at.is_some_and(|at| at.elapsed() >= Duration::from_millis(300)) {
                result.output_incomplete = true;
                break;
            }
        }
        if let Some(at) = exited_at {
            if out.is_none() && err.is_none() {
                break;
            }
            if at.elapsed() >= Duration::from_millis(300) {
                result.output_incomplete = true;
                break;
            }
        }
        if progress {
            idle = MIN_IDLE_POLL;
        } else {
            std::thread::sleep(idle);
            idle = (idle * 2).min(MAX_IDLE_POLL);
        }
    }
    result.output_incomplete = out.is_some() || err.is_some();
    if result.cancelled || result.timed_out {
        super::execution::process_status(result.tool_status());
    }
    if result.execution(policy.may_mutate).effects == super::execution::Effects::Unknown {
        super::execution::process_failure(result.tool_status());
    }
    Ok(result)
}

#[cfg(all(test, unix))]
mod tests;
