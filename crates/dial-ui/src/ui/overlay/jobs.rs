//! Background processes the agent started with `bg`: pick one, watch its terminal and type into it.
//! The controller feeds the job list and the emulated screen ([`JobsOverlay::set_jobs`],
//! [`JobsOverlay::set_screen`]) and delivers keystrokes it receives as [`OverlayEvent::JobInput`];
//! this panel never touches a process itself.
use super::{
    DrawCtx, OverlayEvent,
    widgets::{
        filled, hint, hint_line, list_row, panel, pressed, roster_cell, roster_lead, scroll_cell,
    },
};
use crate::ui::{
    chrome::Section,
    keys::{Action, Keymap},
    text,
    theme::{Sym, Tok},
};
use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    Frame,
    style::{Modifier, Style},
    text::{Line, Span},
};

/// One row of the job list, as the controller reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JobRow {
    pub name: String,
    pub command: String,
    pub status: String,
    /// Native owner evidence, independent of the legacy machine-status diagnostic.
    pub process_outcome: Option<crate::runtime::execution::ProcessOutcome>,
    pub running: bool,
    pub stop_requested: bool,
    /// Runs on a pseudo-terminal, so full-screen programs and line editing work.
    pub terminal: bool,
    /// `session`, `persist` or `detached`.
    pub mode: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobLifecycle {
    Running,
    StopRequested,
    Cancelled,
    Failed,
    Stopped,
    Completed,
    Unknown,
}

impl JobLifecycle {
    /// The same words as `StateMark::word`, capitalized: a cancelled job reads "Stopped".
    pub fn label(self) -> &'static str {
        match self {
            Self::Running => "Running",
            Self::StopRequested => "Stop requested",
            Self::Cancelled => "Stopped",
            Self::Failed => "Failed",
            Self::Stopped => "Stopped",
            Self::Completed => "Done",
            Self::Unknown => "Unknown",
        }
    }
}

impl JobRow {
    /// Lifecycle from owner evidence only; the label and the attention check both read this mapping.
    pub fn lifecycle(&self) -> JobLifecycle {
        if self.running {
            return if self.stop_requested {
                JobLifecycle::StopRequested
            } else {
                JobLifecycle::Running
            };
        }
        match self.process_outcome.as_ref() {
            Some(outcome) if outcome.cancelled => JobLifecycle::Cancelled,
            Some(outcome) if outcome.timed_out => JobLifecycle::Failed,
            Some(outcome) if self.stop_requested && outcome.signal.is_some() => {
                JobLifecycle::Stopped
            }
            Some(outcome) if outcome.exit_code == Some(0) => JobLifecycle::Completed,
            Some(outcome) if outcome.exit_code.is_some() || outcome.signal.is_some() => {
                JobLifecycle::Failed
            }
            _ => JobLifecycle::Unknown,
        }
    }

    /// Shared lifecycle wording from owner evidence only; no status-string interpretation.
    pub fn lifecycle_label(&self) -> &'static str {
        self.lifecycle().label()
    }

    pub fn needs_attention(&self) -> bool {
        self.lifecycle() == JobLifecycle::Failed
    }
}

#[derive(Default)]
pub struct JobsOverlay {
    panel_keys: super::panel_keys::PanelKeys,
    persistent: Vec<JobRow>,
    discovered: Option<std::time::Instant>,
    jobs: Vec<JobRow>,
    cursor: usize,
    attached: Option<String>,
    pending_selection: Option<String>,
    screen: Vec<String>,
    screen_cursor: Option<(u16, u16)>,
    terminal: Option<crate::runtime::terminal::Screen>,
    /// Distance from the newest pipe-output row; zero follows live output.
    output_scroll: usize,
    message: Option<(String, bool)>,
    /// List rows drawn by the last frame, so clicks map to the same rows.
    list_h: std::cell::Cell<usize>,
}

/// The chord that leaves an attached process (everything else is typed into it).
fn is_detach(key: &KeyEvent) -> bool {
    key.modifiers.contains(KeyModifiers::CONTROL)
        && matches!(key.code, KeyCode::Char(']') | KeyCode::Char('5'))
}

