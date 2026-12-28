//! Inline (scrollback-native) terminal driver.
//!
//! Finalized rows are written once to the *normal* screen buffer, so the terminal scrolls them into
//! its own scrollback. Only the live bottom region (the viewport: composer, menus, streaming text)
//! is repainted in place. When the width changes and settles, the blocks still on screen are
//! reprinted at the new width; scrollback is left as printed ([`InlineTerminal::reflow`]).
//! Every paint is one write wrapped in synchronized output (`?2026`):
//!
//! 1. hide the cursor, disable autowrap;
//! 2. move up to the top of the previous viewport (relative movement only: the terminal may have
//!    scrolled since, so absolute rows are never trusted);
//! 3. write pending history rows (each followed by `\r\n`, so they scroll up naturally), then the
//!    viewport rows (no newline after the last one), erasing rows left over from a taller viewport;
//! 4. restore autowrap and park the real cursor at the requested cell.
//!
//! Full-screen panels (settings, model selector) run on the alternate screen through
//! [`InlineTerminal::open_overlay`]; they stay open while the caller keeps working and the normal
//! buffer and cursor are restored by the terminal on [`InlineTerminal::close_overlay`].
use std::{
    io::{self, IsTerminal, Write},
    sync::{
        Once,
        atomic::{AtomicBool, AtomicU16, Ordering},
    },
    time::Duration,
};

use anyhow::{Context, Result, bail};
use crossterm::{
    Command,
    event::{
        DisableBracketedPaste, DisableFocusChange, EnableBracketedPaste, EnableFocusChange,
        KeyboardEnhancementFlags, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
    },
    terminal::{disable_raw_mode, enable_raw_mode, supports_keyboard_enhancement},
};
use ratatui::{
    Terminal, TerminalOptions, Viewport as RatatuiViewport,
    backend::{Backend, ClearType, CrosstermBackend, WindowSize},
    buffer::Cell,
    layout::{Position, Size},
    style::{Color, Modifier, Style},
    text::Line,
};
use unicode_segmentation::UnicodeSegmentation;

use super::input;
use super::term_links::Linker;
use super::term_state::{SignalWriter, Signals};
use super::text;
use output::Sink;

mod output;

/// Only one real terminal may own the screen at a time.
static ACTIVE: AtomicBool = AtomicBool::new(false);
/// Facts the panic hook needs (it has no access to the `InlineTerminal`).
static UP_ROWS: AtomicU16 = AtomicU16::new(0);
static KEYBOARD_FLAGS: AtomicBool = AtomicBool::new(false);
static KEY_RELEASES: AtomicBool = AtomicBool::new(false);
static IN_ALT_SCREEN: AtomicBool = AtomicBool::new(false);
static HOOK: Once = Once::new();
static UI_THREAD: std::sync::Mutex<Option<std::thread::ThreadId>> = std::sync::Mutex::new(None);
/// What restores progress, attention and user variables Dial set (panic hook).
static SIGNALS_RESET: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

const SYNC_BEGIN: &str = "\x1b[?2026h";
const SYNC_END: &str = "\x1b[?2026l";
const CURSOR_HIDE: &str = "\x1b[?25l";
const CURSOR_SHOW: &str = "\x1b[?25h";
const WRAP_OFF: &str = "\x1b[?7l";

/// Longest a barrier waits for queued terminal output before reporting a stalled reader.
const FLUSH_TIMEOUT: Duration = Duration::from_secs(5);
/// Panic-time drain bound: a stalled reader must not hang the panic report.
const PANIC_FLUSH: Duration = Duration::from_millis(500);
const WRAP_ON: &str = "\x1b[?7h";
const ALT_ENTER: &str = "\x1b[?1049h";
const ALT_LEAVE: &str = "\x1b[?1049l";
/// Button presses and the wheel (1000) in SGR encoding (1006); only while a panel is open.
const MOUSE_ON: &str = "\x1b[?1000h\x1b[?1006h";
const MOUSE_OFF: &str = "\x1b[?1006l\x1b[?1000l";
const RESET: &str = "\x1b[0m";
const LINK_END: &str = "\x1b]8;;\x1b\\";
/// Erase below the cursor without scrolling or a display-wide clear. tmux's `scroll-on-clear`
/// preserves a full-screen ED erase in history, which would commit the live viewport twice.
fn erase_below(buf: &mut String, rows: u16) {
    buf.push_str("\x1b7\x1b[2K");
    for _ in 1..rows {
        buf.push_str("\x1b[B\x1b[2K");
    }
    buf.push_str("\x1b8");
}

/// A row within this many cells of the width may have been hard-wrapped, so its last token is
/// never linked (it could be the first half of a longer URL or path).
const LINK_EDGE: usize = 4;

/// Serialize out-of-band terminal controls (notifications and clipboard) with complete frames.
/// Without an active terminal owner, this writes directly for standalone user commands.
pub fn write_control(bytes: Vec<u8>) -> io::Result<()> {
    output::write_control(bytes)
}

/// Termination is handled at safe UI/agent boundaries, never inside a signal handler.
pub fn termination_requested() -> bool {
    #[cfg(unix)]
    {
        crate::platform::terminal::Signals::pending() != 0
    }
    #[cfg(not(unix))]
    {
        false
    }
}

/// The live region: rows to repaint, where the hardware cursor goes, and an optional window title.
/// Scrollback bytes committed per frame, well under the output queue's frame limit.
const HISTORY_FRAME_BYTES: usize = 4 * 1024 * 1024;
/// How long the width must stay unchanged before the scrollback is reprinted at it.
pub const REFLOW_SETTLE: Duration = Duration::from_millis(150);
/// History rows whose widths are kept for a reflow: more than any screen holds.
const HISTORY_LOG_ROWS: usize = 1024;

pub struct Viewport<'a> {
    pub rows: &'a [Line<'static>],
    /// `(row in rows, column in cells)`. `None` leaves the cursor hidden.
    pub cursor: Option<(u16, u16)>,
    pub title: Option<&'a str>,
    /// Terminal integration for this paint (tab state, progress, user variables, working
    /// directory and scrollback links). `None` turns it off and restores anything already set.
    pub signals: Option<&'a Signals>,
}

