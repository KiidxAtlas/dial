//! The process table behind `bg`: artifact capture, bounded display rings and delta events.
//!
//! Every process runs in its own process group and is killed with the whole group when its
//! [`Proc`] is dropped (see `ProcessGroup`), so removing an entry, dropping the table and
//! dropping the tool all reap everything they started.

mod activity;
mod idle;
mod novelty;
pub(in crate::tools::exec) use idle::Idle;
mod queued;
mod redirect;
use crate::tools::exec::schedule::{Ticket, Timing};

#[cfg(not(windows))]
use super::input;
use super::input::{Handle, Input};
use super::wake;
use crate::runtime::execution::{ProcessOutcome, ShellLaunch, ShellStdin};
use crate::storage::artifact::ArtifactSpool;
use crate::tools::Workspace;
use crate::tools::exec::execution::{next_instance, with_instance};
use crate::tools::exec::shell::session::SessionClaim;
use crate::tools::exec::shell::{ProcessGroup, shell_command_mode};
use crate::tools::integrations::ext::ToolEvent;
use std::collections::VecDeque;
use std::io::{self, Read, Write};
#[cfg(not(windows))]
use std::os::fd::AsRawFd;
#[cfg(not(windows))]
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::ExitStatus;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Running processes allowed at once.
pub(super) const MAX_PROCESSES: usize = 8;
/// Exited processes kept (for their output) before the oldest is forgotten.
const MAX_FINISHED: usize = 8;
/// Output retained per process; older bytes are discarded.
pub(super) const MAX_BUFFER: usize = 256 * 1024;
pub(super) const MAX_NAME: usize = 32;
const MISSING_JOB_HINT: &str = "Ordinary jobs do not survive a Dial restart: read the log or artifact they wrote, check `jobs` action=list persist=true for durable ones, or start the command again";
const MAX_TOOL_FAILURES: usize = 64;
const MAX_TOOL_EVENT_TEXT: usize = 4096;
const MAX_TOOL_EVENT_ARTIFACT: usize = 256;
/// How long after exit the reader may still be draining the pipe.
const SETTLE: Duration = Duration::from_millis(300);
/// How long a reader keeps draining after its owner asks it to stop. A group that has just died
/// closes its output within this; an escaped descendant holding the pipe cannot extend it.
const DRAIN_GRACE: Duration = Duration::from_millis(300);
/// How long a wait without a timeout blocks before it first returns to report on the job.
const CHECK_IN: Duration = Duration::from_secs(600);
/// The first check-in for a command that moved to the background during an unattended run.
const EARLY_CHECK_IN: Duration = Duration::from_secs(60);
const MAX_CHECK_IN: Duration = Duration::from_secs(3600);
/// How long [`finish_reader`] waits for a stopped reader to report completion before detaching it.
const JOIN_WAIT: Duration = Duration::from_millis(500);

/// Bound the dense terminal emulator, including its alternate screen, independently of u16 axes.
const MAX_TERMINAL_CELLS: u32 = 256 * 1024;

fn validate_terminal_size(rows: u16, cols: u16) -> Result<(), String> {
    if rows == 0 || cols == 0 || u32::from(rows) * u32::from(cols) > MAX_TERMINAL_CELLS {
        return Err(format!(
            "terminal size must have nonzero rows/cols and at most {MAX_TERMINAL_CELLS} cells"
        ));
    }
    Ok(())
}

/// Actual OS output handles must use the platform's bounded read, not a blocking Windows Read.
struct OutputPipe<R>(R);

impl<R: Read + crate::platform::io::Pipe> Read for OutputPipe<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        crate::platform::io::read_nonblocking(&mut self.0, buffer)
    }
}

fn spawn_pipe_reader<R: Read + crate::platform::io::Pipe + Send + 'static>(
    pipe: R,
    terminal: bool,
    ring: Arc<Mutex<Ring>>,
    spool: Option<ArtifactSpool>,
    stop: Arc<AtomicBool>,
) -> io::Result<JoinHandle<()>> {
    crate::platform::io::set_nonblocking(&pipe)?;
    spawn_reader(OutputPipe(pipe), terminal, ring, spool, stop)
}

pub(super) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The last `cap` bytes a process wrote, plus how much the caller has already been shown.
///
/// Terminal (PTY) processes also feed every byte through a terminal emulator, so the model can
/// be shown the rendered screen rather than raw escape sequences.
pub(super) struct Ring {
    index: super::super::output_index::Index,
    activity: activity::Progress,
    data: VecDeque<u8>,
    cap: usize,
    /// Bytes ever written (absolute offset one past the newest byte).
    pub(super) total: u64,
    /// Absolute offset the next `output` call starts from.
    pub(super) cursor: u64,
    /// Last request-boundary preview. Previews must not consume explicit output or UI events.
    preview_cursor: u64,
    /// End of the last lock or prompt hint. A hint never consumes explicit output.
    pub(super) hint_cursor: u64,
    /// First actionable line from a pipe shell, captured before eviction.
    live_failure: Option<LiveFailure>,
    /// Failure lines from redirect targets, not yet handed to the model.
    pub(super) file_failures: Vec<String>,
    /// An `until_exit` wait already returned early for a failure of this job; later ones block.
    pub(super) exit_wait_warned: bool,
    /// A failure line shown to the model that no `until_exit` wait has repeated back yet.
    pub(super) reported_failure: Option<String>,
    /// The output reader has finished, including artifact finalization.
    pub(super) closed: bool,
    pub(super) artifact: Option<String>,
    pub(super) spool_path: Option<std::path::PathBuf>,
    pub(super) error: Option<String>,
    pub(super) reached_eof: bool,
    pub(super) elided_bytes: u64,
    /// A pipe read failure requires stopping the process; an artifact failure does not.
    read_failed: bool,
    /// Terminal emulator for PTY output; `None` for pipes and adopted processes.
    screen: Option<vt100::Parser>,
    /// Structured tools are not processes; retain their original receipt independently of display.
    pub(super) tool_job: bool,
    pub(super) tool_result: Option<crate::tools::ToolOutput>,
    /// How a finished native cell ended; its text is in the ring.
    cell_result: Option<CellResult>,
    /// Latest neutral status only; it does not wake a controller waiting on this job.
    tool_progress: Option<ToolEvent>,
    pub(super) tool_log_tail: Option<String>,
    /// Explicit user stop request, independent of observed completion.
    pub(super) stop_requested: bool,
    last_output: Instant,
    /// When the job last printed something other than a line it keeps repeating.
    last_news: Instant,
    novelty: novelty::Novelty,
    /// Blocking time after which a wait without a timeout reports back; it doubles each time.
    pub(super) check_in: Duration,
    /// Consecutive `output` checks on a running pipe job that returned no new output.
    pub(super) empty_output_polls: u32,
    pub(super) pending: bool,
}

#[derive(Default)]
struct LiveFailure {
    partial: Vec<u8>,
    dropping_line: bool,
    /// Lines not yet handed to the model, with the output offset where each ends.
    pending: Vec<(u64, String)>,
    /// Every line queued so far: repeats are not news, and the cap bounds a flood of them.
    seen: Vec<String>,
}

impl LiveFailure {
    fn push(&mut self, mut offset: u64, bytes: &[u8]) {
        const MAX_LINE: usize = 8 * 1024;
        const MAX_REPORTS: usize = 20;
        if self.seen.len() >= MAX_REPORTS {
            return;
        }
        for chunk in bytes.split_inclusive(|&byte| byte == b'\n') {
            offset += chunk.len() as u64;
            let complete = chunk.ends_with(b"\n");
            if !self.dropping_line {
                let len = chunk.len().min(MAX_LINE - self.partial.len());
                self.partial.extend_from_slice(&chunk[..len]);
                // Pipe output can still contain ANSI color, e.g. with CLICOLOR_FORCE.
                let colored = self.partial.contains(&0x1b);
                if let Some(line) =
                    super::extract_match_line(&self.partial, colored, &super::FAILURE_LINE)
                {
                    let end = offset - (chunk.len() - len) as u64;
                    let line = super::plain_terminal(&line);
                    if !self.seen.contains(&line) {
                        self.seen.push(line.clone());
                        self.pending.push((end, line));
                        if self.seen.len() >= MAX_REPORTS {
                            return;
                        }
                    }
                    // The rest of a matched line cannot report again.
                    self.partial.clear();
                    self.dropping_line = !complete;
                    continue;
                }
                self.dropping_line = len < chunk.len();
            }
            if complete || self.dropping_line {
                self.partial.clear();
                self.dropping_line &= !complete;
            }
        }
    }
}

/// Serialize by reference for both the bounded size check and the existing artifact spool.
pub(super) fn write_tool_result(
    writer: impl Write,
    output: &crate::tools::ToolOutput,
) -> serde_json::Result<()> {
    #[derive(serde::Serialize)]
    struct Receipt<'a> {
        text: &'a str,
        is_error: bool,
        data: &'a Option<serde_json::Value>,
        execution: &'a crate::runtime::execution::Execution,
    }
    serde_json::to_writer(
        writer,
        &Receipt {
            text: &output.text,
            is_error: output.is_error,
            data: &output.data,
            execution: &output.execution,
        },
    )
}