impl JobsOverlay {
    pub fn new() -> Self {
        Self::default()
    }

    /// Focus a requested process when its producer snapshot arrives; never attach or type.
    pub fn select_when_available(&mut self, name: String) {
        self.pending_selection = Some(name);
    }

    pub fn refresh_persistent(&mut self, load: impl FnOnce() -> Result<Vec<JobRow>, String>) {
        let now = std::time::Instant::now();
        if self
            .discovered
            .is_some_and(|last| now.duration_since(last).as_secs() < 3)
        {
            return;
        }
        self.discovered = Some(now);
        match load() {
            Ok(rows) => self.persistent = rows,
            Err(error) => {
                self.persistent.clear();
                self.banner(format!("Persistent jobs unavailable: {error}"), true);
            }
        }
    }

    /// Replace the list, keeping the selection on the same job when it still exists.
    pub fn set_jobs(&mut self, mut jobs: Vec<JobRow>) {
        let selected = self
            .jobs
            .get(self.cursor)
            .map(|job| (job.name.clone(), job.mode.clone()));
        jobs.extend_from_slice(&self.persistent);
        self.jobs = jobs;
        if let Some((name, mode)) = selected
            && let Some(index) = self
                .jobs
                .iter()
                .position(|job| job.name == name && job.mode == mode)
        {
            self.cursor = index;
        }
        self.cursor = self.cursor.min(self.jobs.len().saturating_sub(1));
        if let Some(name) = self.pending_selection.take() {
            if let Some(index) = self.jobs.iter().position(|job| job.name == name) {
                self.cursor = index;
            } else {
                self.message = Some((format!("{name} is no longer available"), true));
            }
        }
        if let Some(name) = &self.attached
            && !self
                .jobs
                .iter()
                .any(|job| &job.name == name && job.mode == "session")
        {
            self.message = Some((format!("{name} is no longer in the job table"), true));
            self.attached = None;
            self.screen.clear();
            self.terminal = None;
            self.screen_cursor = None;
        }
    }

    /// The job whose terminal is shown and receives keystrokes.
    pub fn attached(&self) -> Option<&str> {
        self.attached.as_deref()
    }

    pub fn set_screen(&mut self, rows: Vec<String>, cursor: Option<(u16, u16)>) {
        self.screen = rows;
        self.terminal = None;
        self.screen_cursor = cursor;
    }

    pub fn set_terminal(&mut self, terminal: Option<crate::runtime::terminal::Screen>) {
        self.terminal = terminal;
    }

    pub fn banner(&mut self, message: String, is_error: bool) {
        self.message = Some((text::one_line(&message), is_error));
    }

    /// Columns and rows available to an attached job's terminal on a `cols`×`rows` screen: the
    /// panel border takes two of each, the header and the footer one row each.
    #[cfg(test)]
    pub fn terminal_size(cols: u16, rows: u16) -> (u16, u16) {
        (cols.saturating_sub(2).max(1), rows.saturating_sub(4).max(1))
    }