/// A painted frame: its rows and the cursor position, if any.
type Frame = (Vec<Line<'static>>, Option<(u16, u16)>);

pub struct InlineTerminal {
    out: Sink,
    /// Talks to the real TTY (raw mode, size query, panic hook). `false` for `with_writer`.
    real: bool,
    /// Size reported by `size()` when not `real`.
    fake_size: (u16, u16),
    keyboard_flags: bool,
    left: bool,
    /// Finalized rows waiting for the next paint.
    pending: Vec<Line<'static>>,
    pending_images: Vec<(
        usize,
        super::images::NativeImage,
        super::images::ImageProtocol,
    )>,
    history_written: usize,
    /// Rows the previous paint left on screen, their cell widths, and the row (relative to the
    /// viewport top) the hardware cursor rests on.
    painted_rows: u16,
    painted_widths: Vec<usize>,
    cursor_row: u16,
    last_size: (u16, u16),
    /// Erase from the viewport top down before painting (resize, overlay return).
    force_erase: bool,
    /// Width the scrollback rows were printed at; `None` while nothing was printed since the last
    /// display reset.
    history_width: Option<u16>,
    /// When the last width change away from `history_width` was seen (reflow wait).
    reflow_since: Option<std::time::Instant>,
    /// Cell widths of the newest written history rows, oldest first (at most `HISTORY_LOG_ROWS`).
    history_log: std::collections::VecDeque<usize>,
    /// Where transcript blocks begin among the history rows (absolute row numbers, ascending).
    block_starts: std::collections::VecDeque<super::transcript::BlockStart>,
    /// Rows the next paint climbs from the cursor before erasing: set by a reflow.
    reflow_up: Option<usize>,
    /// The next `commit` holds transcript rows (set by `mark_blocks`).
    owned_next: bool,
    /// End of the newest rows committed from outside the transcript (absolute row number).
    foreign_until: usize,
    deferred_paint: bool,
    title: Option<String>,
    /// The title the last inline paint asked for; a panel's title is built on it.
    inline_title: Option<String>,
    /// The open panel's name, shown first in the terminal title while it owns the screen.
    panel_name: Option<String>,
    last_frame: Option<Frame>,
    last_rendered: Vec<(String, usize)>,
    /// The open alternate-screen panel, drawn frame by frame (see [`InlineTerminal::open_overlay`]).
    overlay: Option<OverlaySession>,
    /// Report mouse buttons and the wheel while a panel is open (never on the inline screen,
    /// where it would take selection and scrollback away from the terminal).
    overlay_mouse: bool,
    /// Terminal state outside the cells (see [`super::term_state`]).
    signals: SignalWriter,
    /// Scrollback hyperlinks, when the terminal supports them.
    linker: Option<Linker>,
    /// The last paint asked for integration, so rows flushed on `leave` are linked too.
    linking: bool,
    #[cfg(unix)]
    termination: Option<crate::platform::terminal::Signals>,
}

/// Borrowed drawing surface for a terminal overlay session.
pub struct OverlayTerminal<'a> {
    terminal: &'a mut InlineTerminal,
}

impl OverlayTerminal<'_> {
    /// Draw a frame on the alternate screen; the closure returns the native image placements for it.
    pub fn draw(
        &mut self,
        frame: impl FnOnce(&mut ratatui::Frame) -> Vec<super::images::Placement>,
    ) -> Result<()> {
        self.terminal.draw_overlay_placed(frame)
    }

    /// Name the open panel in the terminal title (see [`InlineTerminal::set_panel_name`]).
    pub fn set_panel_name(&mut self, name: &str) {
        self.terminal.set_panel_name(name);
    }
}