struct ResultLimit(usize);
impl Write for ResultLimit {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.0 {
            return Err(io::Error::other(
                "structured result retention limit exceeded",
            ));
        }
        self.0 -= bytes.len();
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Ring {
    pub(super) fn new(cap: usize) -> Self {
        Ring {
            index: Default::default(),
            activity: activity::Progress::default(),
            data: VecDeque::new(),
            cap,
            total: 0,
            cursor: 0,
            preview_cursor: 0,
            hint_cursor: 0,
            live_failure: None,
            exit_wait_warned: false,
            file_failures: Vec::new(),
            reported_failure: None,
            closed: false,
            artifact: None,
            spool_path: None,
            error: None,
            reached_eof: false,
            elided_bytes: 0,
            read_failed: false,
            screen: None,
            tool_job: false,
            cell_result: None,
            tool_result: None,
            tool_progress: None,
            tool_log_tail: None,
            stop_requested: false,
            last_output: Instant::now(),
            last_news: Instant::now(),
            novelty: novelty::Novelty::default(),
            check_in: CHECK_IN,
            empty_output_polls: 0,
            pending: false,
        }
    }

    /// A ring whose bytes are also rendered by a `rows` x `cols` terminal emulator.
    pub(super) fn terminal(cap: usize, rows: u16, cols: u16) -> Self {
        Ring {
            screen: Some(vt100::Parser::new(nonzero(rows), nonzero(cols), 0)),
            ..Ring::new(cap)
        }
    }

    pub(super) fn push(&mut self, chunk: &[u8]) {
        if !chunk.is_empty() {
            self.last_output = Instant::now();
            // A redrawn screen has no lines to compare.
            if self.screen.is_some() || self.novelty.push(chunk) {
                self.last_news = self.last_output;
            }
        }
        if self.screen.is_none() && !self.tool_job {
            self.index
                .feed_with(chunk, |line| self.activity.observe(line));
        }
        if let Some(scan) = &mut self.live_failure {
            scan.push(self.total, chunk);
        }
        self.total += chunk.len() as u64;
        if let Some(screen) = self.screen.as_mut() {
            screen.process(chunk);
        }
        if chunk.len() >= self.cap {
            self.data.clear();
            self.data.extend(&chunk[chunk.len() - self.cap..]);
        } else {
            let excess = self
                .data
                .len()
                .saturating_add(chunk.len())
                .saturating_sub(self.cap);
            self.data.drain(..excess);
            self.data.extend(chunk);
        }
    }

    pub(super) fn activity(&self) -> Option<String> {
        if self.screen.is_some() || self.tool_job {
            return None;
        }
        let (tail, lost) = self.recent_since(0, super::SPOOL_OVERLAP);
        self.activity.describe(&tail, lost != 0)
    }

    /// [`activity`](Self::activity), except that a finished step followed by silence also says the
    /// job goes on, so that its last printed line does not read as the end of the whole job.
    fn current_activity(&self, programs: &[&str]) -> Option<String> {
        const QUIET: Duration = Duration::from_secs(15);
        let phase = self.activity()?;
        let quiet = self.last_output.elapsed();
        if !activity::finished(&phase) || quiet < QUIET {
            return Some(phase);
        }
        let programs = if programs.is_empty() {
            "a later step".to_owned()
        } else {
            programs.join(", ")
        };
        Some(format!(
            "{phase}; still running {programs}, no output for {}",
            idle::duration(quiet)
        ))
    }

    pub(super) fn diagnostics(&self) -> Option<String> {
        self.index.clone().finish(self.reached_eof).diagnostics()
    }

    /// Resize the emulated screen after the PTY was resized.
    pub(super) fn resize_screen(&mut self, rows: u16, cols: u16) {
        if let Some(screen) = self.screen.as_mut() {
            screen.set_size(nonzero(rows), nonzero(cols));
        }
    }

    /// The rendered current screen as plain text, trailing blank rows removed. `None` when this
    /// ring is not a terminal.
    pub(super) fn screen_text(&self) -> Option<String> {
        let screen = self.screen.as_ref()?.screen();
        let text = screen.contents();
        Some(text.trim_end_matches([' ', '\n']).to_owned())
    }

    pub(super) fn take_preview(&mut self) -> Option<String> {
        const LIMIT: usize = 1024;
        let from = self.preview_cursor.max(self.cursor);
        if self.tool_job || self.total <= from {
            return None;
        }
        let (text, clipped) = if let Some(screen) = self.screen_text() {
            let start = screen.ceil_char_boundary(screen.len().saturating_sub(LIMIT));
            self.preview_cursor = self.total;
            (screen[start..].to_owned(), start != 0)
        } else {
            let (bytes, lost) = self.recent_since(from, LIMIT);
            let end = super::super::shell::complete_utf8_prefix(&bytes);
            self.preview_cursor = self.total - (bytes.len() - end) as u64;
            (
                String::from_utf8_lossy(&bytes[..end]).into_owned(),
                lost != 0,
            )
        };
        (!text.trim().is_empty()).then(|| {
            if clipped {
                format!("[…] {text}")
            } else {
                text
            }
        })
    }

    pub(super) fn track_live_failures(&mut self, starts_on_line_boundary: bool) {
        self.live_failure = Some(LiveFailure {
            dropping_line: !starts_on_line_boundary,
            ..LiveFailure::default()
        });
    }

    /// Failure lines not yet announced that an explicit read has not already shown.
    pub(super) fn take_live_failure(&mut self) -> Vec<String> {
        let cursor = self.cursor;
        let mut unread = std::mem::take(&mut self.file_failures);
        if let Some(scan) = self.live_failure.as_mut() {
            unread.extend(
                std::mem::take(&mut scan.pending)
                    .into_iter()
                    .filter_map(|(end, line)| (end > cursor).then_some(line)),
            );
        }
        if let Some(latest) = unread.last() {
            self.reported_failure = Some(latest.clone());
        }
        unread
    }

    /// Project the existing emulator without reparsing escape sequences in the frontend.
    pub(super) fn terminal_view(&self) -> Option<crate::runtime::terminal::Screen> {
        use crate::runtime::terminal::{Cell, Color, Screen};
        let screen = self.screen.as_ref()?.screen();
        let color = |value| match value {
            vt100::Color::Default => Color::Default,
            vt100::Color::Idx(index) => Color::Indexed(index),
            vt100::Color::Rgb(r, g, b) => Color::Rgb(r, g, b),
        };
        let (rows, cols) = screen.size();
        let (rows, cols) = (rows.get(), cols.get());
        Some(Screen {
            rows: (0..rows)
                .map(|row| {
                    (0..cols)
                        .filter_map(|col| {
                            let cell = screen.cell(row, col)?;
                            Some(Cell {
                                contents: cell.contents().to_owned(),
                                width: if cell.is_wide_continuation() {
                                    0
                                } else if cell.is_wide() {
                                    2
                                } else {
                                    1
                                },
                                foreground: color(cell.fgcolor()),
                                background: color(cell.bgcolor()),
                                bold: cell.bold(),
                                italic: cell.italic(),
                                underline: cell.underline(),
                                inverse: cell.inverse(),
                            })
                        })
                        .collect()
                })
                .collect(),
            cursor: (!screen.hide_cursor()).then(|| screen.cursor_position()),
            bracketed_paste: screen.bracketed_paste(),
            application_cursor: screen.application_cursor(),
        })
    }

    /// Absolute offset of the oldest retained byte.
    fn start(&self) -> u64 {
        self.total - self.data.len() as u64
    }

    /// Retained bytes from absolute offset `from` on, and how many bytes after `from` were
    /// already discarded.
    pub(super) fn since(&self, from: u64) -> (Vec<u8>, u64) {
        self.recent_since(from, usize::MAX)
    }

    /// Return only the newest `cap` bytes without copying the rest of the display ring.
    pub(super) fn recent_since(&self, from: u64, cap: usize) -> (Vec<u8>, u64) {
        let retained = self.start();
        let start = retained.max(self.total.saturating_sub(cap as u64));
        let lost = start.saturating_sub(from);
        let skip = from.max(start) - retained;
        (self.data.range(skip as usize..).copied().collect(), lost)
    }

    /// Up to `cap` retained bytes starting at absolute offset `from`, oldest first, and how many
    /// bytes after `from` the ring already discarded. Readers that must see every byte in order
    /// advance by `lost + bytes.len()` and keep up with the ring instead of skipping to its tail.
    pub(super) fn oldest_since(&self, from: u64, cap: usize) -> (Vec<u8>, u64) {
        let retained = self.start();
        let lost = retained.saturating_sub(from);
        let skip = (from.max(retained) - retained) as usize;
        let end = self.data.len().min(skip.saturating_add(cap));
        (self.data.range(skip.min(end)..end).copied().collect(), lost)
    }

    pub(super) fn retained_bytes(&self) -> u64 {
        self.data.len() as u64
    }

    /// Everything retained, as text.
    pub(super) fn text(&self) -> String {
        let (bytes, _) = self.since(0);
        String::from_utf8(bytes)
            .unwrap_or_else(|error| String::from_utf8_lossy(error.as_bytes()).into_owned())
    }
}

/// Spool every byte before clipping. Readers poll nonblocking pipes and PTYs, so the owner's `stop`
/// is observed even while an escaped descendant keeps the pipe open. Once stopped, a reader drains
/// for at most [`DRAIN_GRACE`], closes its read side and finalizes the spool; a stream that never
/// reached EOF is published as explicitly incomplete.
const IDLE_POLL_MIN: Duration = Duration::from_millis(10);
const IDLE_POLL_MAX: Duration = Duration::from_millis(100);

fn spawn_reader<R: Read + Send + 'static>(
    mut pipe: R,
    terminal: bool,
    ring: Arc<Mutex<Ring>>,
    mut spool: Option<ArtifactSpool>,
    stop: Arc<AtomicBool>,
) -> io::Result<JoinHandle<()>> {
    if let Some(writer) = &spool {
        lock(&ring).spool_path = Some(writer.path().to_path_buf());
    }
    std::thread::Builder::new()
        .name("dial-bg-reader".into())
        .spawn(move || {
            let mut buffer = [0u8; 16 * 1024];
            let mut error = lock(&ring).error.clone();
            let mut read_failed = false;
            let mut reached_eof = false;
            let mut stopped_at: Option<Instant> = None;
            // Idle polling backs off from 10 ms to 100 ms: a quiet long-running job no longer wakes
            // its reader 100 times a second, while fresh output resets the interval.
            let mut idle = IDLE_POLL_MIN;
            loop {
                if stop.load(Ordering::Acquire)
                    && stopped_at.get_or_insert_with(Instant::now).elapsed() >= DRAIN_GRACE
                {
                    break;
                }
                match pipe.read(&mut buffer) {
                    Ok(0) => {
                        reached_eof = true;
                        break;
                    }
                    Ok(count) => {
                        if let Some(writer) = &mut spool {
                            if let Err(e) = writer.write_all(&buffer[..count]) {
                                error = Some(format!("capturing complete output: {e}"));
                                // Do not publish a partially written artifact, or lose live output.
                                spool = None;
                                let mut r = lock(&ring);
                                r.spool_path = None;
                                r.error = error.clone();
                            } else {
                                let elided = writer.elided_bytes();
                                if elided != 0 {
                                    lock(&ring).elided_bytes = elided;
                                }
                            }
                        }
                        lock(&ring).push(&buffer[..count]);
                        wake::notify();
                        idle = IDLE_POLL_MIN;
                    }
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    // Nonblocking readers report "no bytes yet" as WouldBlock. That is not a capture
                    // failure (and must not kill the process); wait briefly and re-check `stop`.
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                        std::thread::sleep(idle);
                        idle = (idle * 2).min(IDLE_POLL_MAX);
                    }
                    // Linux PTY masters report EIO when the last slave is closed.
                    #[cfg(unix)]
                    Err(e) if terminal && e.raw_os_error() == Some(libc::EIO) => {
                        reached_eof = true;
                        break;
                    }
                    #[cfg(windows)]
                    Err(e) if terminal && e.kind() == io::ErrorKind::BrokenPipe => {
                        reached_eof = true;
                        break;
                    }
                    Err(e) => {
                        error = Some(format!("reading background output: {e}"));
                        read_failed = true;
                        break;
                    }
                }
            }
            drop(pipe);
            if !reached_eof && !read_failed {
                error.get_or_insert_with(|| {
                    "output capture stopped before EOF; saved output is incomplete".to_owned()
                });
            }
            if read_failed {
                let mut ring = lock(&ring);
                ring.read_failed = true;
                ring.error = error.clone();
            }
            let elided_bytes = spool.as_ref().map_or(0, ArtifactSpool::elided_bytes);
            let artifact = spool.map(ArtifactSpool::finish).transpose();
            {
                let mut ring = lock(&ring);
                ring.reached_eof = reached_eof;
                ring.elided_bytes = elided_bytes;
                ring.spool_path = None;
                match artifact {
                    Ok(uri) => ring.artifact = uri,
                    Err(e) => error = Some(format!("saving complete output artifact: {e}")),
                }
                if error.is_some() {
                    ring.error = error;
                }
                ring.closed = true;
            }
            wake::notify();
        })
}