    pub fn handle(&mut self, event: &Event, keys: &Keymap) -> OverlayEvent {
        if self.attached.is_none() && self.panel_keys.handle_key(event, keys, false) {
            return OverlayEvent::None;
        }
        if let Some(name) = self.attached.clone() {
            let interactive = self
                .jobs
                .iter()
                .any(|job| job.name == name && job.running && job.terminal);
            return match event {
                Event::Key(key) if pressed(key) => {
                    if is_detach(key)
                        || (!interactive
                            && crate::ui::overlay::panel_keys::matches(
                                keys,
                                Action::SelectCancel,
                                key,
                            ))
                    {
                        self.attached = None;
                        self.screen.clear();
                        self.terminal = None;
                        self.screen_cursor = None;
                        self.output_scroll = 0;
                        self.message = None;
                        return OverlayEvent::None;
                    }
                    if !interactive {
                        let page = self.list_h.get().max(1);
                        if keys.matches(Action::SelectUp, key) {
                            self.output_scroll = self.output_scroll.saturating_add(1);
                        } else if keys.matches(Action::SelectDown, key) {
                            self.output_scroll = self.output_scroll.saturating_sub(1);
                        } else if keys.matches(Action::SelectPageUp, key) {
                            self.output_scroll = self.output_scroll.saturating_add(page);
                        } else if keys.matches(Action::SelectPageDown, key) {
                            self.output_scroll = self.output_scroll.saturating_sub(page);
                        } else if key.code == KeyCode::Home {
                            self.output_scroll = self.screen.len();
                        } else if key.code == KeyCode::End {
                            self.output_scroll = 0;
                        }
                        self.output_scroll = self
                            .output_scroll
                            .min(self.screen.len().saturating_sub(page));
                        return OverlayEvent::None;
                    }
                    match key_bytes_mode(
                        key,
                        self.terminal
                            .as_ref()
                            .is_some_and(|screen| screen.application_cursor),
                    ) {
                        Some(bytes) => OverlayEvent::JobInput { name, bytes },
                        None => OverlayEvent::None,
                    }
                }
                Event::Paste(value) if interactive => OverlayEvent::JobInput {
                    name,
                    bytes: paste_bytes(
                        value,
                        self.terminal
                            .as_ref()
                            .is_some_and(|screen| screen.bracketed_paste),
                    ),
                },
                _ => OverlayEvent::None,
            };
        }
        let Event::Key(key) = event else {
            return OverlayEvent::None;
        };
        if !pressed(key) {
            return OverlayEvent::None;
        }
        if crate::ui::overlay::panel_keys::matches(keys, Action::SelectCancel, key) {
            return OverlayEvent::Close;
        }
        let last = self.jobs.len().saturating_sub(1);
        let page = self.list_h.get().max(1);
        if keys.matches(Action::SelectUp, key) {
            self.cursor = self.cursor.saturating_sub(1);
        } else if keys.matches(Action::SelectDown, key) {
            self.cursor = (self.cursor + 1).min(last);
        } else if keys.matches(Action::SelectPageUp, key) {
            self.cursor = self.cursor.saturating_sub(page);
        } else if keys.matches(Action::SelectPageDown, key) {
            self.cursor = (self.cursor + page).min(last);
        } else if key.code == KeyCode::Home && key.modifiers.is_empty() {
            self.cursor = 0;
        } else if key.code == KeyCode::End && key.modifiers.is_empty() {
            self.cursor = last;
        } else if key.code == KeyCode::Char('s')
            && key.modifiers.is_empty()
            && let Some(job) = self
                .jobs
                .get(self.cursor)
                .filter(|job| job.mode == "session" && job.running && !job.stop_requested)
        {
            return OverlayEvent::JobStop {
                name: job.name.clone(),
            };
        } else if key.code == KeyCode::Char('d')
            && key.modifiers.is_empty()
            && let Some(job) = self
                .jobs
                .get(self.cursor)
                .filter(|job| job.mode == "session" && !job.running)
        {
            return OverlayEvent::JobDismiss {
                name: job.name.clone(),
            };
        } else if keys.matches(Action::SelectConfirm, key)
            && let Some(job) = self
                .jobs
                .get(self.cursor)
                .filter(|job| job.mode == "session")
        {
            self.attached = Some(job.name.clone());
            self.screen.clear();
            self.terminal = None;
            self.screen_cursor = None;
            self.output_scroll = 0;
            self.message = (!job.running).then(|| {
                (
                    format!(
                        "{} · {} · {}; showing its last output",
                        job.lifecycle_label(),
                        job.name,
                        job.status
                    ),
                    false,
                )
            });
        }
        OverlayEvent::None
    }