impl InlineTerminal {
    pub fn enter() -> Result<Self> {
        if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
            bail!("an interactive terminal is required (stdin and stdout must be TTYs)");
        }
        if ACTIVE
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            bail!("another terminal session is already active");
        }
        match Self::enter_active() {
            Ok(term) => Ok(term),
            Err(e) => {
                ACTIVE.store(false, Ordering::SeqCst);
                let _ = disable_raw_mode();
                Err(e)
            }
        }
    }

    fn enter_active() -> Result<Self> {
        #[cfg(unix)]
        let termination = crate::platform::terminal::Signals::install_termination()
            .context("installing terminal termination handlers")?;
        // Dial writes its own escape sequences, so the console must interpret them. Windows
        // Terminal does by default; the classic console host only after this mode change.
        #[cfg(windows)]
        if !crossterm::ansi_support::supports_ansi() {
            bail!(
                "this console cannot show Dial's interface because it does not support virtual \
                 terminal sequences. Run Dial in Windows Terminal, or clear \"Use legacy console\" \
                 in the console window's Properties"
            );
        }
        enable_raw_mode().context("enabling raw mode")?;
        // Ask the terminal for its background before anything else reads input, so `theme =
        // "auto"` follows the real colours rather than only `COLORFGBG`.
        #[cfg(unix)]
        super::termcaps::set_reported_background(query_background_dark());
        // Clear only the visible screen. The user's scrollback belongs to their terminal.
        let _ = io::stdout().write_all(b"\x1b[2J\x1b[H");
        let _ = io::stdout().flush();
        // Crossterm's Windows console backend reads native records, not Kitty CSI-u sequences.
        let keyboard_flags = cfg!(unix);
        let key_releases = keyboard_flags && supports_keyboard_enhancement().unwrap_or(false);
        let mut out = Sink::queued(Box::new(io::stdout())).context("starting terminal output")?;
        let setup = terminal_input_setup(keyboard_flags);
        out.write_all(setup.as_bytes())?;
        out.flush()?;
        KEYBOARD_FLAGS.store(keyboard_flags, Ordering::SeqCst);
        KEY_RELEASES.store(key_releases, Ordering::SeqCst);
        UP_ROWS.store(0, Ordering::SeqCst);
        IN_ALT_SCREEN.store(false, Ordering::SeqCst);
        *UI_THREAD.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::thread::current().id());
        install_panic_hook();
        let size = crossterm::terminal::size().unwrap_or((80, 24));
        input::start().context("starting terminal input")?;
        // Balance the push only on backends where it was sent, even if detection failed.
        let terminal = Self::build(out, size, true, keyboard_flags);
        #[cfg(unix)]
        let terminal = {
            let mut terminal = terminal;
            terminal.termination = Some(termination);
            terminal
        };
        Ok(terminal)
    }

    fn build(out: Sink, size: (u16, u16), real: bool, keyboard_flags: bool) -> Self {
        let caps = if real {
            super::termcaps::integration()
        } else {
            super::termcaps::Integration::default()
        };
        Self {
            out,
            real,
            fake_size: size,
            keyboard_flags,
            left: false,
            pending: Vec::new(),
            pending_images: Vec::new(),
            history_written: 0,
            painted_rows: 0,
            painted_widths: Vec::new(),
            cursor_row: 0,
            last_size: (size.0.max(1), size.1.max(1)),
            force_erase: false,
            history_width: None,
            reflow_since: None,
            history_log: std::collections::VecDeque::new(),
            block_starts: std::collections::VecDeque::new(),
            reflow_up: None,
            owned_next: false,
            foreign_until: 0,
            deferred_paint: false,
            title: None,
            inline_title: None,
            panel_name: None,
            last_frame: None,
            last_rendered: Vec::new(),
            overlay: None,
            overlay_mouse: false,
            signals: SignalWriter::new(caps),
            linker: caps.hyperlinks.then(|| Linker::new(caps.line_fragments)),
            linking: false,
            #[cfg(unix)]
            termination: None,
        }
    }

    /// Whether queued output is far enough behind that intermediate frames may be skipped.
    /// Always false for a synchronous (non-TTY) sink.
    pub fn output_backlogged(&self) -> bool {
        self.out.backlogged()
    }

    /// Retry display work even when no more model or input events arrive.
    pub fn needs_repaint(&self) -> bool {
        self.deferred_paint
            || self.reflow_since.is_some()
            || self.overlay.as_ref().is_some_and(|session| session.redraw)
    }

    /// Preserve redraw intent when composition is deferred by terminal backpressure.
    pub fn defer_paint(&mut self) {
        self.deferred_paint = true;
    }

    /// Barrier: wait until every byte written so far has reached the terminal. Errors when the
    /// reader stops accepting output or a write fails.
    pub fn flush_output(&mut self) -> Result<()> {
        self.out
            .drain(FLUSH_TIMEOUT)
            .context("flushing terminal output")
    }

    /// Test seam: act as a terminal with these integrations.
    #[cfg(test)]
    pub fn set_integration_for_test(&mut self, caps: super::termcaps::Integration) {
        self.signals = SignalWriter::new(caps);
        self.linker = caps.hyperlinks.then(|| Linker::new(caps.line_fragments));
    }

    /// Bytes that bring the terminal's tab state, progress and variables to `want`.
    fn signal_update(&mut self, want: Option<&Signals>) -> String {
        let bytes = match want {
            Some(want) => self.signals.update(want),
            None if self.signals.is_clear() => String::new(),
            None => self.signals.reset(),
        };
        if self.real && !bytes.is_empty() {
            *SIGNALS_RESET.lock().unwrap_or_else(|e| e.into_inner()) =
                self.signals.reset_sequence();
        }
        bytes
    }

    /// `(columns, rows)`, re-queried from the terminal on every call.
    pub fn size(&self) -> (u16, u16) {
        let (cols, rows) = if self.real {
            crossterm::terminal::size().unwrap_or(self.last_size)
        } else {
            self.fake_size
        };
        (cols.max(1), rows.max(1))
    }

    /// Queue finalized rows; they are written to scrollback exactly once on the next paint.
    /// Rows not preceded by [`mark_blocks`](Self::mark_blocks) do not belong to the transcript;
    /// a reflow never reprints across them.
    pub fn commit(&mut self, rows: Vec<Line<'static>>) {
        if !std::mem::take(&mut self.owned_next) {
            self.foreign_until = self.history_written + self.pending.len() + rows.len();
        }
        self.pending.extend(rows);
    }

    pub fn image_protocol(&self) -> Option<super::images::ImageProtocol> {
        self.real
            .then(super::images::ImageProtocol::detect)
            .flatten()
    }

    pub fn commit_with_images(
        &mut self,
        rows: Vec<Line<'static>>,
        images: Vec<(usize, super::images::NativeImage)>,
        protocol: super::images::ImageProtocol,
    ) {
        let offset = self.pending.len();
        self.pending_images.extend(
            images
                .into_iter()
                .filter(|(row, image)| *row < rows.len() && image.rows() <= row + 1)
                .map(|(row, image)| (offset + row, image, protocol)),
        );
        self.commit(rows);
    }

    /// Call on `Event::Resize`: the next paint erases conservatively from the recorded viewport top.
    /// A width change also starts the reflow wait (see [`InlineTerminal::reflow_due`]).
    pub fn on_resize(&mut self) {
        self.force_erase = true;
        let cols = self.size().0;
        self.reflow_since = self
            .history_width
            .is_some_and(|printed| printed != cols)
            .then(std::time::Instant::now);
    }

    /// Whether the rows still on screen should be reprinted at the current width: rows were
    /// printed at another width and the size has been stable for [`REFLOW_SETTLE`]. A drag emits
    /// many resize events; this waits until it settles. True once per settled change; the caller
    /// then calls [`reflow`](Self::reflow). Never while a panel owns the alternate screen or
    /// committed rows still wait to be written; the wait resumes afterwards.
    pub fn reflow_due(&mut self) -> bool {
        let Some(since) = self.reflow_since else {
            return false;
        };
        if self
            .history_width
            .is_none_or(|printed| printed == self.size().0)
        {
            self.reflow_since = None;
            return false;
        }
        if self.overlay.is_some() || !self.pending.is_empty() || since.elapsed() < REFLOW_SETTLE {
            return false;
        }
        self.reflow_since = None;
        true
    }

    /// Record where whole transcript blocks begin in rows about to be committed (offsets into the
    /// next [`commit`](Self::commit)). A reflow reprints from one of these boundaries.
    pub fn mark_blocks(&mut self, starts: Vec<super::transcript::BlockStart>) {
        self.owned_next = true;
        let base = self.history_written + self.pending.len();
        self.block_starts.extend(
            starts
                .into_iter()
                .map(|start| super::transcript::BlockStart {
                    row: base + start.row,
                    ..start
                }),
        );
    }

    /// Reprint the blocks still wholly on screen at the current width, without touching scrollback.
    ///
    /// Rows are pre-wrapped, so the terminal cannot reflow them itself. The scrollback belongs to
    /// the terminal and stays as printed; only the screen is rewritten. Each logged row takes
    /// `ceil(width / cols)` physical rows (terminals re-wrap long rows on narrowing; the same model
    /// the viewport repaint uses), so the rows that fit above the viewport are known. The first
    /// block that begins among them is the seam: the next paint moves up to it, erases below and
    /// writes `render(seam)`'s rows (the block onward, rendered at the new width) and the
    /// viewport in one synchronized write. A block cut by the screen's top edge keeps its old
    /// wrapping, so nothing is repeated or lost. Returns whether anything was reprinted.
    pub fn reflow(
        &mut self,
        render: impl FnOnce(
            &super::transcript::BlockStart,
        ) -> (Vec<Line<'static>>, Vec<super::transcript::BlockStart>),
    ) -> bool {
        let (cols, rows) = self.size();
        self.history_width = Some(cols);
        if self.overlay.is_some() || !self.pending.is_empty() {
            return false;
        }
        let width = cols as usize;
        let physical = |w: usize| w.div_ceil(width).max(1);
        let viewport: usize = self.painted_widths.iter().map(|&w| physical(w)).sum();
        let above_cursor: usize = self
            .painted_widths
            .iter()
            .take(self.cursor_row as usize)
            .map(|&w| physical(w))
            .sum();
        // Rows above the viewport. The terminal's answer is authoritative: re-wrapping on a
        // narrowing can push rows into scrollback before the viewport shrinks again, so the
        // screen need not end at the viewport. Without an answer, assume it does.
        let cursor_row = if self.real {
            let _ = self.flush_output();
            crossterm::cursor::position()
                .ok()
                .map(|(_, row)| usize::from(row))
        } else {
            None
        };
        let room = match cursor_row {
            Some(row) => row.saturating_sub(above_cursor),
            None => (rows as usize).saturating_sub(viewport),
        };
        // Oldest history row wholly on screen, walking up from the newest.
        let mut used = 0;
        let mut first = self.history_written;
        for (i, &w) in self.history_log.iter().enumerate().rev() {
            if used + physical(w) > room {
                break;
            }
            used += physical(w);
            first = self.history_written - self.history_log.len() + i;
        }
        let Some(seam) = self
            .block_starts
            .iter()
            .find(|start| {
                start.row >= first.max(self.foreign_until) && start.row < self.history_written
            })
            .copied()
        else {
            return false;
        };
        let skip = seam.row - (self.history_written - self.history_log.len());
        let climb: usize = self
            .history_log
            .iter()
            .skip(skip)
            .map(|&w| physical(w))
            .sum();
        let up = above_cursor + climb;
        if up > (rows as usize).saturating_sub(1) || cursor_row.is_some_and(|row| up > row) {
            return false;
        }
        let (fresh, starts) = render(&seam);
        self.history_log.truncate(skip);
        self.history_written = seam.row;
        self.block_starts.retain(|start| start.row < seam.row);
        self.mark_blocks(starts);
        self.owned_next = false;
        self.pending = fresh;
        self.pending_images.clear();
        self.reflow_up = Some(up);
        self.force_erase = true;
        self.last_frame = None;
        true
    }

    /// Number of history rows flushed to the terminal so far.
    #[cfg(test)]
    pub fn history_rows_written(&self) -> usize {
        self.history_written
    }

    /// Number of committed rows still waiting for a paint.
    #[cfg(test)]
    pub fn history_rows_pending(&self) -> usize {
        self.pending.len()
    }

    /// Test seam: pretend the terminal was resized (only meaningful for `with_writer` terminals).
    #[cfg(test)]
    pub fn set_size_for_test(&mut self, size: (u16, u16)) {
        self.fake_size = size;
    }

    pub fn paint(&mut self, vp: &Viewport) -> Result<()> {
        let (cols, rows) = self.size();
        let width = cols as usize;
        // Taller than the terminal: keep the bottom rows (the composer).
        let dropped = vp.rows.len().saturating_sub(rows as usize);
        let visible = &vp.rows[dropped..];
        if !self.force_erase
            && self.pending.is_empty()
            && (cols, rows) == self.last_size
            && vp
                .title
                .is_none_or(|title| self.title.as_deref() == Some(title))
            && vp.signals.map_or(self.signals.is_clear(), |want| {
                self.signals.is_current(want)
            })
            && self
                .last_frame
                .as_ref()
                .is_some_and(|(lines, cursor)| lines == visible && *cursor == vp.cursor)
        {
            return Ok(());
        }
        let diff = !self.force_erase
            && self.pending.is_empty()
            && (cols, rows) == self.last_size
            && self
                .last_frame
                .as_ref()
                .is_some_and(|(lines, _)| lines.len() == visible.len());
        // Each changed rich row passes through the ANSI primitive once. Stable rows reuse their
        // frame cells and never allocate a new encoded buffer just because a spinner changed.
        let rendered: Vec<Option<(String, usize)>> = visible
            .iter()
            .enumerate()
            .map(|(i, line)| {
                if diff
                    && self
                        .last_frame
                        .as_ref()
                        .is_some_and(|(lines, _)| lines[i] == *line)
                {
                    None
                } else {
                    Some(render_row(line, width))
                }
            })
            .collect();
        // Scrollback rows are written once, so only they carry links; the live region does not.
        self.linking = vp.signals.is_some() && self.linker.is_some();
        let mut linker = match (vp.signals, self.linker.as_mut()) {
            (Some(signals), Some(linker)) => {
                linker.set_root(signals.cwd.as_deref());
                Some(linker)
            }
            _ => None,
        };
        // Commit at most a bounded slice of pending scrollback per frame. A Ctrl+O/Ctrl+L replay
        // holds the whole transcript; as one frame it could exceed the output queue's frame limit,
        // which refused this and every later paint and ended the session. The remaining rows
        // follow on the next paints.
        let mut history: Vec<(String, usize)> = Vec::new();
        let mut budget = HISTORY_FRAME_BYTES;
        for line in &self.pending {
            let row = render_row_linked(line, width, linker.as_deref_mut());
            let cost = row.0.len() + 8;
            if !history.is_empty() && cost > budget {
                break;
            }
            budget = budget.saturating_sub(cost);
            history.push(row);
        }

        let width_changed = cols != self.last_size.0;
        let erase_first = self.force_erase || (cols, rows) != self.last_size;
        // After a narrowing, the terminal may have re-wrapped old rows into more physical rows.
        let up = if let Some(up) = self.reflow_up.take() {
            // A reflow climbs past the viewport to the first visible block it reprints.
            up
        } else if width_changed {
            self.painted_widths
                .iter()
                .take(self.cursor_row as usize)
                .map(|&w| w.div_ceil(width).max(1))
                .sum::<usize>()
        } else {
            self.cursor_row as usize
        }
        .min((rows as usize).saturating_sub(1));

        let mut buf = String::with_capacity(
            256 + rendered
                .iter()
                .flatten()
                .map(|r| r.0.len() + 2)
                .sum::<usize>(),
        );
        buf.push_str(SYNC_BEGIN);
        buf.push_str(CURSOR_HIDE);
        buf.push_str(WRAP_OFF);
        let next_title = vp.title.map(text::one_line);
        if let Some(title) = &next_title
            && self.title.as_deref() != Some(title.as_str())
        {
            buf.push_str(&format!("\x1b]0;{title}\x07"));
        }
        let (signals, next_signals) = self.signals.prepare(vp.signals);
        buf.push_str(&signals);
        if up > 0 {
            buf.push_str(&format!("\x1b[{up}A"));
        }
        buf.push('\r');
        if erase_first {
            erase_below(&mut buf, rows);
        }
        for (index, (row, _)) in history.iter().enumerate() {
            buf.push_str("\x1b[2K");
            buf.push_str(row);
            for (_, image, protocol) in self
                .pending_images
                .iter()
                .filter(|(at, image, _)| *at == index && image.fits(cols, rows))
            {
                image.write_ansi(&mut buf, *protocol);
            }
            buf.push_str("\r\n");
        }
        for (i, row) in rendered.iter().enumerate() {
            if i > 0 {
                buf.push_str("\r\n");
            }
            if let Some((row, _)) = row {
                buf.push_str("\x1b[2K");
                buf.push_str(row);
            }
        }
        if rendered.is_empty() {
            // The (empty) viewport still owns the line the cursor sits on.
            buf.push_str("\x1b[2K");
        }
        // Rows of a taller previous viewport that this paint did not overwrite. They are below the
        // cursor, so there is room for a relative step down (no scrolling).
        let covered = history.len() + rendered.len().max(1);
        let leftover = if erase_first {
            0
        } else {
            (self.painted_rows as usize).saturating_sub(covered)
        };
        if leftover > 0 {
            buf.push_str("\x1b[B\r");
            erase_below(&mut buf, rows);
            buf.push_str("\x1b[A");
        }

        let n = rendered.len();
        let bottom = n.saturating_sub(1);
        let target = vp.cursor.map(|(r, c)| {
            (
                (r as usize).saturating_sub(dropped).min(bottom),
                (c as usize).min(width.saturating_sub(1)),
            )
        });
        let rest_row = target.map_or(bottom, |(r, _)| r);
        if bottom > rest_row {
            buf.push_str(&format!("\x1b[{}A", bottom - rest_row));
        }
        buf.push_str(WRAP_ON);
        if let Some((_, c)) = target {
            buf.push_str(&format!("\x1b[{}G", c + 1));
            buf.push_str(CURSOR_SHOW);
        }
        buf.push_str(SYNC_END);

        if !self.out.try_write_frame(buf.into_bytes())? {
            self.deferred_paint = true;
            return Ok(());
        }
        self.deferred_paint = false;
        if let Some(title) = next_title {
            self.inline_title = Some(title.clone());
            self.title = Some(title);
        }
        self.signals.accept(next_signals);
        if self.real && !signals.is_empty() {
            *SIGNALS_RESET.lock().unwrap_or_else(|e| e.into_inner()) =
                self.signals.reset_sequence();
        }
        self.out.flush()?;

        self.history_written += history.len();
        if !history.is_empty() && self.history_width.is_none() {
            self.history_width = Some(cols);
        }
        self.history_log.extend(history.iter().map(|(_, w)| *w));
        let excess = self.history_log.len().saturating_sub(HISTORY_LOG_ROWS);
        self.history_log.drain(..excess);
        let oldest = self.history_written - self.history_log.len();
        while self.block_starts.front().is_some_and(|s| s.row < oldest) {
            self.block_starts.pop_front();
        }
        let committed = history.len();
        self.pending.drain(..committed);
        self.pending_images.retain_mut(|(at, _, _)| {
            if *at < committed {
                false
            } else {
                *at -= committed;
                true
            }
        });
        if !self.pending.is_empty() {
            self.deferred_paint = true;
        }
        self.painted_rows = n as u16;
        self.last_rendered
            .resize_with(rendered.len(), || (String::new(), 0));
        for (i, row) in rendered.into_iter().enumerate() {
            if let Some(row) = row {
                self.last_rendered[i] = row;
            }
        }
        self.painted_widths = self.last_rendered.iter().map(|r| r.1).collect();
        self.cursor_row = rest_row as u16;
        self.last_size = (cols, rows);
        self.force_erase = false;
        self.last_frame = Some((visible.to_vec(), vp.cursor));
        UP_ROWS.store(self.cursor_row, Ordering::SeqCst);
        Ok(())
    }

    /// Display reset: erase screen and scrollback. Uncommitted rows are discarded; the controller
    /// re-commits whatever it wants to show again.
    pub fn clear_screen(&mut self) -> Result<()> {
        self.flush_output()?;
        self.out.write_all(b"\x1b[2J\x1b[3J\x1b[H")?;
        self.out.flush()?;
        self.pending.clear();
        self.painted_rows = 0;
        self.pending_images.clear();
        self.painted_widths.clear();
        self.last_frame = None;
        self.cursor_row = 0;
        self.force_erase = false;
        self.last_size = self.size();
        self.history_width = None;
        self.reflow_since = None;
        self.history_log.clear();
        self.block_starts.clear();
        self.reflow_up = None;
        self.owned_next = false;
        self.foreign_until = 0;
        UP_ROWS.store(0, Ordering::SeqCst);
        Ok(())
    }

    /// Show a full-screen panel on the alternate screen. The panel stays open across calls, so the
    /// caller can keep running (an agent turn keeps streaming) and draw it with
    /// [`InlineTerminal::draw_overlay`] whenever it likes; [`InlineTerminal::close_overlay`] brings the
    /// inline view back exactly (the terminal restores the normal buffer and cursor; the next paint
    /// redraws the viewport and flushes history committed meanwhile). Idempotent.
    pub fn open_overlay(&mut self) -> Result<()> {
        if self.overlay.is_some() {
            return Ok(());
        }
        self.flush_output()?;
        let mut enter = String::from(ALT_ENTER);
        if self.real {
            // Kitty keyboard flags are per screen: the alternate screen starts with none.
            if self.keyboard_flags {
                push_command(
                    &mut enter,
                    &PushKeyboardEnhancementFlags(KEYBOARD_FLAGS_WANTED),
                );
            }
            IN_ALT_SCREEN.store(true, Ordering::SeqCst);
        }
        push_command(&mut enter, &EnableBracketedPaste);
        if self.overlay_mouse {
            enter.push_str(MOUSE_ON);
        }
        self.out.write_all(enter.as_bytes())?;
        self.out.flush()?;
        let buffer = SharedBuffer::default();
        let backend = OverlayBackend {
            inner: CrosstermBackend::new(buffer.clone()),
            size_override: (!self.real).then_some(self.fake_size),
            cursor_hidden: None,
        };
        match Terminal::with_options(
            backend,
            TerminalOptions {
                viewport: RatatuiViewport::Fullscreen,
            },
        ) {
            Ok(terminal) => {
                self.overlay = Some(OverlaySession {
                    terminal,
                    buffer,
                    redraw: false,
                });
                Ok(())
            }
            Err(error) => {
                let _ = self.restore_inline_screen();
                Err(error.into())
            }
        }
    }

    /// Whether a panel currently owns the (alternate) screen.
    #[cfg(test)]
    pub fn overlay_open(&self) -> bool {
        self.overlay.is_some()
    }

    /// Draw one frame of the open panel as a single synchronized write (unchanged cells are skipped).
    #[cfg(test)]
    pub fn draw_overlay(&mut self, f: impl FnOnce(&mut ratatui::Frame)) -> Result<()> {
        self.draw_overlay_placed(|frame| {
            f(frame);
            Vec::new()
        })
    }

    /// Like [`Self::draw_overlay`], then draws the native image placements the frame returns. Placements
    /// are written only when the terminal speaks a graphics protocol.
    pub fn draw_overlay_placed(
        &mut self,
        f: impl FnOnce(&mut ratatui::Frame) -> Vec<super::images::Placement>,
    ) -> Result<()> {
        let protocol = self.image_protocol();
        let title = self
            .panel_title()
            .filter(|t| self.title.as_ref() != Some(t));
        let Some(session) = &mut self.overlay else {
            bail!("no panel is open");
        };
        if session.redraw {
            session.terminal.clear()?;
        }
        let mut placements = Vec::new();
        session.terminal.draw(|frame| placements = f(frame))?;
        let bytes = std::mem::take(&mut *session.buffer.0.borrow_mut());
        if bytes.is_empty() && title.is_none() {
            return Ok(());
        }
        let mut frame = Vec::with_capacity(bytes.len() + SYNC_BEGIN.len() + SYNC_END.len());
        frame.extend_from_slice(SYNC_BEGIN.as_bytes());
        if let Some(title) = &title {
            frame.extend_from_slice(format!("\x1b]0;{title}\x07").as_bytes());
        }
        frame.extend_from_slice(&bytes);
        if let Some(protocol) = protocol {
            let mut images = String::new();
            super::images::write_placements(&mut images, protocol, &placements);
            frame.extend_from_slice(images.as_bytes());
        }
        frame.extend_from_slice(SYNC_END.as_bytes());
        if !self.out.try_write_frame(frame)? {
            session.redraw = true;
            return Ok(());
        }
        session.redraw = false;
        if title.is_some() {
            self.title = title;
        }
        self.out.flush()?;
        Ok(())
    }

    /// `(columns, rows)` of the open panel (the terminal size when none is open).
    #[cfg(test)]
    pub fn overlay_size(&self) -> (u16, u16) {
        match &self.overlay {
            Some(session) => session
                .terminal
                .size()
                .map_or(self.size(), |s| (s.width, s.height)),
            None => self.size(),
        }
    }

    /// Open an overlay for the duration of `f`, restoring the inline screen on success or error.
    pub fn with_overlay<R>(
        &mut self,
        f: impl FnOnce(&mut OverlayTerminal<'_>) -> Result<R>,
    ) -> Result<R> {
        self.open_overlay()?;
        let result = {
            let mut panel = OverlayTerminal { terminal: self };
            f(&mut panel)
        };
        let close = self.close_overlay();
        match (result, close) {
            (Ok(value), Ok(())) => Ok(value),
            (Err(error), _) => Err(error),
            (Ok(_), Err(error)) => Err(error),
        }
    }

    /// Leave the alternate screen; the next paint redraws the inline viewport. Idempotent.
    pub fn close_overlay(&mut self) -> Result<()> {
        if self.overlay.is_none() {
            return Ok(());
        }
        self.flush_output()?;
        self.overlay.take();
        // The next inline paint sees a different title and puts the session's back.
        self.panel_name = None;
        if self.image_protocol() == Some(super::images::ImageProtocol::Kitty) {
            self.out.write_all(b"\x1b_Ga=d,d=A,q=2\x1b\\")?;
            self.out.flush()?;
        }
        self.restore_inline_screen()?;
        Ok(())
    }

    /// Ask for mouse reports (wheel and buttons) while a panel is open. Takes effect at the next open.
    pub fn set_overlay_mouse(&mut self, enabled: bool) {
        self.overlay_mouse = enabled;
    }

    /// Name the open panel in the terminal title: `<name> · <inline title>`, the name first so a
    /// narrow tab still says where you are. Written with the next panel frame; cleared on close.
    pub fn set_panel_name(&mut self, name: &str) {
        let name = text::one_line(name.trim());
        self.panel_name = (!name.is_empty()).then_some(name);
    }

    fn panel_title(&self) -> Option<String> {
        let name = self.panel_name.as_deref()?;
        Some(match self.inline_title.as_deref() {
            Some(base) if !base.is_empty() => format!("{name} · {base}"),
            _ => name.to_owned(),
        })
    }

    fn restore_inline_screen(&mut self) -> io::Result<()> {
        // Harmless when reporting was never enabled; never leaves it on for the inline screen.
        let mut leave = String::from(MOUSE_OFF);
        if self.real && self.keyboard_flags {
            push_command(&mut leave, &PopKeyboardEnhancementFlags);
        }
        leave.push_str(CURSOR_SHOW);
        leave.push_str(ALT_LEAVE);
        push_command(&mut leave, &EnableBracketedPaste);
        let restored = self
            .out
            .write_all(leave.as_bytes())
            .and_then(|()| self.out.flush());
        if self.real {
            IN_ALT_SCREEN.store(false, Ordering::SeqCst);
        }
        self.force_erase = true;
        restored
    }

    /// Erase the live region and park the cursor at column 0 where it began, so the shell prompt
    /// continues below the conversation. Idempotent; also runs from `Drop` and the panic hook.
    pub fn leave(&mut self) {
        if self.left {
            return;
        }
        if !self.real || ACTIVE.load(Ordering::SeqCst) {
            let _ = self.out.drain(FLUSH_TIMEOUT);
        }
        if self.overlay.take().is_some() {
            let _ = self.restore_inline_screen();
        }
        self.left = true;
        if self.real && !ACTIVE.swap(false, Ordering::SeqCst) {
            return; // the panic hook already restored the terminal
        }
        let (cols, terminal_rows) = self.size();
        // Pending rows go out in bounded frames, and the terminal-mode resets as a separate small
        // frame that is always attempted: if the rows were refused (a long replayed transcript),
        // the user's shell must still leave raw mode, bracketed paste and the keyboard protocol.
        let mut frames = Vec::new();
        let mut s = String::new();
        if self.cursor_row > 0 {
            s.push_str(&format!("\x1b[{}A", self.cursor_row));
        }
        s.push('\r');
        erase_below(&mut s, terminal_rows);
        let mut linker = self.linker.as_mut().filter(|_| self.linking);
        for (index, line) in self.pending.iter().enumerate() {
            s.push_str(&render_row_linked(line, cols as usize, linker.as_deref_mut()).0);
            for (_, image, protocol) in self
                .pending_images
                .iter()
                .filter(|(at, image, _)| *at == index && image.fits(cols, terminal_rows))
            {
                image.write_ansi(&mut s, *protocol);
            }
            s.push_str("\r\n");
            if s.len() >= HISTORY_FRAME_BYTES {
                frames.push(std::mem::take(&mut s));
            }
        }
        if !s.is_empty() {
            frames.push(s);
        }
        let mut rows_written = true;
        for frame in frames {
            let accepted = self
                .out
                .try_write_frame(frame.as_bytes().to_vec())
                .unwrap_or(false)
                || (self.out.drain(FLUSH_TIMEOUT).is_ok()
                    && self
                        .out
                        .try_write_frame(frame.into_bytes())
                        .unwrap_or(false));
            if !accepted {
                rows_written = false;
                break;
            }
        }
        let mut resets = String::new();
        resets.push_str(WRAP_ON);
        resets.push_str(CURSOR_SHOW);
        if self.real {
            if self.keyboard_flags {
                push_command(&mut resets, &PopKeyboardEnhancementFlags);
            }
            push_command(&mut resets, &DisableBracketedPaste);
            push_command(&mut resets, &DisableFocusChange);
            super::termcaps::set_focus(None);
        }
        resets.push_str(&self.signal_update(None));
        let resets = resets.into_bytes();
        if !self.out.try_write_frame(resets.clone()).unwrap_or(false) {
            let _ = self.out.drain(FLUSH_TIMEOUT);
            let _ = self.out.try_write_frame(resets);
        }
        if rows_written {
            let _ = self.out.flush();
            self.history_written += self.pending.len();
            self.pending.clear();
            self.pending_images.clear();
            self.painted_rows = 0;
            self.cursor_row = 0;
            UP_ROWS.store(0, Ordering::SeqCst);
        }
        if self.real {
            // Teardown barrier: the restored shell must not share the terminal with queued bytes.
            let _ = self.out.drain(FLUSH_TIMEOUT);
            input::stop();
            let _ = disable_raw_mode();
        }
    }

    /// Hand the real terminal to an external full-screen program (`$EDITOR`): erase the live
    /// viewport, restore cooked mode, run `f`, then re-enter raw mode and let the next paint redraw
    /// the viewport below wherever the cursor ended up. Committed rows (pending or already
    /// written) are neither dropped nor repeated. The terminal is re-armed even if `f` panics.
    pub fn suspend<R>(&mut self, f: impl FnOnce() -> R) -> Result<R> {
        self.suspend_with_notice("", f)
    }

    /// [`Self::suspend`], first leaving one line that says who has the terminal and how to return.
    pub fn suspend_with_notice<R>(&mut self, notice: &str, f: impl FnOnce() -> R) -> Result<R> {
        self.flush_output()?;
        // A panel never covers an external program; it comes back afterwards.
        let reopen = self.overlay.is_some();
        self.close_overlay()?;
        let mut s = String::new();
        if self.cursor_row > 0 {
            s.push_str(&format!("\x1b[{}A", self.cursor_row));
        }
        s.push('\r');
        erase_below(&mut s, self.size().1);
        s.push_str(WRAP_ON);
        s.push_str(CURSOR_SHOW);
        if self.keyboard_flags {
            push_command(&mut s, &PopKeyboardEnhancementFlags);
        }
        push_command(&mut s, &DisableBracketedPaste);
        push_command(&mut s, &DisableFocusChange);
        super::termcaps::set_focus(None);
        // The shell (or the program) owns the tab while Dial is away; the next paint restores it.
        s.push_str(&self.signal_update(None));
        if !notice.is_empty() {
            // Raw mode is still on here, so the line needs its own carriage return.
            s.push_str(&crate::ui::text::one_line(notice));
            s.push_str("\r\n");
        }
        self.out.write_all(s.as_bytes())?;
        self.out.flush()?;
        // The viewport no longer exists; the cursor now rests where it began.
        self.painted_rows = 0;
        self.painted_widths.clear();
        self.cursor_row = 0;
        UP_ROWS.store(0, Ordering::SeqCst);
        // A failed raw-mode exit must not return early: the screen and keyboard flags were already
        // handed back, so the program is skipped and the terminal is re-armed below regardless.
        let left = if self.real {
            self.flush_output().and_then(|()| {
                input::stop();
                disable_raw_mode().context("leaving raw mode")
            })
        } else {
            Ok(())
        };
        let value = match left {
            Err(error) => Err(error),
            Ok(()) => match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
                Ok(value) => Ok(value),
                Err(panic) => {
                    // The panic hook already restored the terminal (`emergency_restore`). Re-arming here
                    // would leave raw mode, keyboard flags and bracketed paste on once the process unwinds.
                    // The viewport is gone either way, so the next paint must repaint from scratch.
                    self.force_erase = true;
                    self.last_size = self.size();
                    std::panic::resume_unwind(panic)
                }
            },
        };

        let rearm = (|| -> Result<()> {
            if self.real {
                enable_raw_mode().context("re-enabling raw mode")?;
                input::start().context("restarting terminal input")?;
            }
            let mut s = String::new();
            if self.keyboard_flags {
                push_command(&mut s, &PushKeyboardEnhancementFlags(KEYBOARD_FLAGS_WANTED));
            }
            push_command(&mut s, &EnableBracketedPaste);
            if self.real {
                push_command(&mut s, &EnableFocusChange);
            }
            self.out.write_all(s.as_bytes())?;
            self.out.flush()?;
            Ok(())
        })();
        let rearmed = rearm.is_ok();
        // The program may have scrolled or cleared the screen: repaint from the cursor, erasing below.
        self.force_erase = true;
        self.last_size = self.size();
        let outcome = rearm.and(value);
        if reopen && rearmed {
            self.open_overlay()?;
        }
        outcome
    }

    /// Job-control suspend (Ctrl+Z): restore the terminal, stop dial's process group with SIGTSTP
    /// and, once the shell resumes it (`fg`), re-arm raw mode so the next paint redraws everything.
    /// Without job control (an orphaned process group) the kernel discards the signal and this
    /// returns at once.
    #[cfg(unix)]
    pub fn suspend_process(&mut self) -> Result<()> {
        // SIGTSTP rather than SIGSTOP: an orphaned group ignores it instead of stopping forever.
        self.suspend_with_notice("Dial is paused. Type fg to return.", || {
            // SAFETY: kill(2) with pid 0 signals our own process group; no memory is involved.
            unsafe { libc::kill(0, libc::SIGTSTP) };
        })
    }
}

