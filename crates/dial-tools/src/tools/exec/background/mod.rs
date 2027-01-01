//! The `bg` tool: long-running processes (dev servers, watchers) that outlive a single call.
//!
//! Commands use `shell_command_mode`: POSIX commands use bash's sandbox policy and scrubbed
//! environment; Windows commands use PowerShell only with explicit unsandboxed opt-in. Owned groups
//! (or private PTY sessions) are retained across turns without global shell state.
//! Stdout/stderr are spooled to artifact storage before the bounded display ring. Artifact failures
//! are reported without interrupting a live process; pipe read failures stop the process group.
//! `output`/`wait` and heartbeat notifications use independent cursors, so UI updates do not
//! consume model-visible output. Limits: eight running processes and 256 KiB retained for
//! immediate display per process. `kill`, tool/session drop and observed leader exit kill the
//! owned process group or Windows Job Object. POSIX descendants that make a new group/session can
//! escape group cleanup; Linux's sandbox PID namespace additionally contains them. Abrupt host
//! termination may prevent cleanup. Kill and drop stop each reader, which drains for at most 300ms
//! and then closes Dial's read side. An open pipe/PTY is therefore left behind only as an
//! explicitly incomplete saved artifact: an escaped descendant keeps running, but it does not keep
//! Dial's reader, spool or ring alive.
//! Input is capped at 64 KiB per call, cancellable and optionally deadline-bound; partial bytes
//! cannot be rolled back. Pipes close explicitly for EOF. Canonical PTYs receive VEOF while
//! keeping output open; raw PTYs have no half-close. Port readiness requires lsof-proven owned
//! listeners and network permission, except an unsandboxed job probed on loopback; Linux sandbox
//! namespace ownership fails closed.

pub mod durable;
pub mod handoff;
mod input;
mod monitor;
mod readiness;
mod table;
pub(in crate::tools::exec) use table::Idle;
mod wake;
pub use wake::notify_cancel;
#[cfg(all(test, unix))]
mod tests;
#[cfg(test)]
mod tool_tests;

use crate::config::types::Config;
use crate::runtime::execution::{
    Completeness, ObservationKind, OutputIntegrity, ProcessOutcome, ShellLaunch, ShellStdin,
};
use crate::tools::integrations::ext::{
    JobEntry, JobPtyView, JobsView, Tool, ToolContext, ToolEvent,
};
use crate::tools::{
    ToolOutput, Workspace, opt_bool, opt_str, opt_u64, present, req_str, tool_schema,
};
use monitor::FAILURE_LINE;
use readiness::Ready;
use regex::{Regex, RegexBuilder};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
pub use table::CellJob;
use table::{Attachment, Ring, Snapshot, State, Table, kill_all_entries, kill_entry, lock};

/// A foreground job transferred to the managed background owner: a shell command that outlived its
/// wait, or a native eval cell moved off its controller.
pub enum AdoptedJob {
    Shell(Box<crate::tools::exec::shell::ForegroundJob>),
    Queued(Box<QueuedShell>),
    Cell(CellJob),
    Tool(ToolJob),
    StreamingTool(StreamingToolJob),
}

/// An authorized shell command that has not started because every build slot is taken.
pub struct QueuedShell {
    pub(crate) workspace: Workspace,
    pub(crate) command: String,
    pub(crate) cwd: std::path::PathBuf,
    pub(crate) requested: bool,
}

/// Finite tool work already admitted by the controller through normal authorization.
/// Cancellation is cooperative; the owner retains a killed job until its callback returns.
/// Drop requests cancellation but cannot hard-stop a callback that ignores the flag.
/// Results above 8 MiB (serialized) become explicit retention failures, never apparent successes.
pub struct ToolJob {
    pub name: Option<String>,
    pub command: String,
    pub work: Box<dyn FnOnce(Arc<AtomicBool>) -> ToolOutput + Send>,
}

type StreamingToolWork =
    dyn FnOnce(Arc<AtomicBool>, &(dyn Fn(ToolEvent) + Sync)) -> ToolOutput + Send;

/// A finite tool job with events from a trusted built-in admitted by the controller.
/// Never wire extension, user, or remote event streams to this callback. The owner accepts only
/// GitHub job failure notifications and neutral progress, attributing both to the owned job.
pub struct StreamingToolJob {
    pub name: Option<String>,
    pub command: String,
    pub work: Box<StreamingToolWork>,
}

/// Validated tool launch; parsing does not authorize or execute the nested call.
pub struct ToolCallRequest {
    pub name: Option<String>,
    pub tool: String,
    pub arguments: Value,
}

pub fn tool_call_request(args: &Value) -> Result<Option<ToolCallRequest>, String> {
    let Some(call) = args.get("call").filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    if req_str(args, "action")? != "start" {
        return Err("call is only supported by bg start".into());
    }
    if args.get("command").is_some_and(|v| !v.is_null()) {
        return Err("bg start requires exactly one of command or call".into());
    }
    let object = args.as_object().ok_or("bg arguments must be an object")?;
    if let Some((field, _)) = object.iter().find(|(key, value)| {
        !value.is_null() && !matches!(key.as_str(), "action" | "name" | "call")
    }) {
        return Err(format!(
            "{field} is not supported for background tool calls"
        ));
    }
    let call = call.as_object().ok_or("call must be an object")?;
    if call.len() != 2 || !call.contains_key("name") || !call.contains_key("arguments") {
        return Err("call requires only name and arguments".into());
    }
    let tool = call["name"]
        .as_str()
        .filter(|name| !name.trim().is_empty())
        .ok_or("call.name must be a nonempty string")?
        .to_owned();
    let arguments = call["arguments"]
        .as_object()
        .ok_or("call.arguments must be an object")?;
    let name = opt_str(args, "name")?.map(str::to_owned);
    if let Some(name) = &name {
        table::validate_name(name)?;
    }
    Ok(Some(ToolCallRequest {
        name,
        tool,
        arguments: Value::Object(arguments.clone()),
    }))
}

const MAX_COMMAND: usize = 64 * 1024;
const MAX_PATTERN: usize = 512;
const MAX_INPUT: usize = 64 * 1024;
/// How long a controller waits for a job to accept typed input before reporting a partial write.
const USER_INPUT_WAIT: Duration = Duration::from_millis(500);
/// Most bytes one `output` call returns; the rest of a larger burst is reported as omitted.
const MAX_OUTPUT: usize = 32 * 1024;
/// 16 hex digits, two separators, and two unsigned 64-bit decimal fields.
const MAX_OUTPUT_CURSOR: usize = 58;
const MAX_MATCH_LINE: usize = 300;
const MAX_LISTED_COMMAND: usize = 80;
const DEFAULT_WAIT_SECS: u64 = 5;
const MAX_WAIT_SECS: u64 = 300;
/// Direct calls and piped stdin need a short window to inspect possible prompts.
const PLAIN_WAIT_SECS: u64 = 3;
/// Bound event-driven waits and unattended exit-only waits even for silent jobs.
const BOUNDED_WAIT_SECS: u64 = 60;
/// Lines of new output a timed-out wait shows; `output` still returns all of it.
const TIMEOUT_TAIL_LINES: usize = 5;

/// Don't spend repeated model requests re-waiting at the bounded cap.
fn capped_wait_hint(
    name: &str,
    secs: u64,
    startup: bool,
    condition: bool,
    until_exit: bool,
) -> Option<String> {
    (!startup && secs >= MAX_WAIT_SECS).then(|| {
        format!(
            "[hint] {name} outlasted the longest bounded wait. A wait without `timeout` is normally bounded. For an unlimited session wait use `timeout: 0`{}: it returns when {name} {} (a new user message, an interrupt or the run's time limit still stops the wait).",
            if until_exit { " and keep `until_exit: true`" } else { "" },
            if condition { "is ready or exits" } else if until_exit { "exits" } else { "exits or prints a failure line" }
        )
    })
}

/// How often a wait wakes by itself so a silent job's idle readings are taken.
const IDLE_CHECK: Duration = Duration::from_secs(1);
/// How long an `until_exit` wait gives a job that printed a failure to exit by itself, so a
/// command that fails at once still returns its complete exit receipt.
const FAILURE_EXIT_GRACE: Duration = Duration::from_secs(3);
/// Observe a terminal's initial state without turning launch into an unbounded foreground run.
const PTY_STARTUP: Duration = Duration::from_secs(1);

enum WaitFor {
    Requested(Option<Ready>),
    PtyStartup,
}

const DESCRIPTION: &str = "Run background jobs. Exits arrive automatically. Continue other work; wait only when blocked (job or worker events). Use output for logs and kill to stop.";

/// Owns every background process; dropping it kills them all (each entry kills its process
/// group when dropped).
pub struct Background {
    table: Mutex<Table>,
    interrupt: AtomicBool,
    /// False under `--no-pty`: `start` rejects `pty=true`.
    pty_allowed: bool,
    /// Set by the controller for print/RPC runs nobody can steer; bounds exit-only waits.
    unattended: AtomicBool,
}

/// The tools this module contributes, for `Registry::standard`.
pub fn tools(config: &Config) -> Vec<Arc<dyn Tool>> {
    let background = Arc::new(Background {
        table: Mutex::new(Table::default()),
        interrupt: AtomicBool::new(false),
        pty_allowed: !config.shell.no_pty,
        unattended: AtomicBool::new(false),
    });
    vec![
        background.clone(),
        Arc::new(monitor::Monitor::new(Some(background))),
    ]
}

impl Background {
    /// Write keyboard bytes to a running PTY job from the interactive UI.
    pub fn attach_user_pty(&self, name: &str, bytes: &[u8]) -> Result<usize, String> {
        self.write_user_pty(name, None, bytes, None)
    }

