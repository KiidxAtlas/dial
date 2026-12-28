//! The `/git [revision]` panel: a diff viewer with a minimap and four view modes, a sidebar of
//! staged, unstaged and untracked files with a commit composer, and a read-only view of one commit.
//! Staging, hunk edits, discards and commits run git in the project root.

mod help;
mod image;
mod lines;
mod load;
mod model;
mod ops;
mod render;
mod tree;
mod view;

use super::{
    DrawCtx, OverlayEvent,
    widgets::{pressed, typed_char},
};
use crate::{
    git_panel::{AiSummary, Generated, Repo, Watch},
    ui::{
        chrome::{self, Section},
        editor::Editor,
        keys::{Action, Keymap},
        text,
        theme::{Theme, Tok},
    },
};
use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use model::*;
use ratatui::{
    Frame,
    layout::Alignment,
    style::Modifier,
    text::{Line, Span},
    widgets::Paragraph,
};
use std::{
    cell::{Cell, RefCell},
    collections::HashSet,
    sync::mpsc::Receiver,
    time::Instant,
};
use tree::Entry;
/// Focused work areas share one repository snapshot and the existing bounded read workers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitTab {
    Status,
    Diff,
    Commit,
    Log,
}

impl GitTab {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "status" => Some(Self::Status),
            "diff" => Some(Self::Diff),
            "commit" => Some(Self::Commit),
            "log" => Some(Self::Log),
            _ => None,
        }
    }

    /// Only explicit two-word forms select tabs; single words remain revisions.
    pub fn from_args(args: &str) -> Option<Self> {
        args.strip_prefix("tab ").and_then(Self::parse)
    }
}

pub struct GitOverlay {
    repo: Repo,
    repo_job: Option<crate::git_panel::JobNotice>,
    show_repo_outcome: bool,
    commit: Option<Commit>,
    log_open: bool,
    recent: Result<Vec<(String, String)>, String>,
    log_cursor: usize,
    branch: Option<String>,
    /// Short sha and subject of HEAD.
    head: Option<(String, String)>,
    changes: Vec<Change>,
    cursor: usize,
    /// Folded sidebar directories, keyed by `tree::dir_key`.
    collapsed: HashSet<String>,
    shown: Option<Shown>,
    rows: Vec<Row>,
    cursor_row: usize,
    /// Hunk under the diff cursor (or the hunk shown in the hunk view).
    hunk: usize,
    diff_top: Cell<usize>,
    side_top: Cell<usize>,
    body_h: Cell<usize>,
    /// Image placements of the last compose, relative to the panel body. Rebuilt on every draw.
    placements: RefCell<Vec<crate::ui::images::Placement>>,
    hscroll: usize,
    focus: Focus,
    view: View,
    whitespace: view::Whitespace,
    wrap: bool,
    message: Editor,
    mutation: Option<Receiver<Result<(String, bool), String>>>,
    commit_draft: Option<String>,
    discard_patch: Option<String>,
    amend: bool,
    editing: bool,
    /// A discard waiting for a second press of `delete`.
    confirm: Option<Change>,
    status: Option<(String, bool, Instant)>,
    synced: Instant,
    /// Marked lines of the diff; see `lines`.
    line_sel: Option<lines::LineSel>,
    /// The `?` keyboard sheet replaces the panel body while set.
    help: bool,
    /// Working-tree fs watch; `None` for a pinned revision or when the watch failed.
    watch: Option<Watch>,
    /// Why the watch is unavailable; the panel then polls every `REFRESH`.
    watch_error: Option<String>,
    /// Inner panel size from the last draw, for mouse hit tests.
    area: Cell<(usize, usize)>,
    /// Result of a running commit-message generation, until it is applied.
    generating: Option<Receiver<Result<Generated, String>>>,
    /// Result of a running AI staging pass, until it is applied.
    ai_job: Option<Receiver<Result<AiSummary, String>>>,
    /// The instruction typed for AI staging (`A`); `None` when the prompt is closed.
    ai_prompt: Option<Editor>,
    /// At most one status and one diff read are active; newer requests replace pending work.
    reads: load::Reads,
    revision: Option<String>,
    loading: bool,
}