impl Drop for InlineTerminal {
    fn drop(&mut self) {
        self.leave();
    }
}

/// Test constructor: no TTY, no raw mode, no panic hook; everything is written to `out`.
#[cfg(any(test, feature = "test-support"))]
pub fn with_writer(out: Box<dyn Write>, size: (u16, u16)) -> InlineTerminal {
    InlineTerminal::build(Sink::direct(out), size, false, false)
}

/// `REPORT_EVENT_TYPES` makes the terminal send key releases, which hold-to-talk needs. Terminals
/// without the protocol never send them; voice then falls back to press-to-toggle.
const KEYBOARD_FLAGS_WANTED: KeyboardEnhancementFlags =
    KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
        .union(KeyboardEnhancementFlags::REPORT_ALTERNATE_KEYS)
        .union(KeyboardEnhancementFlags::REPORT_EVENT_TYPES);

/// True when the terminal accepted the keyboard enhancement flags and so reports key releases.
pub fn reports_key_releases() -> bool {
    KEY_RELEASES.load(Ordering::SeqCst)
}

/// Unix parses CSI-u, so request it even when a multiplexer filters the capability probe.
/// Windows uses native console key records and must not ask for encoded key-release text.
/// Detection remains separate: requesting reports alone does not prove they are available.
fn terminal_input_setup(keyboard_flags: bool) -> String {
    let mut setup = String::new();
    if keyboard_flags {
        push_command(
            &mut setup,
            &PushKeyboardEnhancementFlags(KEYBOARD_FLAGS_WANTED),
        );
    }
    push_command(&mut setup, &EnableBracketedPaste);
    push_command(&mut setup, &EnableFocusChange);
    setup
}