    /// A left click on screen `row` of the list: selects the job drawn there; clicking the selected
    /// job attaches to it, like Enter. The list starts below the panel border.
    pub fn click(&mut self, row: u16) -> OverlayEvent {
        if self.panel_keys.open() || self.attached.is_some() || self.jobs.is_empty() {
            return OverlayEvent::None;
        }
        let list_h = self.list_h.get().max(1);
        let Some(offset) = usize::from(row)
            .checked_sub(1)
            .filter(|offset| *offset < list_h)
        else {
            return OverlayEvent::None;
        };
        let index = (self.cursor + 1).saturating_sub(list_h) + offset;
        if index >= self.jobs.len() {
            return OverlayEvent::None;
        }
        if index == self.cursor && self.jobs[index].mode == "session" {
            let job = &self.jobs[index];
            self.attached = Some(job.name.clone());
            self.screen.clear();
            self.terminal = None;
            self.screen_cursor = None;
            self.output_scroll = 0;
            self.message = (!job.running).then(|| {
                (
                    format!(
                        "{} · {} · {}; showing its last output",
                        job.lifecycle_label(),
                        job.name,
                        job.status
                    ),
                    false,
                )
            });
        } else {
            self.cursor = index;
        }
        OverlayEvent::None
    }

    pub fn draw(&mut self, frame: &mut Frame, ctx: &DrawCtx) {
        if self.panel_keys.draw(frame, ctx, "Processes", "Enter attaches or views output · Ctrl+] detaches without stopping the process · while attached, Ctrl+C goes only to that process terminal (the program decides how to respond). Other processes and workers continue.", false, false) {
            return;
        }
        let (title, extra) = match &self.attached {
            Some(name) => ("Output", text::one_line(name)),
            None => {
                let persistent = self.jobs.iter().filter(|job| job.mode == "persist").count();
                let running = self
                    .jobs
                    .iter()
                    .filter(|job| job.mode != "persist" && job.running)
                    .count();
                let finished = self.jobs.len() - persistent - running;
                let mut parts = Vec::new();
                if running > 0 {
                    parts.push(format!("{running} running"));
                }
                if finished > 0 {
                    parts.push(format!("{finished} finished"));
                }
                if persistent > 0 {
                    parts.push(format!("{persistent} persistent"));
                }
                let counts = if parts.is_empty() {
                    "none yet".to_owned()
                } else {
                    parts.join(&format!(" {} ", ctx.theme.sym(Sym::Dot)))
                };
                let wide = "Background processes";
                let title = if text::width(wide) + text::width(&counts) + 3
                    <= usize::from(frame.area().width)
                {
                    wide
                } else {
                    "Processes"
                };
                (title, counts)
            }
        };
        // Both titles share the top row, with an outer margin and a cell between them.
        let room = usize::from(frame.area().width).saturating_sub(text::width(title) + 3);
        let extra = text::ellipsize(&extra, room, ctx.theme.ascii());
        panel(frame, ctx.theme, Section::Sandbox, title, &extra, |w, h| {
            self.compose(w, h, ctx)
        });
    }