/// Waits for a reader to report completion (its pipe closed, or it was stopped and drained), then
/// joins it. A reader still blocked after [`JOIN_WAIT`] is detached rather than waited on.
fn finish_reader(ring: &Mutex<Ring>, reader: JoinHandle<()>) {
    let end = Instant::now() + JOIN_WAIT;
    loop {
        let seen = wake::generation();
        if lock(ring).closed || Instant::now() >= end {
            break;
        }
        wake::wait_past(seen, Some(end));
    }
    if lock(ring).closed {
        let _ = reader.join();
    }
}

#[derive(Clone)]
pub(super) enum State {
    Running,
    Exited {
        at: Instant,
        detail: String,
        status: Option<ExitStatus>,
    },
}

impl State {
    /// The same native completion receipt used by tool results and read-only job views.
    pub(super) fn outcome(&self, ring: &Ring) -> ProcessOutcome {
        let status = match self {
            Self::Exited { status, .. } => *status,
            Self::Running => None,
        };
        ProcessOutcome {
            started: true,
            exit_code: status.and_then(|status| status.code()),
            signal: status
                .as_ref()
                .and_then(crate::platform::process::exit_signal),
            timed_out: false,
            cancelled: false,
            output_complete: ring.closed
                && ring.reached_eof
                && ring.error.is_none()
                && ring.elided_bytes == 0,
        }
    }

    pub(super) fn label(&self) -> String {
        match self {
            State::Running => "running".to_string(),
            State::Exited { detail, .. } => format!("exited ({detail})"),
        }
    }

    /// Kept out of `label`, which clients parse for the exit code.
    pub(super) fn masked_exit_note(&self, command: &str) -> Option<String> {
        matches!(self, State::Exited { status: Some(status), .. } if status.success())
            .then(|| crate::tools::exec::minimizer::masked_stage_note(command))
            .flatten()
    }
}
fn describe(status: ExitStatus) -> String {
    match (
        status.code(),
        crate::platform::process::exit_signal(&status),
    ) {
        (Some(code), _) => format!("exit code {code}"),
        (None, Some(signal)) => format!("killed by signal {signal}"),
        (None, None) => "exited".to_string(),
    }
}

/// What a command runs, for duplicate detection: its first script argument (`python3 train.py
/// --x` and `nohup python3 ./train.py > log` both run `train.py`), else its whitespace-normalized
/// text. Script paths compare by file name and parent so `./a.py` and `a.py` match.
pub(super) fn work_key(command: &str) -> Option<String> {
    const SCRIPTS: &[&str] = &[
        "py", "sh", "bash", "js", "mjs", "cjs", "ts", "rb", "pl", "r", "jl", "lua", "php",
    ];
    let words: Vec<&str> = command.split_whitespace().collect();
    if words.is_empty() {
        return None;
    }
    let script = words.iter().find_map(|word| {
        let word = word.trim_matches(|c| matches!(c, '"' | '\'' | ';' | '(' | ')'));
        if word.starts_with('-') || word.contains('=') || word.contains('>') {
            return None;
        }
        let path = std::path::Path::new(word);
        let extension = path.extension()?.to_str()?.to_ascii_lowercase();
        SCRIPTS.contains(&extension.as_str()).then(|| {
            path.components()
                .filter(|c| !matches!(c, std::path::Component::CurDir))
                .collect::<std::path::PathBuf>()
                .display()
                .to_string()
        })
    });
    Some(script.map_or_else(
        || format!("cmd:{}", words.join(" ")),
        |s| format!("script:{s}"),
    ))
}

enum ManagedProcess {
    Pending(Arc<queued::Pending>),
    Group(ProcessGroup),
    #[cfg(windows)]
    Pty {
        child: crate::platform::NativePtyChild,
        terminated: bool,
    },
    /// A native cell moved to the background. Its work runs on the job's own thread; kill raises
    /// `cancel`, and `done` is set once the work has finished.
    Cell {
        cancel: Arc<AtomicBool>,
        done: Arc<AtomicBool>,
    },
}
impl ManagedProcess {
    fn id(&self) -> u32 {
        match self {
            Self::Group(group) => group.id(),
            #[cfg(windows)]
            Self::Pty { child, .. } => child.id(),
            Self::Pending(_) | Self::Cell { .. } => 0,
        }
    }
    fn terminate(&mut self) {
        match self {
            Self::Group(group) => group.terminate(),
            Self::Pending(pending) => pending.stop(),
            Self::Cell { cancel, .. } => cancel.store(true, Ordering::Release),
            #[cfg(windows)]
            Self::Pty { child, terminated } => {
                if !*terminated {
                    let _ = child.kill();
                    *terminated = true;
                }
            }
        }
    }
    fn exited(&mut self) -> io::Result<bool> {
        match self {
            Self::Group(group) => group.exited(),
            Self::Pending(_) => Ok(false),
            Self::Cell { done, .. } => Ok(done.load(Ordering::Acquire)),
            #[cfg(windows)]
            Self::Pty { child, .. } => child.try_wait().map(|status| status.is_some()),
        }
    }
    fn wait(&mut self) -> io::Result<ExitStatus> {
        match self {
            Self::Pending(_) => Err(io::Error::other("not started")),
            Self::Group(group) => group.wait(),
            Self::Cell { .. } => Err(io::Error::other("cell has no process status")),
            #[cfg(windows)]
            Self::Pty { child, .. } => child.wait(),
        }
    }
    fn close_output(&mut self) {
        #[cfg(windows)]
        if let Self::Pty { child, .. } = self {
            child.close_output();
        }
    }
}

struct CellResult {
    failed: bool,
    data: Option<serde_json::Value>,
}