    fn running_pty<'a>(table: &'a Table, name: &str) -> Result<&'a table::Proc, String> {
        table
            .procs
            .iter()
            .find(|proc| proc.name == name && proc.terminal && proc.is_running())
            .ok_or_else(|| format!("{name:?} is not a running PTY job"))
    }

    fn pty_input<'a>(
        proc: &'a table::Proc,
        instance: Option<&str>,
    ) -> Result<&'a Arc<input::Input>, String> {
        let input = proc
            .input
            .as_ref()
            .ok_or_else(|| format!("{:?} has no PTY input", proc.name))?;
        if instance.is_some_and(|id| id != input.instance) {
            return Err("the attached PTY instance changed; inspect and attach again".into());
        }
        Ok(input)
    }

    fn write_user_pty(
        &self,
        name: &str,
        instance: Option<&str>,
        bytes: &[u8],
        end: Option<Instant>,
    ) -> Result<usize, String> {
        static NO_CANCEL: AtomicBool = AtomicBool::new(false);
        if bytes.len() > MAX_INPUT {
            return Err(format!("interactive PTY input exceeds {MAX_INPUT} bytes"));
        }
        let input = {
            let table = self.refreshed_table();
            Self::pty_input(Self::running_pty(&table, name)?, instance)?.clone()
        };
        // A clone can only write to this exact process's master, never to a name reused later.
        input.write(bytes, end, &NO_CANCEL, &NO_CANCEL)
    }

    /// Job table and the attached job's output. Pipe views never consume the tool-output cursor.
    pub fn jobs_view(&self, attached: Option<&str>) -> JobsView {
        let table = self.refreshed_table();
        let jobs = table
            .procs
            .iter()
            .map(|proc| JobEntry {
                name: proc.name.clone(),
                instance: proc.instance,
                command: proc.command.clone(),
                status: proc.state.label(),
                elapsed_secs: proc.uptime(),
                activity: proc.activity(),
                typical_secs: proc.typical(),
                process_outcome: {
                    let ring = lock(&proc.ring);
                    (!ring.tool_job).then(|| proc.state.outcome(&ring))
                },
                running: proc.is_running(),
                stop_requested: lock(&proc.ring).stop_requested,
                terminal: proc.terminal,
                stdin: !proc.terminal
                    && proc.is_running()
                    && proc.input.as_ref().is_some_and(|input| input.is_open()),
            })
            .collect();
        let (screen, cursor, terminal) = attached
            .and_then(|name| table.procs.iter().find(|proc| proc.name == name))
            .map(|proc| {
                let ring = lock(&proc.ring);
                let terminal = ring.terminal_view();
                let rows = if terminal.is_some() {
                    Vec::new()
                } else {
                    ring.text().lines().map(str::to_owned).collect()
                };
                (rows, None, terminal)
            })
            .unwrap_or_default();
        JobsView {
            jobs,
            screen,
            cursor,
            terminal,
        }
    }

    fn table(&self) -> MutexGuard<'_, Table> {
        lock(&self.table)
    }

    fn refreshed_table(&self) -> MutexGuard<'_, Table> {
        let mut table = self.table();
        table.refresh();
        table
    }

    fn emit_call_notifications(&self, on_event: Option<&(dyn Fn(ToolEvent) + Sync)>) {
        if let Some(emit) = on_event {
            // Drop the table lock before calling the observer.
            let events = self.table().drain_call_notifications();
            for event in events {
                emit(event);
            }
        }
    }

    fn run_action(
        &self,
        ctx: &ToolContext,
        args: &Value,
        on_event: Option<&(dyn Fn(ToolEvent) + Sync)>,
        cancel: &AtomicBool,
    ) -> ToolOutput {
        let interrupted = self.interrupt.swap(false, Ordering::AcqRel);
        if cancel.load(Ordering::Acquire) || interrupted {
            return super::execution::cancelled("bg", "cancelled before background action");
        }
        let output = self
            .dispatch(ctx.workspace, args, on_event, cancel)
            .unwrap_or_else(ToolOutput::err);
        // A cancel that arrived after this call began belongs to it, not to the next call.
        self.interrupt.store(false, Ordering::Release);
        self.emit_call_notifications(on_event);
        output
    }

    /// Appended when a session start names `lifetime`, which only durable jobs honour.
    const SESSION_LIFETIME_NOTE: &str = "\n[lifetime ignored: this is a session job, which runs until it exits, is killed or the session ends; start with persist=true for a job that stops after `lifetime` and survives restarts]";

    fn dispatch(
        &self,
        ws: &Workspace,
        args: &Value,
        on_event: Option<&(dyn Fn(ToolEvent) + Sync)>,
        cancel: &AtomicBool,
    ) -> Result<ToolOutput, String> {
        if tool_call_request(args)?.is_some() {
            return Err("background tool calls require controller admission; this direct tool context cannot launch them".into());
        }
        let persist = opt_bool(args, "persist")?;
        if present(args, "cursor") {
            if req_str(args, "action")? != "output" {
                return Err("cursor is accepted only by output".into());
            }
            if persist {
                return Err(
                    "cursor is not supported for durable jobs; omit it for a snapshot".into(),
                );
            }
        }
        if present(args, "until_exit") && (persist || req_str(args, "action")? != "wait") {
            return Err("until_exit is accepted only by session wait".into());
        }
        if persist {
            return durable::dispatch(ws, args, cancel, &self.interrupt);
        }
        // A session job has no deadline of its own. A start that names one still starts the job
        // the caller asked for and says so, instead of failing and stranding the waits after it.
        if present(args, "lifetime") {
            if req_str(args, "action")? != "start" {
                return Err("lifetime is accepted only by start; with start, persist=true makes a durable job that stops after lifetime".into());
            }
            opt_u64(args, "lifetime")?;
            let mut output = self.start(ws, args, on_event, cancel)?;
            output.text.push_str(Self::SESSION_LIFETIME_NOTE);
            return Ok(output);
        }
        match req_str(args, "action")? {
            "start" => self.start(ws, args, on_event, cancel),
            "list" => Ok(self.list()),
            "output" => self.output(ws, args),
            "wait" => self.wait(
                ws,
                args,
                on_event,
                cancel,
                WaitFor::Requested(Ready::parse(args)?),
                None,
            ),
            "input" | "close_stdin" | "resize" => self.input(args, cancel),
            "kill" => self.kill(args),
            other => Err(format!(
                "unknown action {other:?}; use start, list, output, wait, input, close_stdin, resize or kill"
            )),
        }
    }

    fn start(
        &self,
        ws: &Workspace,
        args: &Value,
        on_event: Option<&(dyn Fn(ToolEvent) + Sync)>,
        cancel: &AtomicBool,
    ) -> Result<ToolOutput, String> {
        let command = req_str(args, "command")?;
        if command.trim().is_empty() {
            return Err("command must not be empty".to_string());
        }
        if command.len() > MAX_COMMAND {
            return Err(format!("command is longer than {MAX_COMMAND} bytes"));
        }
        let ready = Ready::parse(args)?;
        if ready.is_some() && opt_str(args, "name")?.is_none() {
            return Err("named service readiness requires an explicit name".into());
        }
        if ready.is_some() {
            if present(args, "until") {
                return Err("use either until or ready.log, not both".into());
            }
            opt_u64(args, "timeout")?;
        }
        if let Some(refusal) = ready
            .as_ref()
            .and_then(|ready| ready.port)
            .and_then(|address| port_probe_refusal(ws, address, network_allowed(ws)))
        {
            return Err(refusal.into());
        }
        #[cfg(target_os = "linux")]
        if ready.as_ref().is_some_and(|ready| ready.port.is_some()) && !ws.unsandboxed {
            return Err("port readiness cannot prove listener ownership across the Linux sandbox PID namespace; use ready.log instead".into());
        }
        let pty = opt_bool(args, "pty")?;
        if pty && !self.pty_allowed {
            return Ok(
                ToolOutput::err("pty is disabled by --no-pty; start without pty=true")
                    .with_effects(crate::runtime::execution::Effects::None),
            );
        }
        let stdin = opt_bool(args, "stdin")?;
        let rows = dimension(args, "rows", 24)?;
        let cols = dimension(args, "cols", 80)?;
        let cwd = match opt_str(args, "cwd")? {
            Some(dir) => ws.resolve(dir)?,
            None => ws.root.clone(),
        };
        if !cwd.is_dir() {
            return Err(format!("cwd {} is not a directory", ws.rel(&cwd)));
        }
        if let Some(refusal) = crate::tools::exec::cargo_target::preflight(ws, command) {
            return Ok(refusal);
        }
        if let Some(refusal) = crate::tools::exec::git_guard::guard(ws, command, &cwd) {
            return Ok(refusal);
        }
        let duplicates = self.table().running_same_work(command);
        let (name, pid, instance, capture_error) = self.table().start(
            ws,
            opt_str(args, "name")?,
            command,
            &cwd,
            Attachment {
                terminal: pty,
                stdin,
                rows,
                cols,
            },
        )?;
        let launch = ShellLaunch {
            stdin: if pty {
                ShellStdin::Terminal
            } else if stdin {
                ShellStdin::Pipe
            } else {
                ShellStdin::Eof
            },
            terminal_allocated: pty,
            job: Some(name.clone()),
        };
        let started = if pid == 0 {
            match self.table().machine_queue(&name) {
                Some(reason) => format!(
                    "queued {name} in {}: {command}\n{reason}. It starts by itself when one frees.",
                    ws.rel(&cwd)
                ),
                None => format!(
                    "queued {name} behind another build of the same target in {}: {command}",
                    ws.rel(&cwd)
                ),
            }
        } else {
            format!("started {name} (pid {pid}) in {}: {command}", ws.rel(&cwd))
        };
        // Structured so the controller can follow the job without parsing this prose.
        let job = json!({"name": name, "pid": (pid != 0).then_some(pid), "terminal": pty});
        let mut output = if ready.is_some() || pty {
            let (wait_args, wait_for) = if ready.is_some() {
                let mut args = args.clone();
                args["name"] = Value::String(name);
                (args, WaitFor::Requested(ready))
            } else {
                // Startup observation has its own fixed bound, not an implicit readiness regex,
                // input action, or a caller-supplied wait timeout (including unlimited waits).
                (json!({"name": name}), WaitFor::PtyStartup)
            };
            match self.wait(ws, &wait_args, on_event, cancel, wait_for, Some(instance)) {
                Ok(mut output) => {
                    output.text.push_str(&format!("\n{started}"));
                    output
                }
                // The job exists either way; keep its identity with the observation failure.
                Err(error) => {
                    ToolOutput::err(format!("{error}\n{started}; process remains managed by bg"))
                }
            }
        } else {
            // Unlike a readiness or PTY snapshot, this receipt doesn't render the ring.
            match capture_error {
                Some(error) => {
                    ToolOutput::ok(format!("{started}\n[output capture error: {error}]"))
                }
                None => ToolOutput::ok(started),
            }
        };
        if let Some(note) = duplicate_note(&duplicates) {
            output.text.push_str(&note);
        }
        if let Some(note) = crate::tools::exec::cargo_target::low_space_note(ws, command) {
            output.text.push('\n');
            output.text.push_str(&note);
        }
        if let Some(data) = output.data.get_or_insert_with(|| json!({})).as_object_mut() {
            data.insert("job".into(), job);
        }
        Ok(super::execution::with_instance(
            output.with_shell_launch(launch),
            instance,
        ))
    }

    /// The job an action targets: the given `name`, else the only running job, else the only
    /// job. Otherwise the error lists the choices instead of just saying `name` is missing.
    fn target_name(&self, args: &Value) -> Result<String, String> {
        if let Some(name) = opt_str(args, "name")? {
            return Ok(name.to_owned());
        }
        let table = self.refreshed_table();
        let running: Vec<&str> = table
            .procs
            .iter()
            .filter(|proc| proc.is_running())
            .map(|proc| proc.name.as_str())
            .collect();
        match (running.as_slice(), table.procs.as_slice()) {
            ([only], _) => Ok((*only).to_owned()),
            ([], [only]) => Ok(only.name.clone()),
            _ => {
                let all: Vec<&str> = table.procs.iter().map(|proc| proc.name.as_str()).collect();
                Err(if all.is_empty() {
                    "missing required argument \"name\"; no background jobs exist".to_owned()
                } else {
                    format!(
                        "missing required argument \"name\"; choose one of: {}",
                        all.join(", ")
                    )
                })
            }
        }
    }

    /// An unnamed controller-managed wait anchors to the first live job that will end by itself.
    /// The controller yields it when any sibling becomes actionable, so the anchor's own result is
    /// never reported as observed on a sibling's behalf.
    fn wait_target(&self, args: &Value) -> Result<String, String> {
        if !present(args, "name") && super::signals::cooperative_wait() {
            let anchor = self
                .refreshed_table()
                .procs
                .iter()
                .find(|proc| proc.is_running() && !proc.terminal && proc.input.is_none())
                .map(|proc| proc.name.clone());
            if let Some(name) = anchor {
                return Ok(name);
            }
        }
        self.target_name(args)
    }

    /// Advisory phase and historical duration of a live job; never evidence of its outcome.
    fn progress_note(&self, name: &str) -> Option<String> {
        let table = self.table();
        let proc = table.procs.iter().find(|proc| proc.name == name)?;
        let typical = proc.typical().map(|secs| format!("typically {secs}s"));
        let parts: Vec<String> = proc.activity().into_iter().chain(typical).collect();
        (!parts.is_empty()).then(|| parts.join(" · "))
    }

    fn input(&self, args: &Value, cancel: &AtomicBool) -> Result<ToolOutput, String> {
        let name = self.target_name(args)?;
        let name = name.as_str();
        let input = self.table().input(name)?;
        let timeout = super::kernel::deadline(args, 0)?;
        let end = super::kernel::execution_deadline(timeout);
        let action = req_str(args, "action")?;
        let result = match action {
            "input" => {
                let text = req_str(args, "text")?;
                if text.len() > MAX_INPUT {
                    return Err(format!("input exceeds {MAX_INPUT} bytes"));
                }
                let written = input.write(text.as_bytes(), end, cancel, &self.interrupt)?;
                format!("wrote {written} bytes to {name}")
            }
            "close_stdin" => format!("{name}: {}", input.close(end, cancel, &self.interrupt)?),
            "resize" => {
                let rows = dimension(args, "rows", 24)?;
                let cols = dimension(args, "cols", 80)?;
                let pending = self.table().resize(name, rows, cols)?;
                if let Some(pending) = pending {
                    pending.finish(end, cancel, &self.interrupt)?;
                }
                format!("resized {name}")
            }
            _ => unreachable!(),
        };
        Ok(ToolOutput::ok(result))
    }

    fn list(&self) -> ToolOutput {
        let table = self.refreshed_table();
        if table.procs.is_empty() {
            return ToolOutput::ok("no background processes".to_string());
        }
        let running = table.running();
        let mut text = format!(
            "{running} running, {} finished\n",
            table.procs.len() - running
        );
        for proc in &table.procs {
            let bytes = lock(&proc.ring).total;
            let command: String = proc.command.chars().take(MAX_LISTED_COMMAND).collect();
            let ellipsis = if command.len() < proc.command.len() {
                "…"
            } else {
                ""
            };
            text.push_str(&format!(
                "{}  {}  {}{}  up {}s  {bytes} bytes of output{}  $ {command}{ellipsis}\n",
                proc.name,
                pid_label(proc.pid),
                proc.state.label(),
                if proc.terminal { " PTY" } else { "" },
                proc.uptime(),
                proc.activity()
                    .map(|a| format!("  [{a}]"))
                    .unwrap_or_default(),
            ));
        }
        ToolOutput::ok(text)
    }

    fn output(&self, ws: &Workspace, args: &Value) -> Result<ToolOutput, String> {
        let name = self.target_name(args)?;
        let name = name.as_str();
        let tail = tail_lines(args)?;
        let snap = self.table().snapshot(name)?;
        let cursor = opt_str(args, "cursor")?;
        let from = cursor
            .map(|cursor| parse_output_cursor(&snap, cursor))
            .transpose()?;
        snap.settle();
        match from {
            Some(from) => cursor_output(&snap, tail, from),
            None => Ok(snapshot_output(ws, &snap, tail)),
        }
    }

    fn wait(
        &self,
        ws: &Workspace,
        args: &Value,
        on_event: Option<&(dyn Fn(ToolEvent) + Sync)>,
        cancel: &AtomicBool,
        wait_for: WaitFor,
        launched: Option<u64>,
    ) -> Result<ToolOutput, String> {
        let name = self.wait_target(args)?;
        let name = name.as_str();
        let tail = tail_lines(args)?;
        let (ready, startup) = match wait_for {
            WaitFor::Requested(ready) => (ready, false),
            WaitFor::PtyStartup => (None, true),
        };
        let requested_timeout = opt_u64(args, "timeout")?;
        if ready.is_some() && present(args, "until") {
            return Err("use either until or ready.log, not both".into());
        }
        let until_exit = opt_bool(args, "until_exit")?;
        if until_exit && (ready.is_some() || present(args, "until")) {
            return Err("until_exit cannot be combined with until or ready".into());
        }
        if let Some(refusal) = ready
            .as_ref()
            .and_then(|ready| ready.port)
            .and_then(|address| port_probe_refusal(ws, address, network_allowed(ws)))
        {
            return Err(refusal.into());
        }
        #[cfg(target_os = "linux")]
        if ready.as_ref().is_some_and(|ready| ready.port.is_some()) && !ws.unsandboxed {
            return Err("port readiness cannot prove listener ownership across the Linux sandbox PID namespace; use ready.log instead".into());
        }
        let service = ready.is_some();
        let (until, port, ready_timeout) = match ready {
            Some(ready) => (ready.log, ready.port, ready.timeout),
            None => (
                opt_str(args, "until")?.map(compile).transpose()?,
                None,
                None,
            ),
        };
        let initial = self.table().snapshot(name)?;
        if launched.is_some_and(|instance| instance != initial.instance) {
            return Err(format!("not ready: {name} was replaced before observation"));
        }
        let tool_job = lock(&initial.ring).tool_job;
        let conditions = until.is_some() || port.is_some();
        let observation = if conditions {
            ObservationKind::Readiness
        } else {
            ObservationKind::Wait
        };
        if tool_job && conditions {
            return Err(
                "tool jobs support completion waits, not shell readiness conditions".into(),
            );
        }
        // Direct callers lack a controller to wake them when other work becomes actionable.
        let plain = !startup && !service && until.is_none();
        // A finite command that moved here by itself will exit. The controller ends this wait for
        // anything actionable, so a periodic timeout would only spend a model request. A job the
        // caller backgrounded or started may be a service and keeps the bound.
        let moved = self
            .table()
            .procs
            .iter()
            // A background eval cell has no process to watch for a stall, so it keeps the bound.
            .any(|proc| proc.name == name && proc.adopted && !proc.requested && proc.pid != 0);
        let finite = super::signals::cooperative_wait() && moved;
        let unattended = self.unattended.load(Ordering::Acquire);
        let secs = match requested_timeout {
            // Dial moved this finite command here and delivers its exit, failures and stalls,
            // so a timeout would only return "still running". Unattended runs keep their bound.
            Some(_) if finite && plain && !until_exit && !initial.terminal && !unattended => 0,
            Some(secs) => secs.min(MAX_WAIT_SECS),
            None if !plain || initial.terminal => DEFAULT_WAIT_SECS,
            None if !until_exit
                && (!super::signals::cooperative_wait()
                    || initial
                        .shell_launch
                        .as_ref()
                        .is_some_and(|launch| launch.stdin == ShellStdin::Pipe)) =>
            {
                PLAIN_WAIT_SECS
            }
            None if unattended || !(until_exit || finite) => BOUNDED_WAIT_SECS,
            None => 0,
        };
        let secs = ready_timeout.unwrap_or(secs);
        let deadline = if startup {
            Some(Instant::now() + PTY_STARTUP)
        } else {
            super::kernel::execution_deadline(Duration::from_secs(secs))
        };
        // A bounded wait already returns control at its deadline. Only an unbounded unattended
        // wait needs an early chance to replace an oversized check.
        let early_check_in = deadline.is_none() && moved && plain && unattended;
        if early_check_in {
            self.table().check_in_early(name);
        }
        // Blocking to exit cannot undo a failure the model has already seen. Say so once per
        // job, so it can stop the job or work meanwhile; repeating the wait blocks as requested.
        let warn_on_failure = !until_exit || !lock(&initial.ring).exit_wait_warned;
        // Taken in its own statement: building the reply locks the ring again.
        let reported = if until_exit && warn_on_failure && matches!(initial.state, State::Running) {
            lock(&initial.ring).reported_failure.take()
        } else {
            None
        };
        if let Some(line) = reported {
            lock(&initial.ring).exit_wait_warned = true;
            return Ok(initial.with_launch(
                ToolOutput::ok(format!(
                    "not waiting yet: {name} already reported a failure and is still running\n> {line}\n[hint] Waiting for its exit cannot undo this. If the result is decided, kill {name} and fix it now; otherwise do independent work. Repeat this wait to block until exit anyway."
                ))
                .with_observation(ObservationKind::Wait, false)
                .with_process(process_outcome(&initial)),
            ));
        }
        let mut scanned = ReadinessScan::default();
        let mut matched = None;
        let mut next_probe = Instant::now();
        // Scan from the model's read cursor: an unread failure line is news, a read one is not.
        let mut failure_scan =
            (plain && warn_on_failure && !tool_job && !initial.terminal).then(|| ReadinessScan {
                cursor: lock(&initial.ring).cursor,
                ..ReadinessScan::default()
            });
        // The failure an `until_exit` wait will return with unless the job exits first.
        let mut pending_failure: Option<(Instant, String)> = None;
        // Update the wait card even for quiet jobs without consuming output or waking inference.
        let started = Instant::now();
        let mut last_progress = started;
        let mut progress_bytes = None;
        let mut cadence = Duration::from_secs(1);
        loop {
            let seen = wake::generation();
            self.emit_call_notifications(on_event);
            let hard_cancel = cancel.load(Ordering::Acquire);
            if hard_cancel
                || self.interrupt.load(Ordering::Acquire)
                || super::signals::wait_interrupted()
            {
                self.interrupt.store(false, Ordering::Release);
                // Waiting only observes: the job keeps running under bg either way, so neither
                // ending has effects to inspect. Unknown effects would stop the turn with a
                // misleading "uncertain effects" report and refuse further calls.
                if !hard_cancel && super::signals::steering_requested() {
                    return Ok(initial.with_launch(ToolOutput::ok(format!(
                        "stopped waiting for {name} because a new user message arrived; {name} is still running under bg (use output or wait to check it again)"
                    ))
                    .with_effects(crate::tools::surface::outcome::Effects::None)));
                }
                return Ok(initial.with_launch(super::execution::cancelled(
                    "bg",
                    format!(
                        "cancelled waiting for {name}; background process remains managed by bg"
                    ),
                )));
            }
            let snap = self.table().snapshot(name)?;
            if !Arc::ptr_eq(&snap.ring, &initial.ring) {
                return Err(format!("not ready: {name} was replaced while waiting"));
            }
            if let Some(refusal) =
                port.and_then(|address| port_probe_refusal(ws, address, snap.network))
            {
                return Err(refusal.into());
            }
            let exited = !matches!(snap.state, State::Running);
            if exited {
                snap.settle();
            }
            if startup && (exited || deadline.is_some_and(|end| Instant::now() >= end)) {
                let mut output = snapshot_output(ws, &snap, None);
                if let State::Exited { status, .. } = snap.state {
                    output.is_error |= status.is_none_or(|status| !status.success());
                }
                return Ok(output);
            }
            if matched.is_none()
                && let Some(pattern) = &until
            {
                matched = match find_match_with_store(
                    &snap.ring,
                    snap.terminal,
                    pattern,
                    &mut scanned,
                    ws.artifacts(),
                ) {
                    Ok(matched) => matched,
                    Err(error) => {
                        return Ok(snap.with_launch(
                            ToolOutput::err(format!("not ready: {name}: {error}"))
                                .with_observation(ObservationKind::Readiness, false)
                                .with_process(process_outcome(&snap)),
                        ));
                    }
                };
            }
            let redirected = if failure_scan.is_some() && pending_failure.is_none() && !exited {
                let mut ring = lock(&snap.ring);
                let mut lines = std::mem::take(&mut ring.file_failures);
                // The controller may have collected the line for a notice during this wait.
                if until_exit && lines.is_empty() {
                    lines.extend(ring.reported_failure.take());
                }
                lines
            } else {
                Vec::new()
            };
            if let Some(line) = redirected.last() {
                lock(&snap.ring).reported_failure = Some(line.clone());
                if until_exit {
                    pending_failure = Some((Instant::now(), redirected.join("\n> ")));
                }
            }
            if !until_exit && !redirected.is_empty() {
                return Ok(snap.with_launch(
                    ToolOutput::ok(format!(
                        "failure line: {name} wrote a failure and is still running\n> {}\n[hint] Diagnose now. Kill {name} if its result is already decided, or wait again to let it finish.",
                        redirected.join("\n> ")
                    ))
                    .with_observation(ObservationKind::Wait, false)
                    .with_process(process_outcome(&snap)),
                ));
            }
            if pending_failure.is_none()
                && let Some(scan) = failure_scan.as_mut()
                && !exited
                && scan.cursor < lock(&snap.ring).total
            {
                match find_match_with_store(
                    &snap.ring,
                    snap.terminal,
                    &FAILURE_LINE,
                    scan,
                    ws.artifacts(),
                ) {
                    Ok(Some(line)) if until_exit => {
                        // Kept on the ring too, in case the wait is interrupted before it returns.
                        lock(&snap.ring).reported_failure = Some(line.clone());
                        pending_failure = Some((Instant::now(), line));
                    }
                    Ok(Some(line)) => {
                        lock(&snap.ring).reported_failure = Some(line.clone());
                        let (body, lost, integrity) = take_presented(ws, &snap, None);
                        return Ok(snap.with_launch(
                            ToolOutput::ok(format!(
                                "failure line: {name} printed a failure and is still running\n> {line}\n[hint] Diagnose from this output now. Kill {name} if its result is already decided, or wait again to let it finish.\n{}",
                                render_body(&snap, body, lost, None)
                            ))
                            .with_observation(ObservationKind::Wait, false)
                            .with_process(process_outcome(&snap))
                            .with_output_integrity(integrity),
                        ));
                    }
                    Ok(None) => {
                        let piped = snap
                            .shell_launch
                            .as_ref()
                            .is_some_and(|launch| launch.stdin == ShellStdin::Pipe);
                        if !until_exit && let Some(hint) = scan.wait_hint(&snap.ring, piped) {
                            return Ok(snap.with_launch(
                                ToolOutput::ok(format!("{name} is still running. {hint}"))
                                    .with_observation(ObservationKind::Wait, false)
                                    .with_process(process_outcome(&snap)),
                            ));
                        }
                    }
                    // Detection is a convenience; an overrun only loses the early return.
                    Err(_) => failure_scan = None,
                }
            }
            if !exited
                && let Some((_, line)) =
                    pending_failure.take_if(|(seen, _)| seen.elapsed() >= FAILURE_EXIT_GRACE)
            {
                {
                    let mut ring = lock(&snap.ring);
                    ring.exit_wait_warned = true;
                    ring.reported_failure = None;
                }
                let (body, lost, integrity) = take_presented(ws, &snap, None);
                return Ok(snap.with_launch(
                    ToolOutput::ok(format!(
                        "failure line: {name} reported a failure and is still running\n> {line}\n[hint] Its result may already be decided. Diagnose now, and kill {name} if so. Repeat this wait to block until exit anyway.\n{}",
                        render_body(&snap, body, lost, None)
                    ))
                    .with_observation(ObservationKind::Wait, false)
                    .with_process(process_outcome(&snap))
                    .with_output_integrity(integrity),
                ));
            }
            let mut port_ok = false;
            if let Some(address) = port
                && !exited
                // A queued job has no process that could own a listener yet.
                && snap.pid != 0
                && Instant::now() >= next_probe
            {
                port_ok =
                    readiness::port_ready(snap.pid, address, deadline, cancel, &self.interrupt)?;
                next_probe = Instant::now() + Duration::from_millis(250);
                let current = self.table().snapshot(name)?;
                if current.pid != snap.pid || !matches!(current.state, State::Running) {
                    return Err(format!(
                        "not ready: {name} exited or was replaced during its port probe"
                    ));
                }
            }
            if conditions
                && (!service || !exited)
                && until.as_ref().is_none_or(|_| matched.is_some())
                && port.is_none_or(|_| port_ok && !exited)
            {
                let detail = match (&until, &matched, port) {
                    (Some(pattern), Some(line), None) => {
                        format!("output matched /{pattern}/\n> {line}")
                    }
                    (Some(pattern), Some(line), Some(address)) => format!(
                        "owned listener accepting at {address} and output matched /{pattern}/\n> {line}"
                    ),
                    (_, _, Some(address)) => format!("owned listener accepting at {address}"),
                    _ => unreachable!(),
                };
                return Ok(snap.with_launch(
                    ToolOutput::ok(format!("ready: {name} {detail}\n[{}]", snap.state.label()))
                        .with_observation(ObservationKind::Readiness, true)
                        .with_process(process_outcome(&snap)),
                ));
            }
            if exited {
                if tool_job {
                    return Ok(tool_snapshot_output(ws, &snap, tail));
                }
                let state = snap.state.label();
                let (output, integrity) = if plain && !snap.terminal && tail.is_none() {
                    completion_body(ws, &snap)
                } else {
                    let (body, lost, integrity) = take_presented(ws, &snap, tail);
                    (render_body(&snap, body, lost, tail), integrity)
                };
                let observation_satisfied = !conditions && lock(&snap.ring).error.is_none();
                // A plain `wait` ends when its pattern matches or the job exits, so a clean exit
                // is a normal ending that reports the unmatched pattern. Service readiness and
                // failed exits remain errors.
                let clean_exit = !service
                    && lock(&snap.ring).error.is_none()
                    && matches!(snap.state, State::Exited { status: Some(status), .. } if status.success());
                let unmet = until.as_ref().map_or_else(
                    || "port readiness".into(),
                    |pattern| {
                        format!(
                            "/{pattern}/{}",
                            if port.is_some() {
                                " and port readiness"
                            } else {
                                ""
                            }
                        )
                    },
                );
                return Ok(snap.with_launch(
                    if conditions && clean_exit {
                        ToolOutput::ok(format!(
                            "finished: {name} {state} without matching {unmet}\n{output}"
                        ))
                    } else if conditions {
                        ToolOutput::err(format!(
                            "not ready: {name} {state} before {unmet} was established\n{output}"
                        ))
                    } else {
                        let text = format!("ready: {name} {state}\n{output}");
                        if lock(&snap.ring).error.is_some() {
                            ToolOutput::err(text)
                        } else {
                            ToolOutput::ok(text)
                        }
                    }
                    .with_observation(observation, observation_satisfied)
                    .with_process(process_outcome(&snap))
                    .with_output_integrity(integrity),
                ));
            }
            if plain && let Some(reason) = super::signals::wait_yield_reason() {
                return Ok(snap.with_launch(ToolOutput::ok(format!(
                    "wait yielded: {reason}; {name} is still running. This is not an exit receipt."
                )).with_observation(ObservationKind::Wait, false).with_process(process_outcome(&snap))));
            }
            // Applies to `until_exit` and pattern waits too: neither the exit nor the pattern can
            // be expected from a job that is doing nothing.
            let stall = self.table().take_stall(name);
            if let Some(stall) = stall {
                return Ok(snap.with_launch(
                    ToolOutput::ok(format!(
                        "possible stall: {name} is still running but has had {}\n[hint] It may be deadlocked, or waiting for a lock, the network or another process. If it should be working, find what it is waiting for, or kill {name} and rerun only the stuck part with a timeout. If being idle is expected (a sleep, remote work), wait again.\n{}{}",
                        stall.describe(),
                        self.redirect_note(name),
                        unread_summary(&snap)
                    ))
                    .with_observation(observation, false)
                    .with_process(process_outcome(&snap)),
                ));
            }
            // A busy job can still be the wrong thing to wait for, and only the model can tell.
            if deadline.is_none() {
                let waited = started.elapsed();
                let next = self.table().take_check_in(name, waited);
                if let Some(next) = next {
                    let mut text = format!(
                        "check-in: {name} is still running after {}s of waiting",
                        waited.as_secs()
                    );
                    if let Some(note) = self.progress_note(name) {
                        text.push_str(&format!("\n[progress: {note}]"));
                    }
                    text.push_str(&format!(
                        "\n[hint] This is not an exit receipt. Decide from the state below: if it is progressing, do independent work or repeat this wait (next check-in after {}s); if the result is already decided or no longer needed, kill {name}.\n",
                        next.as_secs()
                    ));
                    if early_check_in {
                        text.push_str("If this is a check you wrote, prefer killing it and running a smaller one (fewer iterations or cases) over waiting.\n");
                    }
                    if !tool_job {
                        text.push_str(&self.redirect_note(name));
                        text.push_str(&unread_summary(&snap));
                    }
                    return Ok(snap.with_launch(
                        ToolOutput::ok(text)
                            .with_observation(observation, false)
                            .with_process(process_outcome(&snap)),
                    ));
                }
            }
            if deadline.is_some_and(|end| Instant::now() >= end) {
                let mut text =
                    format!("not ready: timed out after {secs}s; {name} is still running");
                if let Some(note) = self.progress_note(name) {
                    text.push_str(&format!("\n[progress: {note}]"));
                }
                if let Some(hint) = capped_wait_hint(name, secs, startup, conditions, until_exit) {
                    text.push('\n');
                    text.push_str(&hint);
                }
                if plain && !until_exit && secs < MAX_WAIT_SECS {
                    text.push_str(if snap.terminal {
                        "\n[hint] Check the screen for a prompt before waiting again. Use `input` to respond if needed."
                    } else if tool_job {
                        "\n[hint] Check `output` for available logs or use `until_exit: true` for the final result."
                    } else if snap.shell_launch.as_ref().is_some_and(|launch| launch.stdin == ShellStdin::Pipe) {
                        "\n[hint] Check for a prompt. If stdin is still open, use `input` to respond or `close_stdin` if the job needs EOF."
                    } else {
                        "\n[hint] Continue independent work while this runs. When blocked on the final result, use `until_exit: true` with a timeout instead of repeated progress checks."
                    });
                }
                if (until.is_some() || (plain && !until_exit && !tool_job))
                    && let Some(note) =
                        crate::tools::exec::shell::background_output_note(&snap.command)
                {
                    text.push('\n');
                    text.push_str(&note);
                }
                if tool_job {
                    return Ok(ToolOutput::ok(text).with_observation(ObservationKind::Wait, false));
                }
                text.push('\n');
                let integrity = if snap.terminal || tail.is_some() {
                    let (body, lost, integrity) = take_presented(ws, &snap, tail);
                    text.push_str(&render_body(&snap, body, lost, tail));
                    Some(integrity)
                } else {
                    // A plain pipe timeout previews output without advancing the read cursor.
                    text.push_str(&unread_summary(&snap));
                    None
                };
                let output = ToolOutput::ok(text)
                    .with_observation(observation, false)
                    .with_process(process_outcome(&snap));
                return Ok(snap.with_launch(match integrity {
                    Some(integrity) => output.with_output_integrity(integrity),
                    None => output,
                }));
            }
            let mut wake_at = deadline;
            if !startup && let Some(emit) = on_event {
                // Coalesce bursts. Idle cards back off; a write wakes the wait immediately
                // and restores the one-second cadence without polling the process for output.
                let bytes = lock(&snap.ring).total;
                let changed = progress_bytes != Some(bytes);
                if changed {
                    cadence = Duration::from_secs(1);
                }
                if last_progress.elapsed() >= cadence {
                    let status = self
                        .table()
                        .procs
                        .iter()
                        .find(|proc| proc.name == name)
                        .map(table::Proc::wait_status);
                    if let Some(text) = status {
                        emit(ToolEvent {
                            kind: "progress".into(),
                            name: "bg".into(),
                            text,
                            artifact: None,
                        });
                    }
                    last_progress = Instant::now();
                    progress_bytes = Some(bytes);
                    if !changed {
                        cadence = (cadence * 2).min(Duration::from_secs(5));
                    }
                }
                let next_progress = last_progress + cadence;
                wake_at = Some(wake_at.map_or(next_progress, |end| end.min(next_progress)));
            }
            if port.is_some() {
                wake_at = Some(wake_at.map_or(next_probe, |end| end.min(next_probe)));
            }
            // A stalled job sends no wake-ups, so come back to take the next idle reading.
            if !startup {
                let next_reading = Instant::now() + IDLE_CHECK;
                wake_at = Some(wake_at.map_or(next_reading, |end| end.min(next_reading)));
            }
            wake::wait_past(seen, wake_at);
        }
    }

    fn redirect_note(&self, name: &str) -> String {
        let files = self.table().redirected_to(name);
        files
            .map(|files| format!("[output goes to {files}]\n"))
            .unwrap_or_default()
    }

    fn kill(&self, args: &Value) -> Result<ToolOutput, String> {
        let all = opt_bool(args, "all")?;
        let target = opt_str(args, "name")?.or(opt_str(args, "job")?);
        match (target, all) {
            (Some(name), false) => match kill_entry(&self.table, name) {
                Ok(state) => Ok(ToolOutput::ok(self.kill_message(name, &state))),
                Err(_) => Ok(ToolOutput::ok(format!(
                    "{name}: already stopped or not present"
                ))),
            },
            (None, true) => {
                let running = kill_all_entries(&self.table);
                let cancelling = self
                    .table()
                    .procs
                    .iter()
                    .filter(|proc| proc.is_running() && lock(&proc.ring).tool_job)
                    .count();
                Ok(ToolOutput::ok(if cancelling > 0 {
                    format!(
                        "signalled {running} running job(s); cancellation requested for {cancelling} tool job(s), still managed until completion"
                    )
                } else {
                    format!(
                        "stop requested for {running} running process(es); terminal history and output retained"
                    )
                }))
            }
            _ => Err("kill needs either `name` or `all: true`".to_string()),
        }
    }

    fn kill_message(&self, name: &str, _previous: &State) -> String {
        let table = self.refreshed_table();
        let Some(proc) = table.procs.iter().find(|proc| proc.name == name) else {
            return format!("stop requested for {name}; current status unavailable");
        };
        let ring = lock(&proc.ring);
        if proc.is_running() && ring.tool_job {
            format!("cancellation requested for {name}; still managed until actual completion")
        } else if proc.is_running() {
            format!("stop requested for {name}; termination not yet observed")
        } else {
            format!(
                "{name}: {}; terminal history and output retained",
                proc.state.label()
            )
        }
    }
}