fn push_command(into: &mut String, command: &impl Command) {
    // Writing into a String cannot fail.
    let _ = command.write_ansi(into);
}

/// Asks the terminal for its background colour (OSC 11), followed by a device-attributes query
/// every terminal answers, so a terminal without OSC 11 support costs one round trip instead of
/// the whole timeout. Runs in raw mode before the input reader starts; input typed in this
/// instant is discarded. `None` when the terminal does not say.
///
/// Reads through a duplicate of stdin, never `/dev/tty`: macOS `poll(2)` rejects the `/dev/tty`
/// alias (`POLLNVAL`), which ended the wait at once and left the reply to the input reader, where
/// it arrived as typed text (`11;rgb:…`).
#[cfg(unix)]
fn query_background_dark() -> Option<bool> {
    use std::io::Read;
    use std::os::fd::AsFd;
    const LIMIT: std::time::Duration = std::time::Duration::from_millis(200);
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return None;
    }
    let mut tty = std::fs::File::from(io::stdin().as_fd().try_clone_to_owned().ok()?);
    let mut out = io::stdout();
    out.write_all(b"\x1b]11;?\x1b\\\x1b[c").ok()?;
    out.flush().ok()?;
    let deadline = std::time::Instant::now() + LIMIT;
    let mut reply = Vec::new();
    let mut chunk = [0u8; 256];
    loop {
        let answered = reply
            .windows(3)
            .position(|w| w == b"\x1b[?")
            .is_some_and(|at| reply[at..].contains(&b'c'));
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if answered || left.is_zero() || reply.len() > 4096 {
            break;
        }
        match crate::platform::terminal::input_ready(&tty, left) {
            Ok(Some(true)) => match tty.read(&mut chunk) {
                Ok(read) if read > 0 => reply.extend_from_slice(&chunk[..read]),
                _ => break,
            },
            _ => break,
        }
    }
    super::termcaps::background_dark_from_reply(&reply)
}