/// Work moved to the background from a native cell. The worker receives the cancel flag that kill
/// raises. The job keeps the returned text as its output, and `is_error` and `data` as the cell's
/// own outcome: a cell has no exit code to report a failure through.
pub struct CellJob {
    pub command: String,
    pub network: bool,
    /// Process running the cell, read only to notice that it is stuck; 0 when unknown.
    pub kernel_pid: u32,
    pub work: Box<dyn FnOnce(Arc<AtomicBool>) -> crate::tools::ToolOutput + Send>,
}

pub(super) struct Proc {
    pub(super) instance: u64,
    pub(super) name: String,
    pub(super) command: String,
    pub(super) pid: u32,
    group: ManagedProcess,
    pub(super) ring: Arc<Mutex<Ring>>,
    started: Instant,
    ticket: Option<Arc<Ticket>>,
    timing: Option<Timing>,
    pub(super) state: State,
    stop: Arc<AtomicBool>,
    reader: Option<JoinHandle<()>>,
    pub(super) input: Option<Arc<Input>>,
    pub(super) terminal: bool,
    shell_launch: Option<ShellLaunch>,
    network: bool,
    minimize_output: bool,
    notice_cursor: u64,
    completion_notified: bool,
    /// Started by a `bash` call that moved to the background (not an explicit `bg start`).
    /// Only these are awaited at turn end and block `finish`.
    pub(super) adopted: bool,
    /// An adopted job the caller explicitly sent to the background (`bash background: true`).
    /// An unattended run does not wait on these at turn end; it reports them at once.
    pub(super) requested: bool,
    /// Named shell session this job holds busy; settled when the process exits or is removed.
    session: Option<SessionClaim>,
    pub(super) idle: idle::Idle,
    /// The kernel of a cell job, which has no process of its own (`pid` 0).
    kernel_pid: u32,
    /// The model has been told once that this job is idle.
    stall_told: bool,
    redirects: redirect::Redirects,
}

/// How a job's process is attached: a `rows` x `cols` terminal when `terminal`, and whether its
/// stdin stays open for `stdin`.
#[derive(Clone, Copy)]
pub(super) struct Attachment {
    pub(super) terminal: bool,
    pub(super) stdin: bool,
    pub(super) rows: u16,
    pub(super) cols: u16,
}

impl Proc {
    fn spawn(
        ws: &Workspace,
        name: String,
        command: &str,
        cwd: &Path,
        attachment: Attachment,
    ) -> Result<Proc, String> {
        let ticket = (!attachment.terminal && !attachment.stdin)
            .then(|| Ticket::reserve(ws, cwd, command))
            .flatten();
        let timing =
            (!attachment.terminal && !attachment.stdin).then(|| Timing::new(ws, cwd, command));
        let Attachment {
            terminal,
            stdin,
            rows,
            cols,
        } = attachment;
        if terminal {
            validate_terminal_size(rows, cols)?;
        }
        let (spool, artifact_error) = crate::tools::exec::shell::command_spool(
            ws.artifacts().map(|store| store.spool()).transpose(),
            "creating background output artifact",
        )?;
        let stop = Arc::new(AtomicBool::new(false));
        let ring = Arc::new(Mutex::new(if terminal {
            Ring::terminal(MAX_BUFFER, rows, cols)
        } else {
            let mut ring = Ring::new(MAX_BUFFER);
            ring.track_live_failures(true);
            ring
        }));
        lock(&ring).error = artifact_error;
        let (group, reader, input) = if let Some(ticket) = ticket.as_ref().filter(|t| !t.ready()) {
            queued::enqueue(ws, cwd, command, &ring, spool, &stop, ticket.clone())?
        } else {
            #[cfg(not(windows))]
            let terminal_pair = if terminal {
                Some(input::terminal(rows, cols)?)
            } else {
                None
            };
            #[cfg(not(windows))]
            let mut spawn = shell_command_mode(
                ws,
                command,
                cwd,
                terminal_pair.as_ref().map(|(_, slave)| slave.as_raw_fd()),
            )?;
            #[cfg(windows)]
            let mut spawn = shell_command_mode(ws, command, cwd, None)?;
            #[cfg(not(windows))]
            let (group, reader, input) = if let Some((master, slave)) = terminal_pair {
                let input = Input::new(
                    Handle::terminal_input(
                        master
                            .try_clone()
                            .map_err(|e| format!("cloning PTY: {e}"))?,
                    ),
                    stop.clone(),
                )?;
                spawn
                    .stdin(slave.try_clone().map_err(|e| format!("cloning PTY: {e}"))?)
                    .stdout(slave.try_clone().map_err(|e| format!("cloning PTY: {e}"))?)
                    .stderr(slave)
                    .env("TERM", "xterm-256color");
                let limits = ws.resource_limits();
                // SAFETY: after fork this closure only calls async-signal-safe getrlimit/setrlimit,
                // setsid, the TIOCSCTTY ioctl with integer arguments, and last_os_error; it neither
                // allocates nor locks Rust state. Command installs the owned PTY slave at fd 0.
                unsafe {
                    spawn.pre_exec(move || {
                        crate::platform::process::apply_resource_limits(limits)?;
                        if libc::setsid() == -1 || libc::ioctl(0, libc::TIOCSCTTY as _, 0) == -1 {
                            return Err(io::Error::last_os_error());
                        }
                        Ok(())
                    });
                }
                let child = crate::platform::process::spawn(&mut spawn).map_err(|e| {
                    crate::tools::exec::shell::discard_unspawned_script(&spawn);
                    format!("starting sandboxed PTY shell: {e}")
                })?;
                drop(spawn);
                let group = ManagedProcess::Group(ProcessGroup::new(child));
                let reader = spawn_pipe_reader(master, true, ring.clone(), spool, stop.clone())
                    .map_err(|e| format!("starting PTY output reader: {e}"))?;
                (group, reader, Some(Arc::new(input)))
            } else {
                queued::pipe(spawn, ws, stdin, &ring, spool, &stop)?
            };
            #[cfg(windows)]
            let (group, reader, input) = if terminal {
                use std::ffi::OsString;
                let args: Vec<OsString> = spawn.get_args().map(OsString::from).collect();
                let env: Vec<(OsString, OsString)> = spawn
                    .get_envs()
                    .filter_map(|(key, value)| {
                        value.map(|value| (key.to_owned(), value.to_owned()))
                    })
                    .collect();
                let mut child = crate::platform::spawn_conpty(
                    spawn.get_program(),
                    &args,
                    spawn.get_current_dir(),
                    &env,
                    cols,
                    rows,
                )
                .map_err(|e| format!("starting ConPTY shell: {e}"))?;
                let output = child
                    .output()
                    .try_clone()
                    .map_err(|e| format!("cloning ConPTY output: {e}"))?;
                let input = if stdin {
                    let input = child
                        .input()
                        .try_clone()
                        .map_err(|e| format!("cloning ConPTY input: {e}"))?;
                    Some(Arc::new(Input::new(
                        Handle::terminal_input(input),
                        stop.clone(),
                    )?))
                } else {
                    None
                };
                let group = ManagedProcess::Pty {
                    child,
                    terminated: false,
                };
                let reader = spawn_pipe_reader(output, true, ring.clone(), spool, stop.clone())
                    .map_err(|e| format!("starting ConPTY output reader: {e}"))?;
                (group, reader, input)
            } else {
                queued::pipe(spawn, ws, stdin, &ring, spool, &stop)?
            };
            (group, reader, input)
        };
        let pid = group.id();
        if pid != 0 {
            queued::watch(pid, ticket.as_ref());
        }
        Ok(Proc {
            name: name.clone(),
            command: command.to_owned(),
            pid,
            group,
            ring,
            instance: next_instance(),
            timing,
            ticket,
            started: Instant::now(),
            state: State::Running,
            stop,
            reader: Some(reader),
            input,
            terminal,
            shell_launch: Some(ShellLaunch {
                stdin: if terminal {
                    ShellStdin::Terminal
                } else if stdin {
                    ShellStdin::Pipe
                } else {
                    ShellStdin::Eof
                },
                terminal_allocated: terminal,
                job: Some(name.clone()),
            }),
            network: super::network_allowed(ws),
            minimize_output: ws.minimizing_output(),
            notice_cursor: 0,
            completion_notified: false,
            adopted: false,
            requested: false,
            session: None,
            idle: idle::Idle::for_command(command),
            kernel_pid: 0,
            stall_told: false,
            redirects: redirect::Redirects::new(command, cwd, &ws.root, Duration::ZERO),
        })
    }

    pub(super) fn typical(&self) -> Option<u64> {
        self.timing.as_ref()?.typical
    }

    pub(super) fn activity(&self) -> Option<String> {
        let ring = lock(&self.ring);
        if !self.is_running() {
            return None;
        }
        if ring.pending {
            return Some(
                self.ticket
                    .as_ref()
                    .and_then(|ticket| ticket.machine_queue())
                    .unwrap_or_else(|| "queued for shared build resource".into()),
            );
        }
        if let Some(mut stall) = self.idle.current() {
            stall.repeating = ring.last_output.elapsed() < stall.idle;
            return Some(format!("{}; possible stall", stall.describe()));
        }
        let phase = ring.current_activity(&self.idle.programs());
        if let Some(typical) = self.typical()
            && self.uptime() > typical.saturating_mul(3)
            && ring.last_output.elapsed().as_secs() >= typical.max(60)
        {
            return Some("unusually long and quiet; possible stall".into());
        }
        phase
    }