    fn compose(&self, width: u16, height: u16, ctx: &DrawCtx) -> Vec<Line<'static>> {
        let (w, h) = (usize::from(width), usize::from(height));
        if w == 0 || h == 0 {
            return Vec::new();
        }
        let theme = ctx.theme;
        let mut out = Vec::new();
        let message = |out: &mut Vec<Line<'static>>| {
            if let Some((message, error)) = &self.message {
                let tok = if *error { Tok::Error } else { Tok::Muted };
                out.push(filled(
                    vec![Span::styled(format!(" {message}"), theme.fg(tok))],
                    w,
                    Style::default(),
                ));
            }
        };
        if let Some(name) = &self.attached {
            let job = self.jobs.iter().find(|job| &job.name == name);
            let running = job.is_some_and(|job| job.running);
            let terminal = job.is_some_and(|job| job.terminal);
            let interactive = running && terminal;
            // A pending message (an input error, "has exited") replaces the header.
            match (&self.message, job) {
                (Some(_), _) => message(&mut out),
                (None, Some(job)) => {
                    let dot = theme.sym(Sym::Dot);
                    out.push(filled(
                        vec![Span::styled(
                            text::ellipsize(
                                &format!(
                                    " {} {dot} {} {dot} {} {dot} {}",
                                    job.lifecycle_label(),
                                    job.mode,
                                    text::one_line(&job.status),
                                    text::one_line(&job.command)
                                ),
                                w,
                                theme.ascii(),
                            ),
                            theme.fg(Tok::Muted),
                        )],
                        w,
                        Style::default(),
                    ))
                }
                (None, None) => out.push(Line::default()),
            }
            let body_h = h.saturating_sub(2);
            self.list_h.set(body_h);
            let start = if terminal {
                0
            } else {
                self.screen
                    .len()
                    .saturating_sub(body_h)
                    .saturating_sub(self.output_scroll)
            };
            for row in 0..body_h {
                if let Some(screen) = &self.terminal {
                    out.push(terminal_row(
                        screen.rows.get(row).map(Vec::as_slice).unwrap_or_default(),
                        screen
                            .cursor
                            .filter(|(r, _)| interactive && usize::from(*r) == row)
                            .map(|(_, c)| usize::from(c)),
                        w,
                    ));
                    continue;
                }
                let content = self
                    .screen
                    .get(start + row)
                    .map(String::as_str)
                    .unwrap_or("");
                let content = text::clip(&text::sanitize(content), w);
                let cursor = self
                    .screen_cursor
                    .filter(|(r, _)| interactive && usize::from(*r) == row)
                    .map(|(_, c)| usize::from(c));
                out.push(screen_row(&content, cursor, w, theme.fg(Tok::Text)));
            }
            // State words lead, muted; key hints follow with the way out last, so narrow footers
            // drop the middle hints, never the exit.
            let arrows = super::widgets::arrows(theme, super::widgets::Axis::Vertical);
            let (lead, segments) = if interactive {
                (
                    String::new(),
                    vec![
                        "Ctrl+C signals this terminal only".to_owned(),
                        "Ctrl+] detach (keeps running)".to_owned(),
                    ],
                )
            } else if terminal {
                (
                    format!(
                        "process exited{}read-only",
                        crate::ui::chrome::separator(theme)
                    ),
                    vec![hint(ctx.keys, Action::SelectCancel, "back")],
                )
            } else {
                (
                    "read-only".to_owned(),
                    vec![
                        format!("{arrows}/PgUp/PgDn scroll"),
                        "End follow".to_owned(),
                        hint(ctx.keys, Action::SelectCancel, "back"),
                    ],
                )
            };
            out.truncate(h.saturating_sub(1));
            out.push(super::widgets::hint_line_after(theme, &lead, &segments, w));
            return out;
        }
        if self.jobs.is_empty() {
            for line in text::wrap_words(
                "No background processes yet. Servers, watchers and other long-running commands the agent starts appear here. To start one, close this panel and ask, e.g. \"run the dev server in the background\".",
                w.saturating_sub(2).max(1),
            ) {
                out.push(filled(
                    vec![Span::styled(format!(" {line}"), theme.fg(Tok::Muted))],
                    w,
                    Style::default(),
                ));
            }
        }
        let list_h = h.saturating_sub(3).max(1);
        self.list_h.set(list_h);
        let scroll = (self.cursor + 1).saturating_sub(list_h);
        let ascii = theme.ascii();
        // Columns shrink on narrow panels; the command takes what is left and ends in an ellipsis.
        let name_w = (w / 4).clamp(8, 20);
        let mode_w = if w >= 60 { 10 } else { 0 };
        let status_w = (w / 6).clamp(10, 15); // Longest compact state plus a gap.
        for (index, job) in self.jobs.iter().enumerate().skip(scroll).take(list_h) {
            let selected = index == self.cursor;
            let [pointer, dot] = roster_lead(theme, selected, job.running);
            let mut meta = String::new();
            if mode_w > 0 {
                meta.push_str(&roster_cell(&job.mode, mode_w, ascii));
            }
            let state = job.lifecycle();
            let status =
                if state == JobLifecycle::StopRequested && status_w <= "Stop requested".len() {
                    "Stopping"
                } else {
                    state.label()
                };
            meta.push_str(&roster_cell(status, status_w, ascii));
            if job.terminal && w >= 60 {
                meta.push_str("pty ");
            }
            let used = 3 + 2 + name_w + text::width(&meta) + 1;
            out.push(list_row(
                theme,
                vec![
                    pointer,
                    dot,
                    Span::styled(roster_cell(&job.name, name_w, ascii), theme.fg(Tok::Text)),
                    Span::styled(meta, theme.fg(Tok::Muted)),
                    Span::styled(
                        text::ellipsize(
                            &text::one_line(&job.command),
                            w.saturating_sub(used),
                            ascii,
                        ),
                        theme.fg(Tok::Dim),
                    ),
                ],
                w.saturating_sub(1),
                selected,
            ));
            if let Some(row) = out.last_mut() {
                row.spans.push(scroll_cell(
                    theme,
                    index - scroll,
                    list_h,
                    self.jobs.len(),
                    scroll,
                ));
            }
        }
        while out.len() < h.saturating_sub(2) {
            out.push(Line::default());
        }
        message(&mut out);
        out.truncate(h.saturating_sub(1));
        let mut segments = Vec::new();
        if let Some(job) = self
            .jobs
            .get(self.cursor)
            .filter(|job| job.mode == "session")
        {
            // The action comes first: narrow footers drop hints from the middle.
            segments.push(hint(
                ctx.keys,
                Action::SelectConfirm,
                if job.running && job.terminal {
                    "attach"
                } else {
                    "view output"
                },
            ));
            if job.running && !job.stop_requested {
                segments.push("s stop".into());
            } else if !job.running {
                segments.push("d dismiss".into());
            }
            segments.push(format!(
                "{} select",
                super::widgets::arrows(theme, super::widgets::Axis::Vertical)
            ));
        }
        if self
            .jobs
            .get(self.cursor)
            .is_some_and(|j| j.mode == "persist")
        {
            segments.push("persistent · read only".into());
        }
        segments.push(hint(ctx.keys, Action::SelectCancel, "close"));
        out.push(hint_line(theme, &segments, w));
        out
    }
}