fn network_allowed(ws: &Workspace) -> bool {
    match &ws.policy {
        Some(super::sandbox::Policy::Strict { allow_network, .. })
        | Some(super::sandbox::Policy::Dev { allow_network, .. }) => *allow_network,
        None => ws.allow_network,
    }
}

/// Why a port probe of `address` is refused, given whether the job has network permission.
/// An unsandboxed job already has unrestricted network, and probing its own loopback listener
/// (ownership is still proven by lsof first) reaches nothing else, so that needs no approval. A
/// sandboxed job without network cannot open even a loopback listener (`deny network*`), so
/// there the probe could never succeed and the refusal says so.
fn port_probe_refusal(
    ws: &Workspace,
    address: std::net::SocketAddr,
    network: bool,
) -> Option<&'static str> {
    if network || (ws.unsandboxed && address.ip().is_loopback()) {
        None
    } else if ws.unsandboxed {
        Some(
            "port readiness on a non-loopback host needs network permission; probe 127.0.0.1 or ::1, or use ready.log",
        )
    } else {
        Some(
            "port readiness needs network permission here: without it the sandbox also refuses the job's own listening socket, so the port could never open; use ready.log, or start the job once network is approved",
        )
    }
}

fn tail_lines(args: &Value) -> Result<Option<usize>, String> {
    match opt_u64(args, "tail")? {
        Some(0) => Err("tail must be at least 1 line".into()),
        Some(lines) => Ok(Some(lines as usize)),
        None => Ok(None),
    }
}