    /// What someone watching a wait wants to know: how far the job is, how long it usually takes
    /// and what it runs. The status always comes first. For display only.
    pub(super) fn wait_status(&self) -> String {
        const QUIET: Duration = Duration::from_secs(15);
        const SHORT_COMMAND: usize = 60;
        let activity = self.activity();
        let quiet = lock(&self.ring).last_output.elapsed();
        let explained = activity.as_deref().is_some_and(|text| {
            ["no output", "stall", "queued"]
                .iter()
                .any(|word| text.contains(word))
        });
        let mut parts = vec![activity.unwrap_or_else(|| "running".into())];
        if quiet >= QUIET && !explained {
            parts.push(format!("no output for {}", idle::duration(quiet)));
        }
        if let Some(secs) = self.typical() {
            let typical = idle::duration(Duration::from_secs(secs));
            parts.push(format!("usually about {typical}"));
        }
        let command = self.command.trim();
        if command.chars().count() <= SHORT_COMMAND && !command.contains(['\n', '\r']) {
            parts.push(command.to_owned());
        }
        parts.join(" · ")
    }

    pub(super) fn is_running(&self) -> bool {
        matches!(self.state, State::Running)
    }

    fn follow_redirects(&mut self) {
        if self.is_running() && self.pid != 0 {
            let mut ring = lock(&self.ring);
            let mut wrote = false;
            let found = self.redirects.poll(|line| {
                wrote = true;
                ring.activity.observe(line);
            });
            if wrote {
                ring.last_output = Instant::now();
            }
            ring.file_failures.extend(found);
        }
    }

    /// Update the idle reading. Work inside Dial itself has no process to read.
    fn observe_idle(&mut self) {
        let pid = if self.pid == 0 {
            self.kernel_pid
        } else {
            self.pid
        };
        if !self.is_running() || pid == 0 {
            return;
        }
        let quiet = lock(&self.ring).last_news.elapsed();
        self.idle.observe(Instant::now(), quiet, || {
            crate::platform::tree_usage::tree_usage(pid)
        });
    }

    /// Whether an idle report should reach the model without anyone waiting on this job. A shell
    /// command is expected to finish, so it is reported again as it stays idle. A started job may
    /// be a watcher or an interactive program, so it is mentioned once. Neither is reported before
    /// its usual duration has passed.
    fn announces_idle(&self) -> bool {
        self.is_running() && (self.adopted || !self.stall_told) && self.idle_unexpected()
    }

    fn take_stall(&mut self, slack: Duration) -> Option<idle::Stall> {
        let mut stall = self.idle.take(slack)?;
        self.stall_told = true;
        stall.accepts_input = self.input.is_some();
        stall.repeating = lock(&self.ring).last_output.elapsed() < stall.idle;
        Some(stall)
    }

    fn idle_unexpected(&self) -> bool {
        self.typical().is_none_or(|typical| self.uptime() > typical)
    }

    /// Terminate the group, close its input side and stop the reader's pipe handling.
    fn signal_stop(&mut self) {
        self.group.terminate();
        self.group.close_output();
        self.stop.store(true, Ordering::Release);
    }

    /// Notice that the leader exited. The rest of its group is killed with it (the same rule
    /// `bash` applies), so a finished entry never leaves stray members behind.
    fn refresh(&mut self) {
        if !self.is_running() {
            return;
        }
        if let ManagedProcess::Pending(pending) = &mut self.group {
            let Some(result) = pending.take() else {
                return;
            };
            let mut ring = lock(&self.ring);
            ring.pending = false;
            match result {
                Ok((group, started)) => {
                    self.pid = group.id();
                    self.group = ManagedProcess::Group(group);
                    self.started = started;
                    if let Some(timing) = &mut self.timing {
                        timing.started = started;
                    }
                }
                Err(error) => {
                    ring.error = Some(error.clone());
                    self.state = State::Exited {
                        at: Instant::now(),
                        detail: error,
                        status: None,
                    };
                    self.ticket.take();
                    return;
                }
            }
        }
        if lock(&self.ring).tool_job {
            if !self.group.exited().unwrap_or(false) {
                return;
            }
            let failed = lock(&self.ring)
                .tool_result
                .as_ref()
                .is_none_or(|out| out.is_error);
            self.state = State::Exited {
                at: Instant::now(),
                detail: if failed {
                    "tool failed"
                } else {
                    "tool completed"
                }
                .into(),
                status: None,
            };
            return;
        }
        let capture_error = {
            let ring = lock(&self.ring);
            if ring.read_failed {
                ring.error.clone()
            } else {
                None
            }
        };
        let failure = match (capture_error, self.group.exited()) {
            (Some(error), _) => Some(error),
            (None, Ok(false)) => return,
            (None, Ok(true)) => None,
            (None, Err(e)) => Some(format!("status unavailable: {e}")),
        };
        self.group.terminate();
        self.group.close_output();
        self.stop.store(true, Ordering::Release);
        self.input.take();
        let status = self.group.wait().ok();
        self.ticket.take();
        if let Some(timing) = self.timing.take()
            && failure.is_none()
            && status.is_some_and(|s| s.success())
            && !lock(&self.ring).stop_requested
        {
            timing.record();
        }
        // A normal nonzero exit still publishes session state; signals and unavailable status do not.
        let clean = failure.is_none()
            && status
                .as_ref()
                .is_some_and(|status| status.code().is_some());
        if let Some(claim) = self.session.take() {
            claim.settle(clean);
        }
        let detail = failure.unwrap_or_else(|| match status {
            Some(status) => describe(status),
            None if matches!(self.group, ManagedProcess::Cell { .. }) => {
                let ring = lock(&self.ring);
                if ring.stop_requested {
                    "stopped"
                } else if ring.cell_result.as_ref().is_none_or(|cell| cell.failed) {
                    "failed"
                } else {
                    "completed"
                }
                .into()
            }
            None => "status unavailable".into(),
        });
        self.state = State::Exited {
            at: Instant::now(),
            detail,
            status,
        };
    }

    /// Why a zero exit does not show that the command succeeded.
    fn masked_exit_note(&self) -> Option<String> {
        self.state.masked_exit_note(&self.command)
    }

    /// Seconds the process has been (or was) up.
    pub(super) fn uptime(&self) -> u64 {
        let end = match self.state {
            State::Running => Instant::now(),
            State::Exited { at, .. } => at,
        };
        end.duration_since(self.started).as_secs()
    }

    fn drain_notifications(&mut self) -> Vec<ToolEvent> {
        let proc = self;
        let mut events = Vec::new();
        let mut ring = lock(&proc.ring);
        events.extend(ring.tool_progress.take());
        if ring.total > proc.notice_cursor {
            // A terminal's rendered screen is a snapshot, so it replaces rather than appends.
            if let Some(screen) = ring.screen_text() {
                proc.notice_cursor = ring.total;
                events.push(ToolEvent {
                    kind: "background_progress".into(),
                    name: proc.name.clone(),
                    text: screen,
                    artifact: None,
                });
            } else {
                // Completion can replay a whole build through this independent UI cursor. Apply
                // the same filter as explicit reads only when the entire capture is available;
                // running output and previously delivered deltas remain untouched.
                let minimized = (proc.minimize_output
                    && proc.notice_cursor == 0
                    && matches!(
                        proc.state,
                        State::Exited {
                            status: Some(_),
                            ..
                        }
                    ))
                .then(|| super::minimize_complete(&proc.command, &ring))
                .flatten()
                .filter(|minimized| minimized.text.len() <= 16 * 1024);
                let (mut text, omitted) = if let Some(minimized) = minimized {
                    (
                        format!(
                            "{}\n[output filtered ({}): {} -> {} bytes; complete output: {}]\n",
                            minimized.text,
                            minimized.filter,
                            minimized.before,
                            minimized.after,
                            ring.artifact.as_deref().expect("filter requires artifact")
                        ),
                        0,
                    )
                } else {
                    let (bytes, omitted) = ring.recent_since(proc.notice_cursor, 16 * 1024);
                    (
                        String::from_utf8(bytes).unwrap_or_else(|error| {
                            String::from_utf8_lossy(error.as_bytes()).into_owned()
                        }),
                        omitted,
                    )
                };
                if omitted > 0 {
                    text.insert_str(
                        0,
                        &format!("[{omitted} earlier live bytes omitted; use jobs.output or the saved artifact]\n"),
                    );
                }
                proc.notice_cursor = ring.total;
                events.push(ToolEvent {
                    kind: "background_output".into(),
                    name: proc.name.clone(),
                    text,
                    artifact: ring.artifact.clone(),
                });
            }
        }
        if !proc.is_running() && ring.closed && !proc.completion_notified {
            proc.completion_notified = true;
            let mut text = proc.state.label();
            if let Some(error) = &ring.error {
                text.push_str(&format!("; {error}"));
            }
            if let Some(note) = proc.masked_exit_note() {
                text.push_str(&format!("; {note}"));
            }
            // A requested stop is still reported, but it is not news that should resume a task.
            let kind = if ring.stop_requested {
                "stopped"
            } else {
                "complete"
            };
            events.push(ToolEvent {
                kind: kind.into(),
                name: proc.name.clone(),
                text,
                artifact: ring.artifact.clone(),
            });
        }
        events
    }
    /// Native ConPTY resizes in place. A managed PTY returns its input endpoint so the caller can
    /// wait for the input slot after the table lock is released.
    fn resize(&mut self, rows: u16, cols: u16) -> Result<Option<PendingResize>, String> {
        match &mut self.group {
            #[cfg(windows)]
            ManagedProcess::Pty { child, .. } => {
                child
                    .resize(cols, rows)
                    .map_err(|e| format!("resizing ConPTY: {e}"))?;
                lock(&self.ring).resize_screen(rows, cols);
                Ok(None)
            }
            ManagedProcess::Pending(_) | ManagedProcess::Cell { .. } => {
                Err("resize requires a PTY process".into())
            }
            ManagedProcess::Group(_) => Ok(Some(PendingResize {
                input: self.input.clone().ok_or("resize requires a PTY process")?,
                ring: self.ring.clone(),
                rows,
                cols,
            })),
        }
    }
}