impl GitOverlay {
    pub fn select_tab(&mut self, tab: GitTab) {
        self.confirm = None;
        self.discard_patch = None;
        self.log_open = tab == GitTab::Log;
        self.editing = tab == GitTab::Commit && self.revision.is_none();
        self.focus = if tab == GitTab::Diff {
            Focus::Diff
        } else {
            Focus::Sidebar
        };
    }

    fn tab(&self) -> GitTab {
        if self.log_open {
            return GitTab::Log;
        }
        if self.editing {
            GitTab::Commit
        } else if self.focus == Focus::Diff {
            GitTab::Diff
        } else {
            GitTab::Status
        }
    }

    /// Opens the panel on the working tree, or on `revision` (read-only) when one is given.
    pub fn open(repo: Repo, revision: Option<&str>) -> Result<Self, String> {
        let mut overlay = Self {
            repo,
            repo_job: None,
            show_repo_outcome: false,
            commit: None,
            log_open: false,
            recent: Ok(Vec::new()),
            log_cursor: 0,
            branch: None,
            head: None,
            changes: Vec::new(),
            cursor: 0,
            collapsed: HashSet::new(),
            shown: None,
            rows: Vec::new(),
            cursor_row: 0,
            hunk: 0,
            diff_top: Cell::new(0),
            side_top: Cell::new(0),
            body_h: Cell::new(1),
            placements: RefCell::new(Vec::new()),
            hscroll: 0,
            focus: Focus::Sidebar,
            view: View::Inline,
            whitespace: view::Whitespace::Off,
            wrap: false,
            message: Editor::default(),
            mutation: None,
            commit_draft: None,
            discard_patch: None,
            amend: false,
            editing: false,
            confirm: None,
            status: None,
            synced: Instant::now(),
            line_sel: None,
            help: false,
            watch: None,
            watch_error: None,
            area: Cell::new((0, 0)),
            generating: None,
            ai_job: None,
            ai_prompt: None,
            reads: load::Reads::default(),
            revision: revision.map(str::to_owned),
            loading: true,
        };
        overlay.sync();
        overlay.flash("Loading repository…", false);
        Ok(overlay)
    }

    /// Refreshes when the fs watch reports a debounced change. Without a watch (it failed to
    /// start) the panel re-reads every `REFRESH` and keeps the fallback notice in the banner.
    pub fn tick(&mut self) {
        self.poll_jobs();
        self.poll_reads();
        let due = match self.watch.as_mut() {
            Some(watch) => watch.take_ready(Instant::now()),
            None => self.watch_error.is_some() && self.synced.elapsed() >= REFRESH,
        };
        if !due {
            return;
        }
        self.sync();
        if let Some(error) = self.watch_error.clone() {
            self.flash(Self::watch_notice(&error), true);
        }
    }

    fn watch_notice(error: &str) -> String {
        format!(
            "fs watch unavailable, polling every {}s: {error}",
            REFRESH.as_secs()
        )
    }

    /// Mouse input. Geometry comes from [`render::Columns`], the split `compose` draws with: the
    /// border takes row 0 and column 0, and compose's rows start at row 1 (the diff header).
    fn mouse(&mut self, event: MouseEvent) {
        let (width, _) = self.area.get();
        let (Some(x), Some(y)) = (
            usize::from(event.column).checked_sub(1),
            usize::from(event.row).checked_sub(1),
        ) else {
            return;
        };
        if y >= self.body_h.get() {
            return;
        }
        let cols = render::Columns::split(width);
        let in_sidebar = cols.side_w > 0 && x > cols.diff_w;
        let in_diff = x < cols.diff_w;
        match event.kind {
            MouseEventKind::ScrollUp if in_sidebar => self.select_file(-1),
            MouseEventKind::ScrollDown if in_sidebar => self.select_file(1),
            MouseEventKind::ScrollUp if in_diff => self.scroll_diff(-3),
            MouseEventKind::ScrollDown if in_diff => self.scroll_diff(3),
            MouseEventKind::Down(MouseButton::Left) if in_sidebar => self.focus = Focus::Sidebar,
            MouseEventKind::Down(MouseButton::Left) if in_diff => {
                self.focus = Focus::Diff;
                if cols.diff_w >= 40 && x + 2 >= cols.diff_w {
                    self.seek(y);
                } else {
                    self.cursor_to(self.diff_top.get() + y);
                }
            }
            _ => {}
        }
    }