fn dimension(args: &Value, field: &str, default: u16) -> Result<u16, String> {
    let value = opt_u64(args, field)?.unwrap_or(default as u64);
    u16::try_from(value)
        .ok()
        .filter(|value| *value > 0)
        .ok_or_else(|| format!("{field} must be in 1..=65535"))
}

fn compile(pattern: &str) -> Result<Regex, String> {
    if pattern.len() > MAX_PATTERN {
        return Err(format!("until pattern is longer than {MAX_PATTERN} bytes"));
    }
    RegexBuilder::new(pattern)
        .size_limit(1 << 20)
        .multi_line(true)
        .build()
        .map_err(|e| format!("until is not a valid regex: {e}"))
}

/// Plain text of a terminal byte stream: escape sequences and control characters are removed,
/// CRLF becomes LF and a bare CR (a redraw) is dropped, so patterns match what a reader sees.
pub(in crate::tools) fn plain_terminal(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\x1b' => match chars.peek().copied() {
                Some('[') => {
                    chars.next();
                    // CSI parameters end at a final byte in 0x40..=0x7e.
                    for n in chars.by_ref() {
                        if ('\x40'..='\x7e').contains(&n) {
                            break;
                        }
                    }
                }
                Some(']' | 'P' | 'X' | '^' | '_') => {
                    chars.next();
                    // OSC, DCS, SOS, PM and APC end at BEL or ST (ESC \).
                    while let Some(n) = chars.next() {
                        if n == '\x07' {
                            break;
                        }
                        if n == '\x1b' {
                            chars.next_if_eq(&'\\');
                            break;
                        }
                    }
                }
                // Charset designators (ESC ( B, ESC # 8, ...) carry one more byte.
                Some('(' | ')' | '#' | '%') => {
                    chars.next();
                    chars.next();
                }
                // Any other escape is two bytes, e.g. ESC 7 or ESC M.
                Some(_) => {
                    chars.next();
                }
                None => {}
            },
            '\r' if chars.peek() == Some(&'\n') => {}
            '\n' | '\t' => out.push(c),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// A wait owns its observation cursor independently of display and notification readers.