/// A resize waiting on a managed PTY's input slot. Finish it with the table lock released, so a
/// stalled input write cannot block every other background operation.
pub(super) struct PendingResize {
    input: Arc<Input>,
    ring: Arc<Mutex<Ring>>,
    rows: u16,
    cols: u16,
}

impl PendingResize {
    pub(super) fn finish(
        self,
        end: Option<Instant>,
        cancel: &AtomicBool,
        interrupt: &AtomicBool,
    ) -> Result<(), String> {
        self.input
            .resize(self.rows, self.cols, end, cancel, interrupt)?;
        lock(&self.ring).resize_screen(self.rows, self.cols);
        Ok(())
    }
}

impl Drop for Proc {
    fn drop(&mut self) {
        self.group.terminate();
        self.group.close_output();
        self.stop.store(true, Ordering::Release);
        if let Some(reader) = self.reader.take() {
            finish_reader(&self.ring, reader);
        }
    }
}

/// What a caller needs from an entry without holding the table lock.
pub(super) struct Snapshot {
    pub(super) instance: u64,
    pub(super) name: String,
    pub(super) command: String,
    pub(super) pid: u32,
    pub(super) ring: Arc<Mutex<Ring>>,
    pub(super) state: State,
    pub(super) network: bool,
    /// Whether `ring` is a terminal screen (PTY) rather than a byte stream.
    pub(super) terminal: bool,
    pub(super) shell_launch: Option<ShellLaunch>,
}

impl Snapshot {
    /// Retain immutable launch context even after the input handle closes or the child exits.
    /// Reading a finished cell that failed is an error result, like the same cell in the foreground.
    pub(super) fn with_launch(
        &self,
        mut output: crate::tools::ToolOutput,
    ) -> crate::tools::ToolOutput {
        if matches!(self.state, State::Exited { .. })
            && let Some(cell) = &lock(&self.ring).cell_result
        {
            output.is_error |= cell.failed;
            if let Some(data) = &cell.data {
                let receipt = output.data.get_or_insert_with(|| serde_json::json!({}));
                receipt["eval"] = data.clone();
            }
        }
        match &self.shell_launch {
            Some(launch) => {
                let mut output =
                    with_instance(output.with_shell_launch(launch.clone()), self.instance);
                if matches!(self.state, State::Exited { .. }) && !self.terminal {
                    let ring = lock(&self.ring);
                    if ring.closed {
                        let (index, eof) = (ring.index.clone(), ring.reached_eof);
                        drop(ring);
                        index.finish(eof).attach(&mut output, false);
                    }
                }
                output
            }
            None => output,
        }
    }

    /// After an exit, give the reader a moment to drain what the process wrote last.
    pub(super) fn settle(&self) {
        let State::Exited { at, .. } = self.state else {
            return;
        };
        let end = at + SETTLE;
        loop {
            let seen = wake::generation();
            if lock(&self.ring).closed || Instant::now() >= end {
                return;
            }
            wake::wait_past(seen, Some(end));
        }
    }
}

pub(super) fn validate_name(name: &str) -> Result<(), String> {
    let valid = !name.is_empty()
        && name.len() <= MAX_NAME
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    if valid {
        Ok(())
    } else {
        Err(format!(
            "name must be 1-{MAX_NAME} characters of letters, digits, '-', '_' or '.'"
        ))
    }
}

#[derive(Default)]
pub(super) struct Table {
    pub(super) procs: Vec<Proc>,
    started: u64,
    notices: VecDeque<ToolEvent>,
    // Separate from UI deltas so background tool calls cannot consume an actionable wake, and
    // pending failures outlive a replaced or pruned job entry.
    tool_failures: Arc<Mutex<VecDeque<ToolEvent>>>,
}

impl Table {
    pub(super) fn refresh(&mut self) {
        for proc in &mut self.procs {
            proc.refresh();
            proc.observe_idle();
            proc.follow_redirects();
        }
        while self.procs.iter().filter(|proc| !proc.is_running()).count() > MAX_FINISHED {
            if let Some(index) = self.procs.iter().position(|proc| !proc.is_running()) {
                self.discard(index);
            }
        }
    }

    pub(super) fn has_job_event(&mut self) -> bool {
        self.refresh();
        !lock(&self.tool_failures).is_empty()
            || self.notices.iter().any(|event| event.kind == "complete")
            || self.procs.iter().any(|proc| {
                if proc.announces_idle() && proc.idle.due(proc.idle.sample_every).is_some() {
                    return true;
                }
                let ring = lock(&proc.ring);
                if proc.is_running() {
                    !ring.file_failures.is_empty()
                        || ring
                            .live_failure
                            .as_ref()
                            .and_then(|scan| scan.pending.last())
                            .is_some_and(|(end, _)| *end > ring.cursor)
                } else {
                    ring.closed && !proc.completion_notified
                }
            })
    }

    /// An idle report due to a caller waiting on `name`.
    pub(super) fn take_stall(&mut self, name: &str) -> Option<idle::Stall> {
        let index = self.position(name)?;
        let proc = &mut self.procs[index];
        (proc.is_running() && proc.idle_unexpected())
            .then(|| proc.take_stall(Duration::ZERO))
            .flatten()
    }

    /// Bring the first check-in on `name` forward. One that has already happened keeps its backoff.
    pub(super) fn check_in_early(&mut self, name: &str) {
        if let Some(index) = self.position(name) {
            let mut ring = lock(&self.procs[index].ring);
            if ring.check_in == CHECK_IN {
                ring.check_in = EARLY_CHECK_IN;
            }
        }
    }

    /// Whether a wait on `name` that has blocked for `waited` should report back now, and if so
    /// how long the next one may block. A job known to take long is left alone for twice its
    /// typical duration.
    pub(super) fn take_check_in(&mut self, name: &str, waited: Duration) -> Option<Duration> {
        let proc = &self.procs[self.position(name)?];
        let expected = Duration::from_secs(proc.typical().unwrap_or(0).saturating_mul(2));
        let mut ring = lock(&proc.ring);
        if !proc.is_running() || waited < ring.check_in.max(expected) {
            return None;
        }
        ring.check_in = (ring.check_in * 2).min(MAX_CHECK_IN);
        Some(ring.check_in.max(expected))
    }

    /// Files the job writes its output to instead of printing it.
    pub(super) fn redirected_to(&self, name: &str) -> Option<String> {
        self.procs[self.position(name)?].redirects.describe()
    }

    /// Idle reports due for jobs nobody is waiting on explicitly, with the processes of those
    /// that may be servers.
    pub(super) fn take_announced_stalls(&mut self) -> Vec<(String, String, Vec<u32>)> {
        self.refresh();
        self.procs
            .iter_mut()
            .filter(|proc| proc.announces_idle())
            .filter_map(|proc| {
                let stall = proc.take_stall(proc.idle.sample_every)?;
                let server = if proc.adopted {
                    Vec::new()
                } else {
                    proc.idle.pids()
                };
                Some((proc.name.clone(), stall.describe(), server))
            })
            .collect()
    }

    fn notice(&mut self, event: ToolEvent) {
        // Bounded metadata queue; output is generated only when the heartbeat drains.
        if self.notices.len() >= 64 {
            self.notices.pop_front();
        }
        self.notices.push_back(event);
    }

    pub(super) fn drain_notifications(&mut self) -> Vec<ToolEvent> {
        self.drain(true)
    }

    pub(super) fn drain_call_notifications(&mut self) -> Vec<ToolEvent> {
        self.drain(false)
    }

    fn drain(&mut self, include_tool_failures: bool) -> Vec<ToolEvent> {
        self.refresh();
        let mut events: Vec<_> = self.notices.drain(..).collect();
        if include_tool_failures {
            events.extend(lock(&self.tool_failures).drain(..));
        }
        for proc in &mut self.procs {
            events.extend(proc.drain_notifications());
        }
        events
    }

    fn position(&self, name: &str) -> Option<usize> {
        self.procs.iter().position(|p| p.name == name)
    }

    pub(super) fn running(&self) -> usize {
        self.procs.iter().filter(|p| p.is_running()).count()
    }

    /// Running `bash`-adopted jobs, as `name (command)`, that a turn must wait for before it finishes.
    pub(super) fn awaited(&self) -> Vec<String> {
        self.procs
            .iter()
            .filter(|p| p.is_running() && p.adopted)
            .map(|p| format!("{} ({})", p.name, p.command))
            .collect()
    }

    /// The running [`awaited`](Self::awaited) jobs the caller explicitly backgrounded.
    pub(super) fn requested_background(&self) -> Vec<String> {
        self.procs
            .iter()
            .filter(|p| p.is_running() && p.adopted && p.requested)
            .map(|p| format!("{} ({})", p.name, p.command))
            .collect()
    }