/// Best-effort restore from a panic: the `InlineTerminal` is not reachable, so statics carry the facts.
fn emergency_restore() {
    let ui_thread = UI_THREAD.lock().ok().and_then(|g| *g);
    // A panic on a worker thread is caught there; tearing down the live UI for it would be wrong.
    if ui_thread != Some(std::thread::current().id()) || !ACTIVE.swap(false, Ordering::SeqCst) {
        return;
    }
    // Let queued output reach the terminal first, bounded: the reset below must come after it.
    output::drain_current(PANIC_FLUSH);
    input::halt_for_panic();
    let mut s = String::new();
    let keyboard = KEYBOARD_FLAGS.load(Ordering::SeqCst);
    if IN_ALT_SCREEN.swap(false, Ordering::SeqCst) {
        if keyboard {
            push_command(&mut s, &PopKeyboardEnhancementFlags);
        }
        s.push_str(MOUSE_OFF);
        s.push_str(ALT_LEAVE);
    }
    let up = UP_ROWS.load(Ordering::SeqCst);
    if up > 0 {
        s.push_str(&format!("\x1b[{up}A"));
    }
    s.push_str("\r\x1b[J");
    s.push_str(WRAP_ON);
    s.push_str(CURSOR_SHOW);
    if keyboard {
        push_command(&mut s, &PopKeyboardEnhancementFlags);
    }
    push_command(&mut s, &DisableBracketedPaste);
    push_command(&mut s, &DisableFocusChange);
    if let Ok(reset) = SIGNALS_RESET.try_lock() {
        s.push_str(&reset);
    }
    let mut stdout = io::stdout();
    let _ = stdout.write_all(s.as_bytes());
    let _ = stdout.flush();
    let _ = disable_raw_mode();
}