    /// Wheel over the diff: moves the viewport, and the cursor when it would leave the view.
    fn scroll_diff(&mut self, delta: isize) {
        let body = self.body_h.get().max(1);
        let max_top = self.rows.len().saturating_sub(body) as isize;
        let top = (self.diff_top.get() as isize + delta).clamp(0, max_top) as usize;
        self.diff_top.set(top);
        let row = self.cursor_row.clamp(top, top + body - 1);
        if row != self.cursor_row {
            self.cursor_to(row);
        }
    }

    /// Minimap press on body row `y`: seeks proportionally through the diff.
    fn seek(&mut self, y: usize) {
        let body = self.body_h.get().max(1);
        self.cursor_to((2 * y + 1) * self.rows.len() / (2 * body));
    }

    pub fn handle(&mut self, event: &Event, keys: &Keymap) -> OverlayEvent {
        if matches!(event, Event::Paste(_) | Event::Mouse(_))
            || matches!(event, Event::Key(key) if pressed(key))
        {
            self.show_repo_outcome = false;
        }
        if self.loading || (self.revision.is_some() && self.commit.is_none()) {
            return match event {
                Event::Key(key)
                    if pressed(key)
                        && crate::ui::overlay::panel_keys::matches(
                            keys,
                            Action::SelectCancel,
                            key,
                        ) =>
                {
                    OverlayEvent::Close
                }
                _ => OverlayEvent::None,
            };
        }
        match event {
            Event::Paste(value) if self.editing => {
                self.message.insert(value);
                OverlayEvent::None
            }
            Event::Paste(value) if self.ai_prompt.is_some() => {
                self.ai_prompt
                    .as_mut()
                    .unwrap()
                    .insert(&text::one_line(value));
                OverlayEvent::None
            }
            // Auto-repeat from a held key must never act on a destructive shortcut: the first
            // press arms the discard confirmation and only a second deliberate press confirms it.
            Event::Key(key)
                if key.kind == KeyEventKind::Repeat
                    && !self.editing
                    && self.ai_prompt.is_none()
                    && (key.code == KeyCode::Delete || typed_char(key) == Some('x')) =>
            {
                OverlayEvent::None
            }
            Event::Key(key) if pressed(key) => self.key(key, keys),
            Event::Mouse(mouse) if !self.help => {
                self.confirm = None;
                self.discard_patch = None;
                self.mouse(*mouse);
                OverlayEvent::None
            }
            _ => OverlayEvent::None,
        }
    }

    pub fn draw(&mut self, frame: &mut Frame, ctx: &DrawCtx) {
        self.placements.borrow_mut().clear();
        let area = frame.area();
        if self.help {
            let block =
                chrome::panel_block_titled(ctx.theme, Section::Tools, "Git", "keyboard shortcuts");
            let inner = block.inner(area);
            frame.render_widget(block, area);
            frame.render_widget(
                Paragraph::new(help::lines(ctx.theme, usize::from(inner.width))),
                inner,
            );
            return;
        }
        let block = chrome::panel_block_titled(ctx.theme, Section::Tools, "Git", "")
            .title_top(self.title_tabs(ctx.theme).alignment(Alignment::Right));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        self.area
            .set((usize::from(inner.width), usize::from(inner.height)));
        if self.log_open {
            let lines = self.log_lines(inner.width, inner.height, ctx);
            frame.render_widget(Paragraph::new(lines), inner);
            return;
        }
        let lines = self.compose(inner.width, inner.height, ctx);
        frame.render_widget(Paragraph::new(lines), inner);
    }