    /// `bash`-adopted jobs that have exited but whose output capture has not closed, so their
    /// completion is not queued yet. Callers settle them (outside the table lock) before deciding
    /// that nothing is left to wait for.
    pub(super) fn settling(&self) -> Vec<String> {
        self.procs
            .iter()
            .filter(|p| {
                p.adopted && !p.is_running() && !p.completion_notified && !lock(&p.ring).closed
            })
            .map(|p| p.name.clone())
            .collect()
    }

    /// Running jobs started explicitly with `bg` (not adopted from `bash`), as `name (command)`.
    pub(super) fn session_owned(&self) -> Vec<String> {
        self.procs
            .iter()
            .filter(|p| p.is_running() && !p.adopted)
            .map(|p| format!("{} ({})", p.name, p.command))
            .collect()
    }

    /// Running jobs, as `name (command)`, doing the same work as `command`: the same script file
    /// or the same command text. A second copy competes for CPU and writes the same outputs.
    pub(super) fn running_same_work(&self, command: &str) -> Vec<String> {
        let Some(key) = work_key(command) else {
            return Vec::new();
        };
        self.procs
            .iter()
            .filter(|p| p.is_running() && work_key(&p.command).as_ref() == Some(&key))
            .map(|p| format!("{} ({})", p.name, p.command))
            .collect()
    }

    fn fresh_name(&mut self) -> String {
        loop {
            self.started += 1;
            let name = format!("bg{}", self.started);
            if self.position(&name).is_none() {
                return name;
            }
        }
    }

    /// Forget the oldest exited entries so at most `MAX_FINISHED - 1` remain.
    fn prune_finished(&mut self) {
        while self.procs.iter().filter(|p| !p.is_running()).count() >= MAX_FINISHED {
            if let Some(i) = self.procs.iter().position(|p| !p.is_running()) {
                self.discard(i);
            }
        }
    }

    /// Start `command` as `name` (or a generated name). Returns the name and pid.
    pub(super) fn start(
        &mut self,
        ws: &Workspace,
        name: Option<&str>,
        command: &str,
        cwd: &Path,
        attachment: Attachment,
    ) -> Result<(String, u32, u64, Option<String>), String> {
        self.refresh();
        let name = match name {
            Some(name) => {
                validate_name(name)?;
                name.to_owned()
            }
            None => self.fresh_name(),
        };
        if self
            .position(&name)
            .is_some_and(|i| self.procs[i].is_running())
        {
            return Err(format!(
                "a process named {name:?} is already running; kill it or pick another name"
            ));
        }
        if self.running() >= MAX_PROCESSES {
            return Err(format!(
                "{MAX_PROCESSES} background processes are already running; kill one first"
            ));
        }
        let proc = Proc::spawn(ws, name.clone(), command, cwd, attachment)?;
        // Only now that the spawn worked is a finished entry of the same name replaced.
        if let Some(i) = self.position(&name) {
            self.discard(i);
        }
        self.prune_finished();
        let pid = proc.pid;
        let instance = proc.instance;
        let capture_error = lock(&proc.ring).error.clone();
        self.procs.push(proc);
        self.notice(ToolEvent {
            kind: "start".into(),
            name: name.clone(),
            text: if pid == 0 {
                "queued for shared build resource".into()
            } else {
                format!("started (pid {pid})")
            },
            artifact: None,
        });
        Ok((name, pid, instance, capture_error))
    }

    /// Queue a foreground command whose build has no machine slot yet. It starts by itself.
    pub(super) fn adopt_queued(
        &mut self,
        job: crate::tools::exec::background::QueuedShell,
    ) -> Result<String, String> {
        let attachment = Attachment {
            terminal: false,
            stdin: false,
            rows: 24,
            cols: 80,
        };
        let (name, ..) = self.start(&job.workspace, None, &job.command, &job.cwd, attachment)?;
        if let Some(index) = self.position(&name) {
            self.procs[index].adopted = true;
            self.procs[index].requested = job.requested;
        }
        Ok(name)
    }

    /// Why the job `name` has not started, when it waits for a machine-wide build slot.
    pub(super) fn machine_queue(&self, name: &str) -> Option<String> {
        let proc = &self.procs[self.position(name)?];
        proc.ticket.as_ref()?.machine_queue()
    }

    /// Take ownership of a foreground process and its already-open output reader.
    pub(super) fn adopt(
        &mut self,
        job: crate::tools::exec::shell::ForegroundJob,
    ) -> Result<String, String> {
        let crate::tools::exec::shell::ForegroundParts {
            instance,
            schedule,
            workspace,
            command,
            cwd,
            child,
            reader,
            captured,
            captured_total,
            index,
            spool,
            artifact_error,
            mut session,
            requested,
            ..
        } = job.into_parts();
        let group = ManagedProcess::Group(ProcessGroup::new(child));
        self.refresh();
        if self.running() >= MAX_PROCESSES {
            return Err(format!(
                "{MAX_PROCESSES} background processes are already running; cannot adopt foreground process, which was stopped"
            ));
        }
        let name = self.fresh_name();
        let mut ring = Ring::new(MAX_BUFFER);
        // Output read before adoption is part of this process's output and artifact.
        ring.push(&captured);
        // Adopt the absolute stream positions, not just the retained suffix.
        ring.index = index;
        ring.total = captured_total;
        ring.error = artifact_error;
        // The foreground handoff already reported the captured prefix to the model.
        ring.preview_cursor = captured_total;
        ring.track_live_failures(captured_total == 0 || captured.ends_with(b"\n"));
        let ring = Arc::new(Mutex::new(ring));
        let stop = Arc::new(AtomicBool::new(false));
        let reader = spawn_pipe_reader(reader, false, ring.clone(), spool, stop.clone())
            .map_err(|error| format!("starting adopted output reader: {error}"))?;
        let pid = group.id();
        let (ticket, timing) = schedule.unzip();
        let ticket = ticket.flatten();
        let redirects = redirect::Redirects::new(
            &command,
            &cwd,
            &workspace.root,
            timing
                .as_ref()
                .map_or(Duration::ZERO, |t| t.started.elapsed()),
        );
        queued::watch(pid, ticket.as_ref());
        if let Some(claim) = session.as_mut() {
            claim.mark(&name);
        }
        let idle = idle::Idle::for_command(&command);
        let proc = Proc {
            name: name.clone(),
            command,
            pid,
            group,
            ring,
            instance,
            started: timing.as_ref().map_or_else(Instant::now, |t| t.started),
            ticket,
            timing,
            state: State::Running,
            stop,
            reader: Some(reader),
            input: None,
            terminal: false,
            shell_launch: Some(ShellLaunch {
                stdin: ShellStdin::Eof,
                terminal_allocated: false,
                job: Some(name.clone()),
            }),
            network: super::network_allowed(&workspace),
            minimize_output: workspace.minimizing_output(),
            notice_cursor: 0,
            completion_notified: false,
            adopted: true,
            requested,
            session,
            idle,
            kernel_pid: 0,
            stall_told: false,
            redirects,
        };
        self.prune_finished();
        self.procs.push(proc);
        self.notice(ToolEvent {
            kind: "start".into(),
            name: name.clone(),
            text: format!("adopted foreground process (pid {pid})"),
            artifact: None,
        });
        Ok(name)
    }

    /// Take ownership of a native cell's work; its output and completion are reported like a process's.
    pub(super) fn adopt_cell(&mut self, job: CellJob) -> Result<String, String> {
        self.refresh();
        if self.running() >= MAX_PROCESSES {
            return Err(format!(
                "{MAX_PROCESSES} background processes are already running; cannot move the cell to the background"
            ));
        }
        let name = self.fresh_name();
        let ring = Arc::new(Mutex::new(Ring::new(MAX_BUFFER)));
        let cancel = Arc::new(AtomicBool::new(false));
        let done = Arc::new(AtomicBool::new(false));
        let worker = (job.work, ring.clone(), cancel.clone(), done.clone());
        let reader = std::thread::Builder::new()
            .name("dial-bg-cell".into())
            .spawn(move || {
                let (work, ring, cancel, done) = worker;
                let result = work(cancel);
                {
                    let mut ring = lock(&ring);
                    ring.push(result.text.as_bytes());
                    ring.cell_result = Some(CellResult {
                        failed: result.is_error,
                        data: result.data,
                    });
                    ring.reached_eof = true;
                    ring.closed = true;
                }
                done.store(true, Ordering::Release);
                wake::notify();
            })
            .map_err(|error| format!("starting background cell: {error}"))?;
        let proc = Proc {
            name: name.clone(),
            command: job.command,
            pid: 0,
            group: ManagedProcess::Cell { cancel, done },
            ring,
            instance: next_instance(),
            started: Instant::now(),
            ticket: None,
            timing: None,
            state: State::Running,
            stop: Arc::new(AtomicBool::new(false)),
            reader: Some(reader),
            input: None,
            terminal: false,
            shell_launch: None,
            network: job.network,
            minimize_output: false,
            notice_cursor: 0,
            completion_notified: false,
            adopted: true,
            requested: false,
            session: None,
            idle: idle::Idle::default(),
            kernel_pid: job.kernel_pid,
            stall_told: false,
            redirects: redirect::Redirects::new("", Path::new(""), Path::new(""), Duration::ZERO),
        };
        self.prune_finished();
        self.procs.push(proc);
        self.notice(ToolEvent {
            kind: "start".into(),
            name: name.clone(),
            text: "moved eval cell to the background".into(),
            artifact: None,
        });
        Ok(name)
    }