/// Keep a bounded contiguous raw prefix so split UTF-8/terminal escapes and arbitrary regex
/// anchors retain their semantics. Never silently turn an overrun into "not matched yet".
const MAX_SPOOL_SCAN: u64 = 16 * 1024 * 1024;
const SPOOL_OVERLAP: usize = 8 * 1024;
const SPOOL_CHUNK: usize = 64 * 1024;

#[derive(Default)]
struct ReadinessScan {
    cursor: u64,
    raw: Vec<u8>,
    observed: bool,
    spooled: bool,
}

#[derive(Clone, Copy)]
enum BlockHint {
    BuildLock,
    Input,
}

fn blocking_hint(line: &str) -> Option<BlockHint> {
    static PROMPT: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| {
        Regex::new(&format!(r"(?:{})[\t ]*$", monitor::PROMPT)).expect("prompt pattern")
    });
    if line.starts_with("Blocking waiting for file lock on ") {
        Some(BlockHint::BuildLock)
    } else if PROMPT.is_match(line) {
        Some(BlockHint::Input)
    } else {
        None
    }
}

impl ReadinessScan {
    /// Only plain pipe waits use this. Failure patterns are line-local, so retain just the
    /// unfinished line between chunks instead of rescanning the full build log on each write.
    /// Never trim the separate user-regex scan: it may need arbitrary multiline context.
    fn wait_hint(&mut self, ring: &Mutex<Ring>, piped: bool) -> Option<String> {
        let raw = self.raw.strip_suffix(b"\n").unwrap_or(&self.raw);
        let last = raw.rsplit(|&b| b == b'\n').next()?;
        let start = self
            .cursor
            .saturating_sub((self.raw.len() - raw.len() + last.len()) as u64);
        let line =
            (last.len() <= SPOOL_OVERLAP).then(|| plain_terminal(&String::from_utf8_lossy(last)));
        if let Some(end) = self.raw.iter().rposition(|&b| b == b'\n') {
            self.raw.drain(..=end);
        }
        let line = line?.trim().to_owned();
        let advice = match blocking_hint(&line)? {
            BlockHint::BuildLock => {
                "Possible build lock. Check `list` for another build; avoid launching a duplicate."
            }
            BlockHint::Input if piped => {
                "Possible input prompt. Inspect `output` and confirm the response before using `input`."
            }
            BlockHint::Input => return None,
        };
        let mut ring = lock(ring);
        if ring.total != self.cursor || start < ring.hint_cursor.max(ring.cursor) {
            return None;
        }
        ring.hint_cursor = self.cursor;
        Some(format!(
            "{advice}\n> {}",
            line.chars().take(MAX_MATCH_LINE).collect::<String>()
        ))
    }
}

fn extract_match_line(raw_bytes: &[u8], terminal: bool, pattern: &Regex) -> Option<String> {
    let raw = String::from_utf8_lossy(raw_bytes);
    let text = if terminal {
        std::borrow::Cow::Owned(plain_terminal(&raw))
    } else {
        raw
    };
    let found = pattern.find(&text)?;
    let start = text[..found.start()].rfind('\n').map_or(0, |i| i + 1);
    let end = text[found.end()..]
        .find('\n')
        .map_or(text.len(), |i| found.end() + i);
    Some(text[start..end].chars().take(MAX_MATCH_LINE).collect())
}

fn open_spool_file(
    ring: &Mutex<Ring>,
    store: Option<&crate::storage::artifact::ArtifactStore>,
) -> Option<(std::fs::File, u64)> {
    let (spool_path, artifact, elided, total) = {
        let r = lock(ring);
        (
            r.spool_path.clone(),
            r.artifact.clone(),
            r.elided_bytes,
            r.total,
        )
    };
    if elided != 0 {
        return None;
    }
    if let Some(path) = spool_path
        && let Ok(file) = std::fs::File::open(&path)
    {
        return Some((file, total));
    }
    if let (Some(uri), Some(store)) = (artifact, store)
        && let Ok(file) = store.open(&uri)
    {
        return Some((file, total));
    }
    None
}