fn install_panic_hook() {
    HOOK.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            emergency_restore();
            previous(info);
        }));
    });
}

// ---------------------------------------------------------------------------------------------
// Overlay (alternate screen)
// ---------------------------------------------------------------------------------------------

/// The open panel: a ratatui terminal whose output is collected in memory and written to the
/// real terminal as one synchronized write per frame.
struct OverlaySession {
    terminal: Terminal<OverlayBackend<SharedBuffer>>,
    buffer: SharedBuffer,
    /// Ratatui advanced its diff buffers, but the transport deferred the previous frame.
    redraw: bool,
}

/// A writer the session keeps a second handle to, so frames can be moved to `InlineTerminal::out`.
#[derive(Clone, Default)]
struct SharedBuffer(std::rc::Rc<std::cell::RefCell<Vec<u8>>>);

impl Write for SharedBuffer {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0.borrow_mut().extend_from_slice(data);
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// `CrosstermBackend` with an optional fixed size so overlays can run against a captured writer
/// (tests) where no TTY can be queried.
struct OverlayBackend<W: Write> {
    inner: CrosstermBackend<W>,
    size_override: Option<(u16, u16)>,
    /// Last cursor visibility written (`None` until the first call), so an unchanged frame
    /// does not re-send the hide/show that ratatui issues on every draw.
    cursor_hidden: Option<bool>,
}

impl<W: Write> Backend for OverlayBackend<W> {
    type Error = io::Error;