    /// Own finite, controller-authorized tool work in the same bounded job table.
    pub(super) fn adopt_tool(&mut self, job: super::StreamingToolJob) -> Result<String, String> {
        self.refresh();
        let name = match job.name {
            Some(name) => {
                validate_name(&name)?;
                name
            }
            None => self.fresh_name(),
        };
        if self
            .position(&name)
            .is_some_and(|i| self.procs[i].is_running())
        {
            return Err(format!("a job named {name:?} is already running"));
        }
        if self.running() >= MAX_PROCESSES {
            return Err(format!(
                "{MAX_PROCESSES} background jobs are already running"
            ));
        }
        let mut display = Ring::new(MAX_BUFFER);
        display.tool_job = true;
        let ring = Arc::new(Mutex::new(display));
        let cancel = Arc::new(AtomicBool::new(false));
        let done = Arc::new(AtomicBool::new(false));
        let worker = (job.work, ring.clone(), cancel.clone(), done.clone());
        let tool_failures = self.tool_failures.clone();
        let event_name = name.clone();
        let reader = std::thread::Builder::new()
            .name("dial-bg-tool".into())
            .spawn(move || {
                let (work, ring, cancel, done) = worker;
                let on_event = |event: ToolEvent| {
                    accept_tool_event(event, &event_name, &ring, &tool_failures);
                };
                let mut result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    work(cancel, &on_event)
                }))
                .unwrap_or_else(|_| {
                    crate::tools::ToolOutput::err("background tool panicked")
                        .with_effects(crate::tools::surface::outcome::Effects::Unknown)
                });
                if let Err(error) = write_tool_result(ResultLimit(super::MAX_TOOL_RESULT_BYTES), &result) {
                    result = crate::tools::ToolOutput::err(format!(
                        "background tool result exceeds retention limit ({} bytes) or could not be serialized: {error}; full result unavailable",
                        super::MAX_TOOL_RESULT_BYTES
                    )).with_effects(crate::tools::surface::outcome::Effects::Unknown);
                }
                {
                    let mut ring = lock(&ring);
                    ring.push(result.text.as_bytes());
                    ring.tool_result = Some(result);
                    ring.reached_eof = true;
                    ring.closed = true;
                }
                done.store(true, Ordering::Release);
                wake::notify();
            })
            .map_err(|error| format!("starting background tool: {error}"))?;
        if let Some(i) = self.position(&name) {
            self.discard(i);
        }
        self.prune_finished();
        self.procs.push(Proc {
            name: name.clone(),
            command: job.command,
            pid: 0,
            group: ManagedProcess::Cell { cancel, done },
            ring,
            instance: next_instance(),
            started: Instant::now(),
            ticket: None,
            timing: None,
            state: State::Running,
            stop: Arc::new(AtomicBool::new(false)),
            reader: Some(reader),
            input: None,
            terminal: false,
            shell_launch: None,
            network: false,
            minimize_output: false,
            notice_cursor: 0,
            completion_notified: false,
            adopted: true,
            requested: false,
            session: None,
            idle: idle::Idle::default(),
            kernel_pid: 0,
            stall_told: false,
            redirects: redirect::Redirects::new("", Path::new(""), Path::new(""), Duration::ZERO),
        });
        self.notice(ToolEvent {
            kind: "start".into(),
            name: name.clone(),
            text: "started tool job".into(),
            artifact: None,
        });
        Ok(name)
    }

    /// Current state of `name` for use outside the lock.
    pub(super) fn snapshot(&mut self, name: &str) -> Result<Snapshot, String> {
        self.refresh();
        let Some(i) = self.position(name) else {
            let known: Vec<&str> = self.procs.iter().map(|p| p.name.as_str()).collect();
            let known = if known.is_empty() {
                "none exist".to_owned()
            } else {
                format!("known: {}", known.join(", "))
            };
            return Err(format!(
                "no background process named {name:?}; {known}. {MISSING_JOB_HINT}"
            ));
        };
        let proc = &self.procs[i];
        Ok(Snapshot {
            instance: proc.instance,
            name: proc.name.clone(),
            command: proc.command.clone(),
            pid: proc.pid,
            ring: proc.ring.clone(),
            state: proc.state.clone(),
            network: proc.network,
            terminal: proc.terminal,
            shell_launch: proc.shell_launch.clone(),
        })
    }

    /// Resolves `name` for a resize. A managed PTY's input slot is waited on by the caller after
    /// the table lock is released (see [`PendingResize::finish`]).
    pub(super) fn resize(
        &mut self,
        name: &str,
        rows: u16,
        cols: u16,
    ) -> Result<Option<PendingResize>, String> {
        validate_terminal_size(rows, cols)?;
        self.refresh();
        let index = self
            .position(name)
            .ok_or_else(|| format!("no background process named {name:?}. {MISSING_JOB_HINT}"))?;
        self.procs[index].resize(rows, cols)
    }
    /// Clone the input endpoint, never hold the process table across pending writes.
    pub(super) fn input(&mut self, name: &str) -> Result<Arc<Input>, String> {
        self.snapshot(name)?;
        let proc = &self.procs[self.position(name).ok_or("process no longer exists")?];
        if !proc.is_running() {
            return Err(format!("{name} {}", proc.state.label()));
        }
        proc.input
            .clone()
            .ok_or_else(|| "stdin is disabled; start with stdin=true or pty=true".into())
    }

    /// Forget only observed terminal history; never detach live cooperative work.
    pub(super) fn dismiss(&mut self, name: &str) -> Result<(), String> {
        self.snapshot(name)?;
        let index = self.position(name).ok_or("job no longer exists")?;
        if self.procs[index].is_running() {
            return Err(format!(
                "{name} is still running; stop it and await completion first"
            ));
        }
        self.discard(index);
        Ok(())
    }

    fn record(&mut self, events: Vec<ToolEvent>) {
        for event in events {
            self.notice(event);
        }
    }

    /// Forget the finished entry at `index`. Its group was already terminated when it exited, so
    /// an output reader still open (a descendant holding the pipe) is detached rather than waited
    /// on under the table lock.
    fn discard(&mut self, index: usize) {
        let mut proc = self.procs.remove(index);
        let events = proc.drain_notifications();
        self.record(events);
        drop(proc.reader.take());
    }
}

fn accept_tool_event(
    event: ToolEvent,
    name: &str,
    ring: &Mutex<Ring>,
    failures: &Mutex<VecDeque<ToolEvent>>,
) {
    let kind = match event.kind.as_str() {
        "github_job_failure" => "github_job_failure",
        "progress" => "progress",
        "github_job_log" => "progress",
        _ => return,
    };
    let log_update = event.kind == "github_job_log";
    let text = &event.text;
    let end = text.floor_char_boundary(MAX_TOOL_EVENT_TEXT.min(text.len()));
    let event = ToolEvent {
        kind: kind.into(),
        name: name.into(),
        text: text[..end].into(),
        artifact: event
            .artifact
            .filter(|uri| uri.len() <= MAX_TOOL_EVENT_ARTIFACT),
    };
    if kind == "progress" {
        let mut ring = lock(ring);
        if log_update {
            ring.tool_log_tail = Some(event.text.clone());
        }
        ring.tool_progress = Some(event);
    } else {
        {
            let mut failures = lock(failures);
            if failures.len() >= MAX_TOOL_FAILURES {
                failures.pop_front();
            }
            failures.push_back(event);
        }
        wake::notify();
    }
}

/// Request stop without forgetting the owner or inventing a termination receipt.
/// Readers drain outside the table lock; cooperative tool work remains owned until done.
pub(super) fn kill_entry(table: &Mutex<Table>, name: &str) -> Result<State, String> {
    kill_instance(table, name, None)
}

pub(super) fn kill_instance(
    table: &Mutex<Table>,
    name: &str,
    instance: Option<u64>,
) -> Result<State, String> {
    let (previous, reader, ring) = {
        let mut table = lock(table);
        table.snapshot(name)?;
        let index = table.position(name).ok_or("job no longer exists")?;
        let proc = &mut table.procs[index];
        if instance.is_some_and(|id| id != proc.instance || !proc.is_running()) {
            return Err("the reviewed job is no longer running".into());
        }
        let previous = proc.state.clone();
        if proc.is_running() {
            lock(&proc.ring).stop_requested = true;
            if lock(&proc.ring).tool_job {
                proc.group.terminate();
                return Ok(previous);
            }
            proc.signal_stop();
            proc.input.take();
        }
        (previous, proc.reader.take(), proc.ring.clone())
    };
    if let Some(reader) = reader {
        finish_reader(&ring, reader);
    }
    lock(table).refresh();
    Ok(previous)
}

/// Request stop for every live job, retaining bounded terminal history and output.
pub(super) fn kill_all_entries(table: &Mutex<Table>) -> usize {
    let names: Vec<_> = {
        let mut table = lock(table);
        table.refresh();
        table
            .procs
            .iter()
            .filter(|proc| proc.is_running())
            .map(|proc| proc.name.clone())
            .collect()
    };
    for name in &names {
        let _ = kill_entry(table, name);
    }
    names.len()
}

#[cfg(test)]
mod reader_tests;

fn nonzero(value: u16) -> std::num::NonZeroU16 {
    std::num::NonZeroU16::new(value).unwrap_or(std::num::NonZeroU16::MIN)
}