/// One emulated terminal row, with the job's cursor drawn as a reversed cell.
fn screen_row(content: &str, cursor: Option<usize>, width: usize, style: Style) -> Line<'static> {
    let Some(column) = cursor.filter(|column| *column < width) else {
        return filled(
            vec![Span::styled(content.to_owned(), style)],
            width,
            Style::default(),
        );
    };
    let mut before = String::new();
    let mut at = String::from(" ");
    let mut after = String::new();
    let mut used = 0;
    for grapheme in unicode_segmentation::UnicodeSegmentation::graphemes(content, true) {
        let cells = text::width(grapheme);
        if used < column {
            before.push_str(grapheme);
        } else if used == column {
            at = grapheme.to_owned();
        } else {
            after.push_str(grapheme);
        }
        used += cells.max(1);
    }
    if used < column {
        before.push_str(&" ".repeat(column - used));
    }
    filled(
        vec![
            Span::styled(before, style),
            Span::styled(at, style.add_modifier(Modifier::REVERSED)),
            Span::styled(after, style),
        ],
        width,
        Style::default(),
    )
}

/// The bytes a terminal sends for `key` (xterm conventions), or `None` for keys with no encoding.
pub fn key_bytes(key: &KeyEvent) -> Option<Vec<u8>> {
    key_bytes_mode(key, false)
}