fn find_match_in_spool(
    ring: &Mutex<Ring>,
    terminal: bool,
    pattern: &Regex,
    scanned: &mut ReadinessScan,
    store: Option<&crate::storage::artifact::ArtifactStore>,
) -> Option<Result<Option<String>, String>> {
    use std::io::{Read, Seek, SeekFrom};
    let (mut file, total) = open_spool_file(ring, store)?;
    if scanned.observed && scanned.cursor >= total {
        return Some(Ok(None));
    }
    if scanned.cursor >= MAX_SPOOL_SCAN {
        return Some(Err(format!(
            "readiness observation exceeded {MAX_SPOOL_SCAN} bytes in saved output; narrow the startup output or use a port readiness check"
        )));
    }
    if file.seek(SeekFrom::Start(scanned.cursor)).is_err() {
        return None;
    }
    // Keep only a bounded overlap tail from previously scanned bytes so memory stays bounded.
    if scanned.raw.len() > SPOOL_OVERLAP {
        let drop_len = scanned.raw.len() - SPOOL_OVERLAP;
        scanned.raw.drain(..drop_len);
    }
    scanned.spooled = true;
    scanned.observed = true;
    let mut chunk = vec![0u8; SPOOL_CHUNK];
    while scanned.cursor < total && scanned.cursor < MAX_SPOOL_SCAN {
        let remaining = (MAX_SPOOL_SCAN - scanned.cursor).min(chunk.len() as u64) as usize;
        let read = match file.read(&mut chunk[..remaining]) {
            Ok(0) => break,
            Ok(n) => n,
            Err(_) => return None,
        };
        scanned.cursor += read as u64;
        scanned.raw.extend_from_slice(&chunk[..read]);
        if let Some(found) = extract_match_line(&scanned.raw, terminal, pattern) {
            return Some(Ok(Some(found)));
        }
        if scanned.raw.len() > SPOOL_OVERLAP {
            let drop_len = scanned.raw.len() - SPOOL_OVERLAP;
            scanned.raw.drain(..drop_len);
        }
    }
    Some(Ok(None))
}

#[cfg(all(test, unix))]
fn find_match(
    ring: &Mutex<Ring>,
    terminal: bool,
    pattern: &Regex,
    scanned: &mut ReadinessScan,
) -> Result<Option<String>, String> {
    find_match_with_store(ring, terminal, pattern, scanned, None)
}

fn find_match_with_store(
    ring: &Mutex<Ring>,
    terminal: bool,
    pattern: &Regex,
    scanned: &mut ReadinessScan,
    store: Option<&crate::storage::artifact::ArtifactStore>,
) -> Result<Option<String>, String> {
    if scanned.spooled
        && let Some(res) = find_match_in_spool(ring, terminal, pattern, scanned, store)
    {
        return res;
    }
    let (bytes, lost) = {
        let ring = lock(ring);
        if scanned.observed && scanned.cursor == ring.total {
            return Ok(None);
        }
        ring.oldest_since(
            scanned.cursor,
            table::MAX_BUFFER.saturating_sub(scanned.raw.len()) + 1,
        )
    };
    if lost != 0 || scanned.raw.len() + bytes.len() > table::MAX_BUFFER {
        if let Some(res) = find_match_in_spool(ring, terminal, pattern, scanned, store) {
            return res;
        }
        if lost != 0 {
            return Err(format!(
                "readiness output overrun ({lost} bytes missed); inspect the saved output or use an earlier wait"
            ));
        }
        return Err(format!(
            "readiness observation exceeded {} bytes; narrow the startup output or use a port readiness check",
            table::MAX_BUFFER
        ));
    }
    scanned.cursor += bytes.len() as u64;
    scanned.raw.extend_from_slice(&bytes);
    scanned.observed = true;
    Ok(extract_match_line(&scanned.raw, terminal, pattern))
}

/// The last `n` lines of `text`, trailing newline included.
fn last_lines(text: &str, n: usize) -> &str {
    let trimmed = text.strip_suffix('\n').unwrap_or(text);
    let mut start = trimmed.len();
    for _ in 0..n {
        match trimmed[..start].rfind('\n') {
            Some(i) => start = i,
            None => return text,
        }
    }
    &text[start + 1..]
}

/// A timed-out pipe wait's view of new output: its size and last lines, leaving the shared read
/// cursor in place so `output` still returns all of it. Re-waited long jobs used to resend a
/// whole log tail each time just to say "still running".
fn unread_summary(snap: &Snapshot) -> String {
    let (bytes, unread) = {
        let ring = lock(&snap.ring);
        let (bytes, _) = ring.recent_since(ring.cursor, MAX_OUTPUT);
        (bytes, ring.total.saturating_sub(ring.cursor))
    };
    if unread == 0 {
        return "[no new output]".into();
    }
    let text = String::from_utf8_lossy(&bytes);
    let tail: String = last_lines(&text, TIMEOUT_TAIL_LINES)
        .chars()
        .rev()
        .take(2000)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    format!(
        "[{unread} bytes of new output unread; last lines below; `output` returns all of it]\n{}",
        tail.trim_end_matches('\n')
    )
}

/// Filter only a complete, previously unread exited pipe result, including failed commands.
/// A delta must never be interpreted by a filter as the whole build/test output. Stay within the
/// bounded ring; larger captures still use the existing capped delta plus artifact reference.
fn take_presented(
    ws: &Workspace,
    snap: &Snapshot,
    tail: Option<usize>,
) -> (String, u64, OutputIntegrity) {
    take_presented_inner(ws, snap, tail, true)
}

fn take_presented_inner(
    ws: &Workspace,
    snap: &Snapshot,
    tail: Option<usize>,
    inline_digest: bool,
) -> (String, u64, OutputIntegrity) {
    let minimized = if ws.minimizing_output()
        && !snap.terminal
        && tail.is_none()
        && matches!(
            snap.state,
            State::Exited {
                status: Some(_),
                ..
            }
        ) {
        let mut ring = lock(&snap.ring);
        let minimized = if ring.cursor == 0 {
            minimize_complete(&snap.command, &ring)
        } else {
            None
        };
        if minimized.is_some() {
            ring.cursor = ring.total;
        }
        minimized
    } else {
        None
    };
    if let Some(minimized) = minimized {
        let mut integrity = output_integrity(snap, &minimized.text, 0, None);
        integrity.presentation = Completeness::Partial;
        let mut body = minimized.text;
        if !body.ends_with('\n') {
            body.push('\n');
        }
        body.push_str(&format!(
            "[output filtered ({}): {} -> {} bytes; the complete output is at the artifact below]\n",
            minimized.filter, minimized.before, minimized.after
        ));
        return (body, 0, integrity);
    }
    let (mut body, lost) = take_unread(snap);
    let integrity = output_integrity(snap, &body, lost, tail);
    if inline_digest
        && !body.is_empty()
        && let Some(digest) = failed_job_digest(snap)
        && !digest.lines().all(|line| body.contains(line))
    {
        body.insert_str(0, &format!("[failure digest: failing tests and first errors; the newest output follows]\n{digest}[end of digest]\n"));
    }
    (body, lost, integrity)
}

/// Keep the diagnostic outside the newest-output cap. The unread cursor and integrity describe
/// the ordinary output below it; an independently recovered diagnostic is not new output.
fn completion_body(ws: &Workspace, snap: &Snapshot) -> (String, OutputIntegrity) {
    let (body, lost, integrity) = take_presented_inner(ws, snap, None, false);
    let context = if matches!(snap.state, State::Exited { status: Some(status), .. } if !status.success())
    {
        let visible = &body[body.ceil_char_boundary(body.len().saturating_sub(MAX_OUTPUT))..];
        let (bytes, evicted) = lock(&snap.ring).since(0);
        let digest = super::minimizer::failure_digest_of_unseen(
            &snap.command,
            &String::from_utf8_lossy(&bytes),
        )
        .or_else(|| {
            if evicted != 0
                && let Some(Ok(Some(line))) = find_match_in_spool(
                    &snap.ring,
                    false,
                    &FAILURE_LINE,
                    &mut ReadinessScan::default(),
                    ws.artifacts(),
                )
            {
                return Some(line);
            }
            extract_match_line(&bytes, false, &FAILURE_LINE)
        })
        // Categories and line numbers only, for a failure whose text matched nothing above.
        .or_else(|| lock(&snap.ring).diagnostics());
        digest.filter(|digest| !digest.lines().all(|line| visible.contains(line)))
    } else {
        None
    };
    let mut rendered = render_body(snap, body, lost, None);
    if let Some(digest) = context {
        rendered.insert_str(0, &failure_context(&digest));
    }
    (rendered, integrity)
}

fn failure_context(digest: &str) -> String {
    const MAX_CONTEXT_BYTES: usize = 4 * 1024;
    let cut = digest.floor_char_boundary(digest.len().min(MAX_CONTEXT_BYTES));
    let digest = &digest[..cut];
    format!(
        "[failure digest: failing tests and first errors; the newest output follows]\n{}\n[end of digest]\n",
        digest.trim_end_matches('\n'),
    )
}

/// The first error lines of a pipe job that exited unsuccessfully, from everything the ring
/// still retains; `None` while it runs, after success, or for unrecognized commands.
fn failed_job_digest(snap: &Snapshot) -> Option<String> {
    let State::Exited {
        status: Some(status),
        ..
    } = &snap.state
    else {
        return None;
    };
    if snap.terminal || status.success() {
        return None;
    }
    let (bytes, _) = lock(&snap.ring).since(0);
    super::minimizer::failure_digest_of_unseen(&snap.command, &String::from_utf8_lossy(&bytes))
}

/// Shared by explicit reads and completion notices. Never classify a delta or reread an artifact;
/// the bounded ring must still contain the complete, valid UTF-8 capture backed by an artifact.
fn minimize_complete(command: &str, ring: &Ring) -> Option<super::minimizer::Minimized> {
    if !ring.closed
        || !ring.reached_eof
        || ring.error.is_some()
        || ring.elided_bytes != 0
        || ring.artifact.is_none()
        || ring.retained_bytes() != ring.total
    {
        return None;
    }
    let (bytes, _) = ring.since(0);
    let body = String::from_utf8(bytes).ok()?;
    super::minimizer::minimize(command, &body)
}

/// Model-visible output not yet returned by `output` or `wait`, advancing their shared cursor.
/// A terminal's model-facing output is its rendered screen, a snapshot not a delta.
fn take_unread(snap: &Snapshot) -> (String, u64) {
    let mut ring = lock(&snap.ring);
    let mut cursor = ring.total;
    let fresh = match ring.screen_text() {
        Some(screen) => (screen, 0),
        None => {
            let (text, lost, end) = pipe_delta(&ring, ring.cursor, false);
            cursor = end;
            (text, lost)
        }
    };
    ring.cursor = cursor;
    fresh
}

fn pipe_delta(ring: &Ring, from: u64, flush: bool) -> (String, u64, u64) {
    // Preserve a UTF-8 lookbehind before render_body applies its character-safe cap.
    let (mut bytes, lost) = ring.recent_since(from, MAX_OUTPUT + 3);
    // A character still being written stays unread. An ended stream cannot finish that character.
    let end = if flush {
        bytes.len()
    } else {
        super::shell::complete_utf8_prefix(&bytes)
    };
    let cursor = ring.total - (bytes.len() - end) as u64;
    bytes.truncate(end);
    let text = String::from_utf8(bytes)
        .unwrap_or_else(|error| String::from_utf8_lossy(error.as_bytes()).into_owned());
    (text, lost, cursor)
}

enum OutputFrom {
    Unread,
    Offset(u64),
}

fn output_cursor_job(snap: &Snapshot) -> String {
    super::execution::execution_id(snap.instance)
}