    /// The title's right edge: the branch or commit, then the tab strip in the shared tab style.
    fn title_tabs(&self, theme: &Theme) -> Line<'static> {
        let place = match &self.commit {
            Some(commit) => format!("commit {}", commit.short),
            None => self.branch.clone().unwrap_or_else(|| "detached".to_owned()),
        };
        let tabs: &[GitTab] = if self.revision.is_some() {
            &[GitTab::Status, GitTab::Diff]
        } else {
            &[GitTab::Status, GitTab::Diff, GitTab::Commit, GitTab::Log]
        };
        let muted = theme.fg(Tok::Muted).add_modifier(Modifier::ITALIC);
        let mut spans = vec![Span::styled(format!("{} ", text::one_line(&place)), muted)];
        for tab in tabs {
            let label = match tab {
                GitTab::Status => "Status",
                GitTab::Diff => "Diff",
                GitTab::Commit => "Commit",
                GitTab::Log => "Log",
            };
            spans.push(Span::raw(" "));
            spans.push(Span::styled(
                label.to_owned(),
                chrome::tab_style(theme, *tab == self.tab()),
            ));
        }
        spans.push(Span::raw(" "));
        Line::from(spans)
    }

    /// Native image placements for the frame just drawn, in frame cell coordinates. Compose
    /// positions them relative to its own rows; the border and the one-cell inset add the offset.
    pub fn native_placements(&self) -> Vec<crate::ui::images::Placement> {
        self.placements
            .borrow()
            .iter()
            .map(|placement| crate::ui::images::Placement {
                x: placement.x + 1,
                y: placement.y + 1,
                image: placement.image.clone(),
            })
            .collect()
    }

    fn key(&mut self, key: &KeyEvent, keys: &Keymap) -> OverlayEvent {
        if self.help {
            if crate::ui::overlay::panel_keys::matches(keys, Action::SelectCancel, key)
                || typed_char(key) == Some('?')
            {
                self.help = false;
            }
            return OverlayEvent::None;
        }
        if self.ai_prompt.is_none()
            && (!self.editing || matches!(key.code, KeyCode::Tab | KeyCode::BackTab))
        {
            let previous = super::panel_keys::matches(keys, Action::TabPrev, key);
            if previous || super::panel_keys::matches(keys, Action::TabNext, key) {
                let tab = if self.revision.is_some() {
                    if self.focus == Focus::Sidebar {
                        GitTab::Diff
                    } else {
                        GitTab::Status
                    }
                } else {
                    let tabs = [GitTab::Status, GitTab::Diff, GitTab::Commit, GitTab::Log];
                    let index = tabs.iter().position(|tab| *tab == self.tab()).unwrap_or(0);
                    tabs[(index + if previous { 3 } else { 1 }) % tabs.len()]
                };
                self.select_tab(tab);
                return OverlayEvent::None;
            }
        }
        if self.editing {
            return self.edit_key(key, keys);
        }
        if self.ai_prompt.is_some() {
            return self.ai_prompt_key(key, keys);
        }
        if self.log_open {
            let count = self.recent.as_ref().map_or(0, Vec::len);
            if super::panel_keys::matches(keys, Action::SelectCancel, key) {
                return OverlayEvent::Close;
            }
            if keys.matches(Action::SelectUp, key) {
                self.log_cursor = self.log_cursor.saturating_sub(1);
            } else if keys.matches(Action::SelectDown, key) {
                self.log_cursor = (self.log_cursor + 1).min(count.saturating_sub(1));
            } else if keys.matches(Action::SelectPageUp, key) {
                let page = self.area.get().1.saturating_sub(1).max(1);
                self.log_cursor = self.log_cursor.saturating_sub(page);
            } else if keys.matches(Action::SelectPageDown, key) {
                let page = self.area.get().1.saturating_sub(1).max(1);
                self.log_cursor = (self.log_cursor + page).min(count.saturating_sub(1));
            } else if key.code == KeyCode::Home {
                self.log_cursor = 0;
            } else if key.code == KeyCode::End {
                self.log_cursor = count.saturating_sub(1);
            } else if super::panel_keys::matches(keys, Action::SelectConfirm, key)
                && let Ok(entries) = &self.recent
                && let Some((sha, _)) = entries.get(self.log_cursor)
            {
                return OverlayEvent::Action(format!("command:/git {sha}"));
            } else if typed_char(key) == Some('r') {
                self.sync();
            } else if typed_char(key) == Some('?') {
                self.help = true;
            }
            return OverlayEvent::None;
        }
        if typed_char(key) != Some('x') {
            self.discard_patch = None;
        }
        let pending = self.confirm.take();
        if key.code == KeyCode::Delete {
            self.discard_request(pending);
            return OverlayEvent::None;
        }
        let ch = typed_char(key);
        if self.focus == Focus::Diff
            && crate::ui::overlay::panel_keys::matches(keys, Action::SelectCancel, key)
            && self.clear_line_selection()
        {
            return OverlayEvent::None;
        }
        if crate::ui::overlay::panel_keys::matches(keys, Action::SelectCancel, key)
            || ch == Some('q')
        {
            return OverlayEvent::Close;
        }
        let direction = if keys.matches(Action::SelectUp, key) {
            Some((-1, false))
        } else if keys.matches(Action::SelectDown, key) {
            Some((1, false))
        } else if keys.matches(Action::SelectPageUp, key) {
            Some((-1, true))
        } else if keys.matches(Action::SelectPageDown, key) {
            Some((1, true))
        } else {
            None
        };
        if let Some((direction, page)) = direction {
            let delta = direction
                * if page {
                    self.body_h.get().saturating_sub(2).max(1) as isize
                } else {
                    1
                };
            match self.focus {
                Focus::Diff => self.move_cursor(delta),
                Focus::Sidebar => self.move_side(delta),
            }
            return OverlayEvent::None;
        }
        if keys.matches(Action::SelectConfirm, key) {
            match self.focus {
                Focus::Sidebar => self.side_enter(),
                Focus::Diff => self.jump_hunk(1),
            }
            return OverlayEvent::None;
        }
        if key.modifiers.contains(KeyModifiers::ALT) {
            match key.code {
                KeyCode::Up => self.jump_hunk(-1),
                KeyCode::Down => self.jump_hunk(1),
                _ => {}
            }
            return OverlayEvent::None;
        }
        match ch {
            Some('?') => self.help = true,
            Some(']') => self.select_file(1),
            Some('[') => self.select_file(-1),
            Some('v') => {
                let next = match self.view {
                    View::File => View::Split,
                    View::Split => View::Inline,
                    View::Inline => View::Hunk,
                    View::Hunk => View::File,
                };
                self.set_view(next);
            }
            Some('1') => self.set_view(View::File),
            Some('2') => self.set_view(View::Split),
            Some('3') => self.set_view(View::Inline),
            Some('4') => self.set_view(View::Hunk),
            Some('b') => {
                self.whitespace = self.whitespace.next();
                let label = self.whitespace.label();
                self.flash(label, false);
                self.load_shown();
            }
            Some('w') => {
                self.wrap = !self.wrap;
                self.hscroll = 0;
            }
            Some('r') => {
                self.sync();
                self.flash("Refreshed", false);
            }
            Some('c') if self.commit.is_none() => {
                self.editing = true;
                self.focus = Focus::Sidebar;
            }
            _ => match self.focus {
                Focus::Diff => self.diff_key(key, ch),
                Focus::Sidebar => self.sidebar_key(key, ch),
            },
        }
        OverlayEvent::None
    }

    fn edit_key(&mut self, key: &KeyEvent, keys: &Keymap) -> OverlayEvent {
        if crate::ui::overlay::panel_keys::matches(keys, Action::SelectCancel, key) {
            self.editing = false;
            return OverlayEvent::None;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            match key.code {
                KeyCode::Char('s') => {
                    self.commit();
                    return OverlayEvent::None;
                }
                KeyCode::Char('t') => {
                    self.amend = !self.amend;
                    return OverlayEvent::None;
                }
                KeyCode::Char('g') => {
                    self.generate_message();
                    return OverlayEvent::None;
                }
                _ => {}
            }
        }
        if key.code == KeyCode::Enter {
            self.message.insert("\n");
        } else {
            self.message.key_with(*key, keys);
        }
        OverlayEvent::None
    }

    fn ai_prompt_key(&mut self, key: &KeyEvent, keys: &Keymap) -> OverlayEvent {
        if crate::ui::overlay::panel_keys::matches(keys, Action::SelectCancel, key) {
            self.ai_prompt = None;
        } else if keys.matches(Action::SelectConfirm, key) {
            let instruction = self.ai_prompt.as_ref().unwrap().text.trim().to_owned();
            if instruction.is_empty() {
                self.flash("Describe what to stage", true);
            } else {
                self.start_ai_stage(instruction);
                if self.ai_job.is_some() {
                    self.ai_prompt = None;
                }
            }
        } else if let Some(prompt) = self.ai_prompt.as_mut() {
            prompt.key_with(*key, keys);
        }
        OverlayEvent::None
    }

    fn diff_key(&mut self, key: &KeyEvent, ch: Option<char>) {
        if self.line_key(key, ch) {
            return;
        }
        match (key.code, ch) {
            (KeyCode::Home, _) | (_, Some('g')) => self.cursor_to(0),
            (KeyCode::End, _) | (_, Some('G')) => self.cursor_to(usize::MAX),
            (KeyCode::Left, _) | (_, Some('h')) if !self.wrap => {
                self.hscroll = self.hscroll.saturating_sub(8);
            }
            (KeyCode::Right, _) | (_, Some('l')) if !self.wrap => self.hscroll += 8,
            (KeyCode::Char(' '), _) | (_, Some('s')) | (_, Some('u')) => self.stage_current(),
            (_, Some('x')) => self.discard_hunk(),
            _ => {}
        }
    }

    fn sidebar_key(&mut self, key: &KeyEvent, ch: Option<char>) {
        match (key.code, ch) {
            (KeyCode::Left, _) | (_, Some('h')) => self.side_left(),
            (KeyCode::Right, _) | (_, Some('l')) => self.side_right(),
            (KeyCode::Char(' '), _) => self.toggle_file(),
            (_, Some('S')) => self.stage_all(),
            (_, Some('U')) => self.unstage_all(),
            (_, Some('A')) => self.open_ai_prompt(),
            _ => {}
        }
    }

    fn selected(&self) -> Option<&Change> {
        match self.entries().get(self.cursor) {
            Some(Entry::File { index, .. }) => self.changes.get(*index),
            _ => None,
        }
    }

    fn flash(&mut self, message: impl Into<String>, error: bool) {
        let message: String = message.into();
        self.status = Some((text::one_line(&message), error, Instant::now()));
    }

    /// Request status off-thread. Repeated refreshes coalesce while a read is running.
    fn sync(&mut self) {
        self.confirm = None;
        self.discard_patch = None;
        self.line_sel = None;
        // No old diff may be applied once a newer status snapshot was requested.
        self.reads.generation = self.reads.generation.wrapping_add(1);
        self.reads.pending_diff = None;
        self.shown = None;
        self.rows.clear();
        self.synced = Instant::now();
        self.reads.status_pending = true;
        self.start_status();
    }

    fn set_view(&mut self, view: View) {
        self.view = view;
        self.load_shown();
    }

    fn hunk_rows(&self) -> impl Iterator<Item = usize> + '_ {
        self.rows
            .iter()
            .enumerate()
            .filter(|(_, row)| matches!(row.kind, RowKind::Hunk(_)))
            .map(|(index, _)| index)
    }

    fn load_shown(&mut self) {
        self.confirm = None;
        self.discard_patch = None;
        self.reads.generation = self.reads.generation.wrapping_add(1);
        self.reads.pending_diff = self.selected().cloned().map(|change| load::DiffRequest {
            repo: self.repo.clone(),
            change,
            revision: self.commit.as_ref().map(|commit| commit.sha.clone()),
            view: self.view,
            whitespace: self.whitespace,
            protocol: crate::ui::images::ImageProtocol::detect(),
            generation: self.reads.generation,
        });
        // A previous file's hunks must not remain actionable while the new diff loads.
        self.shown = None;
        self.rows.clear();
        if self.selected().is_none() {
            self.cursor_row = 0;
            self.line_sel = None;
        }
        self.start_diff();
    }

    fn rebuild_rows(&mut self) {
        let Some(shown) = self.shown.as_ref() else {
            self.rows.clear();
            self.cursor_row = 0;
            return;
        };
        self.hunk = self.hunk.min(shown.doc.hunks.len().saturating_sub(1));
        self.rows = match (&shown.binary, self.view) {
            (Some(binary), _) => view::binary_rows(binary),
            (None, View::File) => layout(
                shown.full.as_ref().unwrap_or(&shown.doc),
                View::Inline,
                None,
            ),
            (None, View::Inline) => layout(&shown.doc, View::Inline, None),
            (None, View::Split) => layout(&shown.doc, View::Split, None),
            (None, View::Hunk) => layout(&shown.doc, View::Inline, Some(self.hunk)),
        };
        self.cursor_row = self.cursor_row.min(self.rows.len().saturating_sub(1));
        self.sync_hunk();
    }

    fn sync_hunk(&mut self) {
        if let Some(hunk) = self.rows.get(self.cursor_row).and_then(|row| row.hunk) {
            self.hunk = hunk;
        }
    }

    fn move_cursor(&mut self, delta: isize) {
        let last = self.rows.len().saturating_sub(1) as isize;
        self.cursor_row = (self.cursor_row as isize + delta).clamp(0, last) as usize;
        self.sync_hunk();
    }

    fn cursor_to(&mut self, row: usize) {
        self.cursor_row = row.min(self.rows.len().saturating_sub(1));
        self.sync_hunk();
    }

    /// `alt+up/down` and `enter`: next or previous hunk, crossing into the neighbouring file.
    fn jump_hunk(&mut self, delta: isize) {
        if self.view == View::Hunk {
            let count = self.shown.as_ref().map_or(0, |s| s.doc.hunks.len()) as isize;
            let next = self.hunk as isize + delta;
            if (0..count).contains(&next) {
                self.hunk = next as usize;
                self.rebuild_rows();
                self.cursor_row = 0;
            } else {
                self.select_file(delta);
            }
            return;
        }
        let target = if delta > 0 {
            self.rows
                .iter()
                .enumerate()
                .skip(self.cursor_row + 1)
                .find(|(_, row)| matches!(row.kind, RowKind::Hunk(_)))
                .map(|(index, _)| index)
        } else {
            let end = self.cursor_row.min(self.rows.len());
            self.rows[..end]
                .iter()
                .rposition(|row| matches!(row.kind, RowKind::Hunk(_)))
        };
        match target {
            Some(row) => {
                self.cursor_row = row;
                self.sync_hunk();
            }
            None => self.select_file(delta),
        }
    }

    fn hunk_ops_allowed(&self) -> bool {
        self.whitespace.allows_patch()
            && self.shown.as_ref().is_some_and(|shown| {
                !shown.doc.head.iter().any(|line| {
                    line.starts_with("diff --cc") || line.starts_with("diff --combined")
                })
            })
    }
}

#[cfg(test)]
mod tests;