    fn draw<'b, I>(&mut self, content: I) -> io::Result<()>
    where
        I: Iterator<Item = (u16, u16, &'b Cell)>,
    {
        // An empty diff must write nothing: crossterm's draw still emits style resets.
        let mut content = content.peekable();
        if content.peek().is_none() {
            return Ok(());
        }
        self.inner.draw(content)
    }
    fn hide_cursor(&mut self) -> io::Result<()> {
        if self.cursor_hidden != Some(true) {
            self.inner.hide_cursor()?;
            self.cursor_hidden = Some(true);
        }
        Ok(())
    }
    fn show_cursor(&mut self) -> io::Result<()> {
        if self.cursor_hidden != Some(false) {
            self.inner.show_cursor()?;
            self.cursor_hidden = Some(false);
        }
        Ok(())
    }
    fn get_cursor_position(&mut self) -> io::Result<Position> {
        if self.size_override.is_some() {
            Ok(Position::new(0, 0))
        } else {
            self.inner.get_cursor_position()
        }
    }
    fn set_cursor_position<P: Into<Position>>(&mut self, position: P) -> io::Result<()> {
        self.inner.set_cursor_position(position)
    }
    fn clear(&mut self) -> io::Result<()> {
        self.inner.clear()
    }
    fn clear_region(&mut self, clear_type: ClearType) -> io::Result<()> {
        self.inner.clear_region(clear_type)
    }
    fn size(&self) -> io::Result<Size> {
        match self.size_override {
            Some((width, height)) => Ok(Size::new(width, height)),
            None => self.inner.size(),
        }
    }
    fn window_size(&mut self) -> io::Result<WindowSize> {
        match self.size_override {
            Some((columns, rows)) => Ok(WindowSize {
                columns_rows: Size::new(columns, rows),
                pixels: Size::new(0, 0),
            }),
            None => self.inner.window_size(),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        Backend::flush(&mut self.inner)
    }
}

// ---------------------------------------------------------------------------------------------
// Rows -> ANSI
// ---------------------------------------------------------------------------------------------

/// SGR-encode each row, clipped to `width` cells (never bisecting a grapheme), control characters
/// removed, with a style reset at the end of every row.
pub fn rows_to_ansi(rows: &[Line<'static>], width: u16) -> Vec<String> {
    rows.iter()
        .map(|line| render_row(line, width as usize).0)
        .collect()
}

/// The encoded row and the number of cells it occupies.
fn render_row(line: &Line<'_>, width: usize) -> (String, usize) {
    encode_row(line, width, &[])
}

/// [`render_row`] with OSC 8 links on the URLs and existing paths `linker` finds in the row's
/// visible text.
fn render_row_linked(
    line: &Line<'_>,
    width: usize,
    linker: Option<&mut Linker>,
) -> (String, usize) {
    let Some(linker) = linker else {
        return render_row(line, width);
    };
    let mut plain = String::new();
    let used = visible_graphemes(line, width, |_, grapheme| plain.push_str(grapheme));
    let links = linker.links(&plain, used + LINK_EDGE >= width);
    encode_row(line, width, &links)
}

/// Call `each` with the style and text of every grapheme that fits in `width` cells (control
/// characters dropped); returns the cells used.
fn visible_graphemes(line: &Line<'_>, width: usize, mut each: impl FnMut(Style, &str)) -> usize {
    let mut used = 0;
    for span in &line.spans {
        let style = line.style.patch(span.style);
        for grapheme in span.content.graphemes(true) {
            if grapheme.chars().any(char::is_control) {
                continue;
            }
            let w = text::width(grapheme);
            if used + w > width {
                return used;
            }
            each(style, grapheme);
            used += w;
        }
    }
    used
}

/// SGR-encode the row; `links` are byte ranges of its visible text and their URLs.
fn encode_row(
    line: &Line<'_>,
    width: usize,
    links: &[(std::ops::Range<usize>, String)],
) -> (String, usize) {
    let mut out = String::new();
    let mut current = Style::default();
    let mut at = 0;
    let mut links = links.iter().peekable();
    let mut open: Option<usize> = None;
    let used = visible_graphemes(line, width, |style, grapheme| {
        if open.is_some_and(|end| at >= end) {
            out.push_str(LINK_END);
            open = None;
        }
        while links.peek().is_some_and(|(range, _)| range.end <= at) {
            links.next();
        }
        if open.is_none()
            && let Some((range, url)) = links.next_if(|(range, _)| range.start <= at)
        {
            out.push_str("\x1b]8;;");
            out.push_str(url);
            out.push_str("\x1b\\");
            open = Some(range.end);
        }
        if style != current {
            if style == Style::default() {
                out.push_str(RESET);
            } else {
                push_sgr(&mut out, style);
            }
            current = style;
        }
        out.push_str(grapheme);
        at += grapheme.len();
    });
    if open.is_some() {
        out.push_str(LINK_END);
    }
    out.push_str(RESET);
    (out, used)
}

/// Absolute SGR for `style` (starts with a reset so stale attributes never leak between spans).
fn push_sgr(out: &mut String, style: Style) {
    out.push_str("\x1b[0");
    let modifiers = style.add_modifier - style.sub_modifier;
    for (flag, code) in [
        (Modifier::BOLD, 1),
        (Modifier::DIM, 2),
        (Modifier::ITALIC, 3),
        (Modifier::UNDERLINED, 4),
        (Modifier::SLOW_BLINK, 5),
        (Modifier::RAPID_BLINK, 6),
        (Modifier::REVERSED, 7),
        (Modifier::HIDDEN, 8),
        (Modifier::CROSSED_OUT, 9),
    ] {
        if modifiers.contains(flag) {
            out.push_str(&format!(";{code}"));
        }
    }
    if let Some(fg) = style.fg {
        push_color(out, fg, false);
    }
    if let Some(bg) = style.bg {
        push_color(out, bg, true);
    }
    out.push('m');
}

fn push_color(out: &mut String, color: Color, background: bool) {
    let base = if background { 40 } else { 30 };
    let named = |offset: u8| format!(";{}", base + offset);
    let bright = |offset: u8| format!(";{}", base + 60 + offset);
    let code = match color {
        Color::Reset => format!(";{}", base + 9),
        Color::Black => named(0),
        Color::Red => named(1),
        Color::Green => named(2),
        Color::Yellow => named(3),
        Color::Blue => named(4),
        Color::Magenta => named(5),
        Color::Cyan => named(6),
        Color::Gray => named(7),
        Color::DarkGray => bright(0),
        Color::LightRed => bright(1),
        Color::LightGreen => bright(2),
        Color::LightYellow => bright(3),
        Color::LightBlue => bright(4),
        Color::LightMagenta => bright(5),
        Color::LightCyan => bright(6),
        Color::White => bright(7),
        Color::Rgb(r, g, b) => format!(";{};2;{r};{g};{b}", base + 8),
        Color::Indexed(i) => format!(";{};5;{i}", base + 8),
    };
    out.push_str(&code);
}

#[cfg(test)]
mod tests;