fn key_bytes_mode(key: &KeyEvent, application_cursor: bool) -> Option<Vec<u8>> {
    let modifier = 1
        + u8::from(key.modifiers.contains(KeyModifiers::SHIFT))
        + 2 * u8::from(key.modifiers.contains(KeyModifiers::ALT))
        + 4 * u8::from(key.modifiers.contains(KeyModifiers::CONTROL));
    let final_byte = match key.code {
        KeyCode::Up => Some('A'),
        KeyCode::Down => Some('B'),
        KeyCode::Right => Some('C'),
        KeyCode::Left => Some('D'),
        KeyCode::Home => Some('H'),
        KeyCode::End => Some('F'),
        KeyCode::F(n @ 1..=4) => Some(char::from(b'P' + n - 1)),
        _ => None,
    };
    if let Some(final_byte) = final_byte {
        return Some(if modifier != 1 {
            format!("\x1b[1;{modifier}{final_byte}").into_bytes()
        } else if application_cursor || matches!(key.code, KeyCode::F(_)) {
            format!("\x1bO{final_byte}").into_bytes()
        } else {
            format!("\x1b[{final_byte}").into_bytes()
        });
    }
    let tilde = match key.code {
        KeyCode::Insert => Some(2),
        KeyCode::Delete => Some(3),
        KeyCode::PageUp => Some(5),
        KeyCode::PageDown => Some(6),
        KeyCode::F(n @ 5..=12) => Some([15, 17, 18, 19, 20, 21, 23, 24][usize::from(n - 5)]),
        _ => None,
    };
    if let Some(code) = tilde {
        return Some(
            if modifier == 1 {
                format!("\x1b[{code}~")
            } else {
                format!("\x1b[{code};{modifier}~")
            }
            .into_bytes(),
        );
    }
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let mut bytes = match key.code {
        KeyCode::Char(c) if ctrl => {
            let lower = c.to_ascii_lowercase();
            match lower {
                'a'..='z' => vec![lower as u8 - b'a' + 1],
                '@' | ' ' | '2' => vec![0],
                '[' | '3' => vec![0x1b],
                '\\' | '4' => vec![0x1c],
                ']' | '5' => vec![0x1d],
                '^' | '6' => vec![0x1e],
                '_' | '-' | '7' => vec![0x1f],
                '?' | '8' => vec![0x7f],
                _ => c.to_string().into_bytes(),
            }
        }
        KeyCode::Char(c) => c.to_string().into_bytes(),
        KeyCode::Enter => vec![b'\r'],
        KeyCode::Tab => vec![b'\t'],
        KeyCode::BackTab => b"\x1b[Z".to_vec(),
        KeyCode::Backspace => vec![0x7f],
        KeyCode::Esc => vec![0x1b],
        _ => return None,
    };
    if alt {
        bytes.insert(0, 0x1b);
    }
    Some(bytes)
}

fn paste_bytes(value: &str, bracketed: bool) -> Vec<u8> {
    if bracketed {
        format!("\x1b[200~{value}\x1b[201~").into_bytes()
    } else {
        value.replace("\r\n", "\r").replace('\n', "\r").into_bytes()
    }
}

/// Render emulated cells, including styled blanks, without interpreting child escapes.
fn terminal_row(
    cells: &[crate::runtime::terminal::Cell],
    cursor: Option<usize>,
    width: usize,
) -> Line<'static> {
    use crate::runtime::terminal::Color;
    let color = |value| match value {
        Color::Default => ratatui::style::Color::Reset,
        Color::Indexed(index) => ratatui::style::Color::Indexed(index),
        Color::Rgb(r, g, b) => ratatui::style::Color::Rgb(r, g, b),
    };
    let mut spans = Vec::new();
    for (column, cell) in cells.iter().enumerate().take(width) {
        if cell.width == 0 {
            continue;
        }
        let mut style = Style::default()
            .fg(color(cell.foreground))
            .bg(color(cell.background));
        for (enabled, modifier) in [
            (cell.bold, Modifier::BOLD),
            (cell.italic, Modifier::ITALIC),
            (cell.underline, Modifier::UNDERLINED),
            (cell.inverse, Modifier::REVERSED),
        ] {
            if enabled {
                style = style.add_modifier(modifier);
            }
        }
        if cursor
            .is_some_and(|cursor| cursor >= column && cursor < column + usize::from(cell.width))
        {
            style = if cell.inverse {
                style.remove_modifier(Modifier::REVERSED)
            } else {
                style.add_modifier(Modifier::REVERSED)
            };
        }
        let contents = if cell.contents.is_empty() || column + usize::from(cell.width) > width {
            " ".to_owned()
        } else {
            cell.contents.clone()
        };
        spans.push(Span::styled(contents, style));
    }
    filled(spans, width, Style::default())
}

#[cfg(test)]
mod tests;