fn parse_output_cursor(snap: &Snapshot, cursor: &str) -> Result<OutputFrom, String> {
    if snap.terminal || lock(&snap.ring).tool_job {
        return Err(
            "cursor is only supported for session jobs with pipe output; omit it for a snapshot"
                .into(),
        );
    }
    if cursor == "start" {
        return Ok(OutputFrom::Unread);
    }
    let invalid = "invalid output cursor; pass the returned next_cursor or use cursor=\"start\"";
    if cursor.len() > MAX_OUTPUT_CURSOR {
        return Err(invalid.into());
    }
    let (job, offset) = cursor.rsplit_once(':').ok_or(invalid)?;
    let offset = offset.parse::<u64>().map_err(|_| invalid)?;
    if job != output_cursor_job(snap) {
        return Err("output cursor belongs to a different or replaced job; use cursor=\"start\" for this job".into());
    }
    Ok(OutputFrom::Offset(offset))
}

/// Replay the retained delta without moving the shared output/wait cursor or notification cursors.
fn cursor_output(
    snap: &Snapshot,
    tail: Option<usize>,
    from: OutputFrom,
) -> Result<ToolOutput, String> {
    let (body, lost, end, ring_lost) = {
        let ring = lock(&snap.ring);
        let from = match from {
            OutputFrom::Unread => ring.cursor,
            OutputFrom::Offset(offset) if offset <= ring.total => offset,
            OutputFrom::Offset(_) => {
                return Err("output cursor is beyond the end of this job's stream".into());
            }
        };
        let ring_lost = (ring.total - ring.retained_bytes()).saturating_sub(from);
        let (body, lost, end) = pipe_delta(&ring, from, ring.closed);
        (body, lost, end, ring_lost)
    };
    let integrity = output_integrity(snap, &body, lost, tail);
    let next = format!("{}:{end}", output_cursor_job(snap));
    let mut output = process_snapshot_output(snap, body, lost, tail, integrity);
    output.text.push_str(&format!("[next_cursor: {next}]\n"));
    if let Some(data) = output.data.as_mut().and_then(Value::as_object_mut) {
        data.insert("next_cursor".into(), json!(next));
        data.insert("ring_lost_bytes".into(), json!(ring_lost));
    }
    Ok(output)
}

fn process_outcome(snap: &Snapshot) -> ProcessOutcome {
    snap.state.outcome(&lock(&snap.ring))
}

fn output_integrity(
    snap: &Snapshot,
    body: &str,
    lost: u64,
    tail: Option<usize>,
) -> OutputIntegrity {
    let body = tail.map_or(body, |lines| last_lines(body, lines));
    let cut = body.ceil_char_boundary(body.len().saturating_sub(MAX_OUTPUT));
    let presented = (body.len() - cut) as u64;
    let ring = lock(&snap.ring);
    let retained = if ring.artifact.is_some() {
        ring.total.saturating_sub(ring.elided_bytes)
    } else {
        ring.retained_bytes()
    };
    OutputIntegrity {
        capture: if !ring.closed {
            Completeness::Unknown
        } else if ring.reached_eof {
            Completeness::Complete
        } else {
            Completeness::Partial
        },
        retention: if retained == ring.total {
            Completeness::Complete
        } else {
            Completeness::Partial
        },
        presentation: if !snap.terminal && presented == ring.total && lost == 0 {
            Completeness::Complete
        } else {
            Completeness::Partial
        },
        original_bytes: Some(ring.total),
        retained_bytes: Some(retained),
        omitted_bytes: Some(ring.total.saturating_sub(retained)),
        presented_bytes: (!snap.terminal).then_some(presented),
        artifact: ring.artifact.clone(),
    }
}

/// Render an observed state with the same capture and process facts for reads and PTY startup.
fn snapshot_output(ws: &Workspace, snap: &Snapshot, tail: Option<usize>) -> ToolOutput {
    if lock(&snap.ring).tool_job {
        return tool_snapshot_output(ws, snap, tail);
    }
    let (body, lost, integrity) = take_presented(ws, snap, tail);
    process_snapshot_output(snap, body, lost, tail, integrity)
}

fn process_snapshot_output(
    snap: &Snapshot,
    body: String,
    lost: u64,
    tail: Option<usize>,
    integrity: OutputIntegrity,
) -> ToolOutput {
    let is_error = lock(&snap.ring).error.is_some();
    snap.with_launch(
        ToolOutput {
            execution: Default::default(),
            data: None,
            text: render_output(snap, body, lost, tail),
            is_error,
        }
        .with_observation(ObservationKind::Snapshot, !is_error)
        .with_process(process_outcome(snap))
        .with_output_integrity(integrity),
    )
}

/// Keep the typed receipt unchanged when it fits. Large payloads are explicitly redirected to a
/// complete structured artifact rather than silently clipped or reconstructed from display text.
fn tool_snapshot_output(ws: &Workspace, snap: &Snapshot, tail: Option<usize>) -> ToolOutput {
    let mut ring = lock(&snap.ring);
    let Some(mut output) = ring.tool_result.clone() else {
        let mut text = format!("[{}: running tool job]", snap.name);
        if let Some(log) = &ring.tool_log_tail {
            text.push_str("\nLatest job log tail (untrusted CI output):\n");
            text.push_str(log);
        }
        return ToolOutput::ok(text);
    };
    if ring.artifact.is_none() && ring.error.is_none() {
        let retained = (|| -> anyhow::Result<_> {
            let store = ws.artifacts().ok_or_else(|| {
                anyhow::anyhow!(
                    "artifact storage unavailable; full structured result retained only in this job"
                )
            })?;
            let mut spool = store.spool()?;
            table::write_tool_result(&mut spool, &output)?;
            spool.finish_with_integrity()
        })();
        match retained {
            Ok((uri, integrity)) => {
                ring.artifact = Some(uri);
                ring.elided_bytes = integrity.omitted_bytes.unwrap_or(0);
            }
            Err(error) => ring.error = Some(error.to_string()),
        }
    }
    if output
        .data
        .as_ref()
        .is_some_and(|data| data.to_string().len() > MAX_OUTPUT)
    {
        // Delivery is a failure when the inline result is omitted without a complete artifact.
        output.is_error |= ring.artifact.is_none() || ring.error.is_some() || ring.elided_bytes > 0;
        output.data = Some(json!({"background_result": {
            "omitted": true, "artifact": ring.artifact,
            "artifact_complete": ring.artifact.is_some() && ring.elided_bytes == 0,
            "reason": "structured data exceeds inline display limit"
        }}));
    }
    let text = output.text.clone();
    let omitted_text = ring.total.saturating_sub(text.len() as u64);
    drop(ring);
    output.text = format!(
        "[{}: {}]\n{}",
        snap.name,
        snap.state.label(),
        render_body(snap, text, omitted_text, tail)
    );
    output
}

/// Maximum serialized structured result retained in a tool entry, including execution metadata.
const MAX_TOOL_RESULT_BYTES: usize = 8 * 1024 * 1024;

/// A queued job has no process yet. Never show its placeholder: `kill 0` signals the caller's group.
fn pid_label(pid: u32) -> String {
    if pid == 0 {
        "no pid".into()
    } else {
        format!("pid {pid}")
    }
}

fn render_output(snap: &Snapshot, body: String, lost: u64, tail: Option<usize>) -> String {
    format!(
        "[{}: {}, {}]\n{}",
        snap.name,
        snap.state.label(),
        pid_label(snap.pid),
        render_body(snap, body, lost, tail)
    )
}

fn render_body(snap: &Snapshot, mut body: String, lost: u64, tail: Option<usize>) -> String {
    if let Some(lines) = tail {
        let skip = body.len() - last_lines(&body, lines).len();
        body.drain(..skip);
    }
    let mut omitted = lost;
    if body.len() > MAX_OUTPUT {
        let cut = body.ceil_char_boundary(body.len() - MAX_OUTPUT);
        omitted += cut as u64;
        body.drain(..cut);
    }
    let mut text = String::new();
    let empty_running_poll =
        !snap.terminal && matches!(snap.state, State::Running) && body.is_empty();
    let repeated_empty_poll = if !snap.terminal {
        let mut ring = lock(&snap.ring);
        if empty_running_poll {
            ring.empty_output_polls = ring.empty_output_polls.saturating_add(1);
            ring.empty_output_polls >= 2
        } else {
            ring.empty_output_polls = 0;
            false
        }
    } else {
        false
    };
    if body.is_empty() {
        text.push_str(if snap.terminal {
            "(blank screen)\n"
        } else {
            "(no new output)\n"
        });
        if repeated_empty_poll {
            text.push_str(
                "[No new output since the last check. Avoid polling `jobs` action=output; continue other work or use `jobs` action=wait when blocked.]\n",
            );
        }
    } else {
        text.push_str(&body);
        if !body.ends_with('\n') {
            text.push('\n');
        }
    }
    if omitted > 0 {
        text.push_str(&format!(
            "[{omitted} bytes of earlier output were discarded]\n"
        ));
    }
    let ring = lock(&snap.ring);
    if let Some(uri) = &ring.artifact {
        let completeness = if ring.error.is_some() || ring.elided_bytes > 0 || !ring.reached_eof {
            "partial"
        } else {
            "complete"
        };
        text.push_str(&format!("[{completeness} output: {uri}]\n"));
    }
    if let Some(error) = &ring.error {
        text.push_str(&format!("[output capture error: {error}]\n"));
    }
    if let Some(note) = snap.state.masked_exit_note(&snap.command) {
        text.push_str(&format!("[{note}]\n"));
    }
    text
}

impl Tool for Background {
    fn name(&self) -> &str {
        "bg"
    }
    /// Job calls name a job by id; add the command it runs so a reader knows what `bg1` is.
    fn render_call(&self, args: &Value) -> crate::tools::surface::presentation::Presentation {
        let mut view = crate::tools::surface::presentation::render_call("bg", args);
        let about_one_job = matches!(
            args["action"].as_str(),
            Some("wait" | "output" | "kill" | "input" | "close_stdin" | "resize")
        );
        // Durable jobs live outside this table, where the same name may mean another command.
        if !about_one_job || args["all"] == true || args["persist"] == true {
            return view;
        }
        let wanted = args["name"].as_str().or_else(|| args["job"].as_str());
        let table = self.table();
        let proc = match wanted {
            Some(name) => table.procs.iter().find(|proc| proc.name == name),
            // As in `target_name`: the sole running job, else the sole job.
            None => {
                let mut running = table.procs.iter().filter(|proc| proc.is_running());
                match (running.next(), running.next(), table.procs.as_slice()) {
                    (Some(only), None, _) | (None, _, [only]) => Some(only),
                    _ => None,
                }
            }
        };
        if let Some(proc) = proc {
            let command = proc
                .command
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            let mut shown: String = command.chars().take(MAX_LISTED_COMMAND).collect();
            if shown.len() < command.len() {
                shown.push('…');
            }
            view.target = format!("{} · {shown}", proc.name);
        }
        view
    }
    fn attach_user_pty(&self, name: &str, bytes: &[u8]) -> Result<usize, String> {
        Background::attach_user_pty(self, name, bytes)
    }
    fn job_pty_view(&self, name: &str, instance: Option<&str>) -> Result<JobPtyView, String> {
        const SCREEN_LIMIT: usize = 16 * 1024;
        let table = self.refreshed_table();
        let proc = Self::running_pty(&table, name)?;
        let input = Self::pty_input(proc, instance)?;
        let mut text = lock(&proc.ring)
            .screen_text()
            .ok_or("PTY screen is unavailable")?;
        // The emulator interprets escapes; keep only visible text and newlines in clients.
        text.retain(|ch| ch == '\n' || !ch.is_control());
        let shortened = text.len() > SCREEN_LIMIT;
        text.drain(..text.ceil_char_boundary(text.len().saturating_sub(SCREEN_LIMIT)));
        Ok(JobPtyView {
            instance: input.instance.clone(),
            text,
            truncated: shortened,
        })
    }

