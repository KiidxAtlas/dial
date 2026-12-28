//! The work panel: one compact open card above the composer. Its title row names the active view
//! (plan progress, or the approval mode) and the key that switches it. The plan view lists as many
//! steps as the card has rows for, always including the focused step, then the focused step's
//! recorded reason or finding. The card is as tall as its content, at most [`MAX_WIDTH`] columns
//! wide, and it yields to the focus summary of [`super::tasks::rows`] below [`MIN_WIDTH`] columns
//! or without the rows for it. Every value comes from the todo list and status the shell already
//! holds; the panel never changes task state.
use super::{
    Rows, chrome, tasks, text,
    theme::{Theme, Tok},
    tool_cards::frame::Frame,
};
use crate::agent::workflow::todo::{Status, Task, TodoList};
use ratatui::{
    style::Modifier,
    text::{Line, Span},
};

/// Narrower terminals keep the one-line summary.
pub const MIN_WIDTH: usize = 90;
/// Medium terminals retain a collapsed plan-only card.
pub const COLLAPSED_MIN_WIDTH: usize = 60;
/// The card never grows past this many columns, however wide the terminal is.
pub const MAX_WIDTH: usize = 100;
/// Smallest height worth a card: its title and a few steps.
pub const MIN_ROWS: usize = 4;
/// Recorded reason or finding lines shown under the steps.
const DETAIL_LINES: usize = 3;

/// The card's view.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Plan,
    /// The approval mode and sandbox. Pending approvals ask inline, never here.
    Mode,
}

impl Tab {
    pub const ALL: [Tab; 2] = [Tab::Plan, Tab::Mode];

    pub fn next(self) -> Tab {
        match self {
            Tab::Plan => Tab::Mode,
            Tab::Mode => Tab::Plan,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Tab::Plan => "plan",
            Tab::Mode => "mode",
        }
    }
}

/// Session facts the mode tab shows, and the key labels the panel advertises.
pub struct Facts<'a> {
    pub approval: &'a str,
    /// What that mode allows, in its engine owner's words; empty when unknown.
    pub approval_meaning: &'a str,
    pub sandbox: &'a str,
    /// Label of the key that switches tabs; empty when unbound.
    pub tab_key: &'a str,
    /// Label of the key that cycles the approval mode; empty when unbound.
    pub cycle_key: &'a str,
}

/// The panel rows, at most `max_rows`, each at most `min(width, MAX_WIDTH)` cells wide. Empty
/// when nothing is open or the space is too small, so the caller can fall back to the summary.
pub fn rows(
    todo: &TodoList,
    facts: &Facts<'_>,
    tab: Tab,
    width: usize,
    max_rows: usize,
    theme: &Theme,
    spinner: Option<&str>,
) -> Rows {
    if !todo.has_open() || width < COLLAPSED_MIN_WIDTH || max_rows < MIN_ROWS {
        return Vec::new();
    }
    let card_w = width.min(MAX_WIDTH);
    let content_w = card_w - 4;
    if width < MIN_WIDTH {
        let tasks = todo.tasks();
        let Some(focus) = focus_index(tasks) else {
            return Vec::new();
        };
        let body = tasks
            .iter()
            .skip(focus)
            .take(2)
            .map(|task| tasks::task_spans(task, "", theme, spinner, false))
            .collect();
        return card(theme, card_w, plan_title(todo, theme), None, body);
    }
    // Content-sized within the space the caller allows, less the title row.
    let mut body = detail(todo, facts, tab, content_w, max_rows - 1, theme, spinner);
    body.truncate(max_rows - 1);
    let title = match tab {
        Tab::Plan => plan_title(todo, theme),
        Tab::Mode => vec![title_span("Mode", theme)],
    };
    let hint = format!("{} {}", facts.tab_key, tab.next().label());
    card(
        theme,
        card_w,
        title,
        (!facts.tab_key.is_empty()).then_some(hint),
        body,
    )
}