    fn job_pty_input(&self, name: &str, instance: &str, bytes: &[u8]) -> Result<usize, String> {
        self.write_user_pty(
            name,
            Some(instance),
            bytes,
            Some(Instant::now() + USER_INPUT_WAIT),
        )
    }
    fn job_pipe_input(&self, name: &str, instance: u64, bytes: &[u8]) -> Result<usize, String> {
        static NO_CANCEL: AtomicBool = AtomicBool::new(false);
        if bytes.len() > MAX_INPUT {
            return Err(format!("job input exceeds {MAX_INPUT} bytes"));
        }
        // The clone belongs to the instance checked under this lock, never to a later namesake.
        let input = self
            .refreshed_table()
            .procs
            .iter()
            .find(|proc| proc.name == name && proc.instance == instance)
            .filter(|proc| !proc.terminal && proc.is_running())
            .and_then(|proc| proc.input.clone())
            .ok_or_else(|| format!("{name:?} is not that running job with a stdin pipe"))?;
        input.write(
            bytes,
            Some(Instant::now() + USER_INPUT_WAIT),
            &NO_CANCEL,
            &NO_CANCEL,
        )
    }
    fn jobs_view(&self, attached: Option<&str>) -> Option<JobsView> {
        Some(Background::jobs_view(self, attached))
    }
    fn kill_job(&self, name: &str) -> Result<String, String> {
        let state = kill_entry(&self.table, name)?;
        Ok(self.kill_message(name, &state))
    }
    fn kill_reviewed_job(&self, name: &str, instance: u64) -> Result<String, String> {
        let state = table::kill_instance(&self.table, name, Some(instance))?;
        Ok(self.kill_message(name, &state))
    }
    fn dismiss_job(&self, name: &str) -> Result<String, String> {
        self.table().dismiss(name)?;
        Ok(format!("dismissed {name} from job history"))
    }

    fn schema(&self) -> Value {
        tool_schema(
            "bg",
            DESCRIPTION,
            json!({
                "action": {"type": "string", "enum": ["start", "list", "output", "wait", "input", "close_stdin", "resize", "kill"]},
                "command": {"type": "string", "description": "start: shell command to run"},
                "call": {"type": "object", "additionalProperties": false, "required": ["name", "arguments"], "properties": {
                    "name": {"type": "string"}, "arguments": {"type": "object"}
                }, "description": "start: authorized tool call instead of command; only name may accompany it"},
                "name": {"type": "string", "description": "start: optional unique name (required for persist=true; letters, digits, - _ .); other actions: which job (omitted uses sole running job); watch: optional (1..=32 chars); unwatch/restore/forget: which watch"},
                "job": {"type": "string", "description": "kill: alias for name"},
                "cwd": {"type": "string", "description": "start: working directory (default workspace root)"},
                "persist": {"type": "boolean", "description": "Durable pipe job until `lifetime`; pass true on every call; no pty/stdin/ready. Unix and Windows; it survives Dial restarts."},
                "lifetime": {"type": "integer", "minimum": 1, "maximum": 86400, "description": "persist start: seconds until stopped (default 3600)"},
                "pty": {"type": "boolean", "description": "start: run in a terminal (default false); enables input"},
                "stdin": {"type": "boolean", "description": "start without PTY: keep a stdin pipe open (default false)"},
                "rows": {"type": "integer", "minimum": 1, "maximum": 65535, "description": "PTY rows (default 24)"},
                "cols": {"type": "integer", "minimum": 1, "maximum": 65535, "description": "PTY columns (default 80)"},
                "text": {"type": "string", "description": "input: exact UTF-8 (max 64 KiB), no newline added; may hold control characters"},
                "ready": {"type": "object", "additionalProperties": false, "description": "start/wait: log regex and/or owned port (host needs port); both must hold. Needs a named job; not with until.", "properties": {
                    "log": {"type": "string", "description": "regex in the job's output"},
                    "host": {"type": "string", "description": "numeric IP (default 127.0.0.1); needs port"},
                    "port": {"type": "integer", "minimum": 1, "maximum": 65535, "description": "TCP listener owned by the job; needs network approval (not for an unsandboxed job on loopback)"},
                    "timeout": {"type": "integer", "minimum": 0, "maximum": 300, "description": "seconds, 0 unlimited (default the outer timeout or 5)"}
                }},
                "tail": {"type": "integer", "minimum": 1, "description": "output/wait: only the last N lines"},
                "cursor": {"type": "string", "maxLength": MAX_OUTPUT_CURSOR, "description": "output only, session pipe jobs: use \"start\" to view unread output without consuming it, then pass the returned next_cursor for only newer output from the same job. Bounded newest output may omit earlier bytes. Omit cursor for the default view."},
                "timeout": {"type": "integer", "minimum": 0, "maximum": 3600, "description": "wait: seconds (max 300; 0 unlimited or 300s durable). Attended waits on a finite command Dial moved here run until it exits or needs attention. Default 60s; stdin 3s; PTY/until/ready/durable 5s; non-PTY until_exit unlimited or 60s unattended. input/close_stdin/resize: 0..3600"},
                "until": {"type": "string", "description": "wait: regex to wait for, ^/$ per line (default: exit); not with ready"},
                "until_exit": {"type": "boolean", "description": "session wait only: wait for the exit receipt; not with until or ready. A failure line ends it early once per job (still subject to timeout and interruption)."},
                "all": {"type": "boolean", "description": "kill: every job"},
            }),
            &["action"],
        )
    }

    fn needs_approval(&self, args: &Value) -> bool {
        match args.get("action").and_then(Value::as_str) {
            Some("list" | "output") => false,
            Some("wait") => args
                .get("ready")
                .is_some_and(|ready| present(ready, "port")),
            _ => true,
        }
    }
    fn concurrency(&self, args: &Value) -> crate::tools::integrations::ext::Concurrency {
        if matches!(args["action"].as_str(), Some("wait" | "list" | "output")) {
            // The job table synchronizes these reads; a wait must not lock out independent edits.
            crate::tools::integrations::ext::Concurrency::Shared
        } else {
            crate::tools::integrations::ext::Concurrency::Exclusive
        }
    }

    fn fork_session(&self) -> Option<Arc<dyn Tool>> {
        Some(Arc::new(Self {
            table: Mutex::new(Table::default()),
            interrupt: AtomicBool::new(false),
            pty_allowed: self.pty_allowed,
            unattended: AtomicBool::new(self.unattended.load(Ordering::Acquire)),
        }))
    }

    fn set_unattended(&self, unattended: bool) {
        self.unattended.store(unattended, Ordering::Release);
    }
    fn is_unattended(&self) -> bool {
        self.unattended.load(Ordering::Acquire)
    }

    /// Job observations touch only the job table, so they can run beside workspace reads and
    /// writes in one wave. A port probe needs network approval and stays a barrier.
    fn resources(
        &self,
        _workspace: &Workspace,
        args: &Value,
    ) -> Option<crate::tools::surface::resources::Access> {
        let observes = match args["action"].as_str() {
            Some("list" | "output") => true,
            Some("wait") => !args
                .get("ready")
                .is_some_and(|ready| present(ready, "port")),
            _ => false,
        };
        (observes && !opt_bool(args, "persist").unwrap_or(true))
            .then(crate::tools::surface::resources::Access::default)
    }

    fn cancel_operation(&self) {
        self.interrupt.store(true, Ordering::Release);
        wake::notify_cancel();
    }

    fn interruptible(&self, args: &Value) -> bool {
        args["action"] == "wait"
            || (args["action"] == "start"
                && (args.get("ready").is_some_and(|v| !v.is_null()) || args["pty"] == true))
    }

    fn call(&self, ctx: &ToolContext, args: &Value) -> ToolOutput {
        self.run_action(ctx, args, None, &AtomicBool::new(false))
    }
    fn accepts_adoption(&self) -> bool {
        self.refreshed_table().running() < table::MAX_PROCESSES
    }
    fn adopt_job(&self, job: AdoptedJob) -> Result<String, String> {
        match job {
            AdoptedJob::Shell(job) => self.table().adopt(*job),
            AdoptedJob::Queued(job) => self.table().adopt_queued(*job),
            AdoptedJob::Cell(job) => self.table().adopt_cell(job),
            AdoptedJob::Tool(ToolJob {
                name,
                command,
                work,
            }) => self.table().adopt_tool(StreamingToolJob {
                name,
                command,
                work: Box::new(move |cancel, _| work(cancel)),
            }),
            AdoptedJob::StreamingTool(job) => self.table().adopt_tool(job),
        }
    }

    fn call_streaming(
        &self,
        ctx: &ToolContext,
        args: &Value,
        on_event: &(dyn Fn(ToolEvent) + Sync),
        cancel: &AtomicBool,
    ) -> ToolOutput {
        self.run_action(ctx, args, Some(on_event), cancel)
    }

    fn drain_notifications(&self) -> Vec<ToolEvent> {
        self.table().drain_notifications()
    }
    fn has_job_event(&self) -> bool {
        self.table().has_job_event()
    }

    fn has_live_work(&self) -> bool {
        self.refreshed_table().running() != 0
    }

    fn take_live_job_previews(&self) -> Vec<(String, String)> {
        self.refreshed_table()
            .procs
            .iter()
            .filter_map(|p| {
                lock(&p.ring)
                    .take_preview()
                    .map(|text| (p.name.clone(), text))
            })
            .collect()
    }

    fn take_live_job_failures(&self) -> Vec<(String, String)> {
        self.refreshed_table()
            .procs
            .iter()
            .filter(|p| p.is_running())
            .flat_map(|p| {
                let lines = lock(&p.ring).take_live_failure();
                lines.into_iter().map(|line| (p.name.clone(), line))
            })
            .collect()
    }

    fn take_live_job_stalls(&self) -> Vec<(String, String)> {
        let stalls = self.table().take_announced_stalls();
        // Reading the socket tables is slow, so it happens without the table lock. A server is
        // idle until someone connects.
        stalls
            .into_iter()
            .filter(|(_, _, pids)| pids.is_empty() || !crate::tools::fs::system::listens(pids))
            .map(|(name, stall, _)| (name, stall))
            .collect()
    }

    fn awaited_work(&self) -> Vec<String> {
        // A job that exited a moment ago queues its completion only once its reader closes. Let
        // it settle first, so a caller that sees no awaited work also finds the completion queued.
        let settling = self.refreshed_table().settling();
        for name in settling {
            let snap = self.table().snapshot(&name);
            if let Ok(snap) = snap {
                snap.settle();
            }
        }
        self.refreshed_table().awaited()
    }

    fn requested_background_work(&self) -> Vec<String> {
        self.refreshed_table().requested_background()
    }

    fn session_work(&self) -> Vec<String> {
        self.refreshed_table().session_owned()
    }
}

/// Told when `bg start` begins work a running job is already doing.
fn duplicate_note(running: &[String]) -> Option<String> {
    (!running.is_empty()).then(|| {
        format!(
            "\nAlready running the same work: {}. Two copies compete for CPU and may write the same outputs; use `jobs` action=kill on one unless both are intended.",
            running.join(", ")
        )
    })
}