/// The live plan uses the same compact progress language as the transcript cards.
fn plan_title(todo: &TodoList, theme: &Theme) -> Vec<Span<'static>> {
    let (closed, total) = todo.progress();
    let (full, empty) = tasks::progress_bar(closed, total, theme);
    vec![
        title_span("Plan", theme),
        Span::raw("  "),
        Span::styled(full, theme.fg(Tok::Success)),
        Span::styled(empty, theme.fg(Tok::Dim)),
        Span::styled(format!(" {closed}/{total} done"), theme.fg(Tok::Muted)),
    ]
}

fn title_span(title: &'static str, theme: &Theme) -> Span<'static> {
    Span::styled(title, theme.fg(Tok::Text).add_modifier(Modifier::BOLD))
}

/// The step the panel follows: in progress, else blocked, else the next pending one.
fn focus_index(tasks: &[Task]) -> Option<usize> {
    [Status::InProgress, Status::Blocked, Status::Pending]
        .into_iter()
        .find_map(|status| tasks.iter().position(|t| t.status == status))
}

/// The tab's rows, at most `avail` of them. The plan tab shows the focused step inside the
/// window and gives reason lines the rows left over, so the focus is never clipped.
fn detail(
    todo: &TodoList,
    facts: &Facts<'_>,
    tab: Tab,
    width: usize,
    avail: usize,
    theme: &Theme,
    spinner: Option<&str>,
) -> Vec<Vec<Span<'static>>> {
    let line = |content: String, tok: Tok| vec![Span::styled(content, theme.fg(tok))];
    match tab {
        Tab::Plan => {
            let tasks = todo.tasks();
            let Some(focus) = focus_index(tasks) else {
                return vec![line("nothing in progress".into(), Tok::Muted)];
            };
            let mut reasons = Vec::new();
            for entry in tasks::recorded(&tasks[focus]) {
                for part in entry.lines() {
                    reasons.extend(text::wrap_words(part, width.max(8)));
                }
            }
            // Reasons yield rows to the step window; one row always remains for the focus.
            let reason_rows = reasons.len().min(DETAIL_LINES).min(avail.saturating_sub(1));
            let window = (avail - reason_rows).min(tasks.len());
            // Keep the step before the focus in view when there is room for two steps.
            let lead = usize::from(window >= 2);
            let start = focus.saturating_sub(lead).min(tasks.len() - window);
            let mut out: Vec<Vec<Span<'static>>> = tasks
                .iter()
                .skip(start)
                .take(window)
                .map(|task| tasks::task_spans(task, "", theme, spinner, false))
                .collect();
            out.extend(
                reasons
                    .into_iter()
                    .take(reason_rows)
                    .map(|reason| line(reason, Tok::Text)),
            );
            out
        }
        Tab::Mode => {
            let mode = text::one_line(facts.approval.trim());
            if mode.is_empty() {
                return vec![line("approval mode unknown".into(), Tok::Muted)];
            }
            let mut chip = chrome::approval_spans(theme, &mode);
            if let Some(name) = chip.last_mut() {
                name.style = name.style.add_modifier(Modifier::BOLD);
            }
            let mut out = vec![chip];
            let meaning = text::one_line(facts.approval_meaning.trim());
            if !meaning.is_empty() {
                out.push(line(meaning, Tok::Muted));
            }
            let sandbox = text::one_line(facts.sandbox.trim());
            if !sandbox.is_empty() {
                out.push(line(format!("sandbox {sandbox}"), Tok::Muted));
            }
            if !facts.cycle_key.is_empty() {
                out.push(line(
                    format!("{} cycles ask, write and read-only", facts.cycle_key),
                    Tok::Muted,
                ));
            }
            out
        }
    }
}

/// An open card `width` cells wide with an optional key hint at the title's right edge.
fn card(
    theme: &Theme,
    width: usize,
    title: Vec<Span<'static>>,
    hint: Option<String>,
    body: Vec<Vec<Span<'static>>>,
) -> Rows {
    let mut frame = Frame::new(title, theme.fg(Tok::Border));
    frame
        .sections
        .push((None, body.into_iter().map(Line::from).collect()));
    frame
        .foot
        .extend(hint.map(|hint| Span::styled(hint, theme.fg(Tok::Dim))));
    frame.rows(theme, width)
}

#[cfg(test)]
mod tests;
