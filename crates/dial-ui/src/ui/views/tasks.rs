//! Work is presented in two layers: a small live focus summary and a searchable full plan.
//! The plan inspector exposes recorded reasons, findings and evidence without changing task state.
use super::text;
use super::theme::{Sym, Theme, Tok};
use super::transcript::fitted;
use super::{Rows, chrome};
use crate::agent::workflow::todo::{Status, Task, TodoList};
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};

/// Even a two-row budget can show the current step and how to inspect the plan.
const MIN_ROWS: usize = 2;

/// A focused live summary: current step, blockers, then the next step. Closed work belongs in the
/// inspector, not in the scarce space beside an actively edited draft.
pub fn rows(
    todo: &TodoList,
    width: usize,
    theme: &Theme,
    spinner: Option<&str>,
    max_rows: usize,
) -> Rows {
    if !todo.has_open() || width < 12 || max_rows < MIN_ROWS {
        return Vec::new();
    }
    let fit = |spans| fitted(spans, width, theme);
    let mut out = vec![fit(header(todo, theme))];
    let tasks = todo.tasks();
    let focus = tasks.iter().find(|t| t.status == Status::InProgress);
    let blocked = tasks.iter().filter(|t| t.status == Status::Blocked);
    let next = tasks.iter().find(|t| t.status == Status::Pending);
    for (label, task) in focus
        .map(|task| ("Now", task))
        .into_iter()
        .chain(blocked.map(|task| ("Blocked", task)))
        .chain(next.map(|task| ("Next", task)))
        .take(max_rows.saturating_sub(1).min(3))
    {
        let mut spans = vec![Span::styled(format!("  {label}: "), theme.fg(Tok::Muted))];
        spans.extend(task_spans(task, "", theme, spinner, false));
        out.push(fit(spans));
    }
    out
}

fn status_label(status: Status) -> &'static str {
    match status {
        Status::Pending => "Waiting",
        Status::InProgress => "Running",
        Status::Completed => "Done",
        Status::Abandoned => "Dropped",
        Status::Blocked => "Blocked",
    }
}

/// Recorded detail, not a fresh verification claim. Keep the full reason and evidence available
/// even when the compact summary and the picker's preview must truncate them.
pub fn step_detail(task: &Task) -> String {
    let mut lines = vec![
        task.content.clone(),
        format!("Status: {}", status_label(task.status)),
    ];
    lines.extend(recorded(task));
    lines.join("\n\n")
}

/// Reason, finding, phase and evidence: what a step records beyond its text and status. The
/// step-specific facts lead, so a plan row shows why a step is blocked before its (often
/// shared) phase.
pub(in crate::ui) fn recorded(task: &Task) -> Vec<String> {
    let mut lines = Vec::new();
    if let Some(reason) = &task.note {
        lines.push(format!("Reason: {reason}"));
    }
    if let Some(finding) = &task.finding {
        lines.push(format!(
            "Agent finding (observation, not verified): {finding}"
        ));
    }
    if let Some(phase) = &task.phase {
        lines.push(format!("Phase: {phase}"));
    }
    if task.investigation {
        lines.push("Investigation: a question to resolve before implementation".into());
    }
    if task.evidence.is_empty() {
        if task.status == Status::Completed {
            lines.push("Unverified: no evidence recorded for this completed step".into());
        }
    } else {
        lines.push(format!(
            "Evidence references (agent observations, not verified):\n{}",
            task.evidence.join("\n")
        ));
    }
    lines
}

/// `4 steps, 1 done, 1 blocked`: the plan's shape for the picker header. Commas rather than a
/// glyph separator, so the copy is the same under every glyph preset.
fn plan_summary(todo: &TodoList) -> String {
    let count = |status: Status| todo.tasks().iter().filter(|t| t.status == status).count();
    let total = todo.tasks().len();
    let mut parts = vec![format!(
        "{total} {}",
        if total == 1 { "step" } else { "steps" }
    )];
    for (status, word) in [
        (Status::Completed, "done"),
        (Status::Blocked, "blocked"),
        (Status::Abandoned, "dropped"),
    ] {
        let n = count(status);
        if n > 0 {
            parts.push(format!("{n} {word}"));
        }
    }
    parts.join(", ")
}

/// Stable task numbers survive priority ordering and filtering. Selecting a row opens details;
/// browsing never starts, completes, unblocks or otherwise mutates the agent's plan.
pub fn plan_picker(todo: &TodoList) -> Option<super::overlay::palette::ChoiceSpec> {
    use super::overlay::palette::{ChoiceItem, ChoiceSpec};
    if todo.is_empty() {
        return None;
    }
    let mut ordered: Vec<_> = todo.tasks().iter().enumerate().collect();
    ordered.sort_by_key(|(index, task)| {
        let priority = match task.status {
            Status::InProgress => 0,
            Status::Blocked => 1,
            Status::Pending => 2,
            Status::Completed | Status::Abandoned => 3,
        };
        (priority, *index)
    });
    Some(ChoiceSpec {
        title: "Work plan".into(),
        command: "todo".into(),
        verb: "show",
        remove: None,
        prompt: "Filter steps:".into(),
        summary: plan_summary(todo),
        empty_message: String::new(),
        fixed: &[],
        // Each label already names its status, so the working step needs no extra tag.
        current_tag: Some(String::new()),
        items: ordered
            .into_iter()
            .map(|(index, task)| ChoiceItem {
                value: (index + 1).to_string(),
                label: format!(
                    "{}. {}: {}",
                    index + 1,
                    status_label(task.status),
                    text::one_line(&task.content)
                ),
                // The label carries the text and status; the detail adds what was recorded.
                detail: [task.content.clone()]
                    .into_iter()
                    .chain(recorded(task))
                    .collect::<Vec<_>>()
                    .join("\n\n"),
                current: task.status == Status::InProgress,
            })
            .collect(),
    })
}

fn header(todo: &TodoList, theme: &Theme) -> Vec<Span<'static>> {
    let (closed, total) = todo.progress();
    let blocked = todo
        .tasks()
        .iter()
        .filter(|t| t.status == Status::Blocked)
        .count();
    let mut counts = format!("  {closed}/{total} done");
    if blocked > 0 {
        counts.push_str(&format!(" {} {blocked} blocked", theme.sym(Sym::Dot)));
    }
    counts.push_str(&format!(" {} /todo inspect plan", theme.sym(Sym::Dot)));
    vec![
        chrome::label(theme, "tasks"),
        Span::styled(counts, theme.fg(Tok::Dim)),
    ]
}

/// One task row. `changed` marks a row the latest todo call moved; closed steps are struck through.
pub(in crate::ui) fn task_spans(
    task: &Task,
    indent: &str,
    theme: &Theme,
    spinner: Option<&str>,
    changed: bool,
) -> Vec<Span<'static>> {
    let ascii = theme.ascii();
    let glyph = |sym: Sym, marker: &str| {
        if ascii {
            marker.to_owned()
        } else {
            theme.sym(sym).to_owned()
        }
    };
    let struck = |tok: Tok| theme.fg(tok).add_modifier(Modifier::CROSSED_OUT);
    let (glyph, glyph_style, text_style) = match task.status {
        Status::Completed => (
            glyph(Sym::Check, "[x]"),
            theme.fg(Tok::Success),
            struck(if changed { Tok::Success } else { Tok::Dim }),
        ),
        Status::Abandoned => (
            glyph(Sym::Cross2, "[-]"),
            theme.fg(Tok::Dim),
            struck(Tok::Dim),
        ),
        // Blocked uses the shared blocked state mark, so a stuck step reads the same as a
        // blocked worker or tool.
        Status::Blocked => {
            let mark = super::chrome::StateMark::Blocked;
            (
                glyph(mark.sym(), "[!]"),
                theme.fg(mark.tok()),
                theme.fg(mark.tok()),
            )
        }
        Status::Pending => (
            glyph(Sym::RadioOff, "[ ]"),
            theme.fg(Tok::Muted),
            theme.fg(Tok::Text),
        ),
        Status::InProgress => {
            let glyph = match (spinner, ascii) {
                (_, true) => "[~]".to_owned(),
                (Some(frame), false) => frame.to_owned(),
                (None, false) => theme.sym(Sym::Working).to_owned(),
            };
            // The active step carries the running accent; warning stays for blocked steps.
            (
                glyph,
                theme.fg(super::chrome::StateMark::Running.tok()),
                theme.fg(Tok::Text).add_modifier(Modifier::BOLD),
            )
        }
    };
    let emphasis = |style: ratatui::style::Style| {
        if changed {
            style.add_modifier(Modifier::BOLD)
        } else {
            style
        }
    };
    let mut spans = vec![
        Span::raw(indent.to_owned()),
        Span::styled(glyph, emphasis(glyph_style)),
        Span::raw(" "),
        Span::styled(text::one_line(&task.content), emphasis(text_style)),
    ];
    if let (Some(note), Status::Blocked | Status::Abandoned) = (&task.note, task.status) {
        spans.push(Span::styled(
            format!(" {} {}", theme.sym(Sym::Dot), text::one_line(note)),
            theme.fg(Tok::Dim),
        ));
    }
    spans
}

/// Cells in the plan's progress bar, shared by the work panel and the transcript's plan card.
const PROGRESS_CELLS: usize = 8;

/// The plan's progress bar as its filled and empty cells: `closed` of `total` steps, rounded up so
/// any closed step shows. `▰▱`, or `#-` under ASCII.
pub(in crate::ui) fn progress_bar(closed: usize, total: usize, theme: &Theme) -> (String, String) {
    let filled = (closed * PROGRESS_CELLS)
        .div_ceil(total.max(1))
        .min(PROGRESS_CELLS);
    let (full, empty) = if theme.ascii() {
        ("#", "-")
    } else {
        ("▰", "▱")
    };
    (full.repeat(filled), empty.repeat(PROGRESS_CELLS - filled))
}

/// Lists longer than this collapse to the rows around what changed (Ctrl-O shows them all).
const CARD_COLLAPSE_OVER: usize = 12;

/// A todo update in the transcript: the list after the call, rows the call changed emphasized and
/// closed steps struck through, so every update shows what moved instead of a one-line count.
pub fn card_rows(tasks: &[(Task, bool)], width: usize, theme: &Theme, expanded: bool) -> Rows {
    let keep: Vec<bool> = if expanded || tasks.len() <= CARD_COLLAPSE_OVER {
        vec![true; tasks.len()]
    } else {
        let focus: Vec<usize> = tasks
            .iter()
            .enumerate()
            .filter(|(_, (t, changed))| *changed || t.status == Status::InProgress)
            .map(|(i, _)| i)
            .collect();
        (0..tasks.len())
            .map(|i| {
                if focus.is_empty() {
                    i < CARD_COLLAPSE_OVER
                } else {
                    focus.iter().any(|f| i.abs_diff(*f) <= 1)
                }
            })
            .collect()
    };
    let mark = theme.sym(Sym::Ellipsis).to_owned();
    let fit = |spans: Vec<Span<'static>>| fitted(spans, width, theme);
    let more = |n: usize| {
        fit(vec![Span::styled(
            format!("    {mark} {n} more"),
            theme.fg(Tok::Dim),
        )])
    };
    let phased = tasks.iter().any(|(t, _)| t.phase.is_some());
    let (mut out, mut hidden, mut phase): (Rows, usize, Option<&str>) = (Vec::new(), 0, None);
    for ((task, changed), keep) in tasks.iter().zip(keep) {
        if !keep {
            hidden += 1;
            continue;
        }
        if hidden > 0 {
            out.push(more(hidden));
            hidden = 0;
        }
        if phased && (out.is_empty() || task.phase.as_deref() != phase) {
            phase = task.phase.as_deref();
            out.push(fit(vec![
                Span::raw("  "),
                chrome::label(theme, phase.unwrap_or("Other")),
            ]));
        }
        let spans = task_spans(
            task,
            if phased { "    " } else { "  " },
            theme,
            None,
            *changed,
        );
        if expanded {
            // Ctrl-O reveals the entire reason, wrapping rather than silently clipping.
            out.extend(text::wrap(vec![Line::from(spans)], width.max(1)));
        } else {
            out.push(fit(spans));
        }
    }
    if hidden > 0 {
        out.push(more(hidden));
    }
    out
}

/// The new list with each task flagged when the call changed it: a status or note change, a new
/// task, or one that replaced another. Matching is by content, so archiving closed tasks does not
/// flag every shifted row. A first plan flags nothing.
pub fn changes(old: &TodoList, new: &TodoList) -> Vec<(Task, bool)> {
    new.tasks()
        .iter()
        .map(|task| {
            let changed = match old.tasks().iter().find(|t| t.content == task.content) {
                Some(before) => before.status != task.status || before.note != task.note,
                None => !old.is_empty(),
            };
            (task.clone(), changed)
        })
        .collect()
}

/// Deliverables with their controller-current check status, plus worker acceptance, as plain text
/// for `/todo progress`. Every value comes from `Agent::progress_view`; nothing is inferred here.
/// `None` means the agent is busy and its state is not readable, so the view says so instead of
/// showing an earlier snapshot as current.
pub fn progress_text(progress: Option<&serde_json::Value>) -> String {
    let Some(progress) = progress else {
        return "Deliverables and workers: unavailable while a turn is running. Use /todo progress when idle.".into();
    };
    let reconciliation = &progress["reconciliation"];
    let mut out = Vec::new();
    match reconciliation["deliverables"].as_array() {
        None => out.push("Deliverables: unavailable".to_owned()),
        Some(items) if items.is_empty() => out.push("Deliverables: none recorded".to_owned()),
        Some(items) => {
            out.push("Deliverables (model claims; evidence is shown separately):".to_owned());
            for item in items {
                out.extend(deliverable_lines(item));
            }
        }
    }
    if let Some(more) = reconciliation["omitted_deliverables"]
        .as_u64()
        .filter(|more| *more > 0)
    {
        out.push(format!("  … {more} more not shown"));
    }
    out.push("Undeclared requirements: unassessed (not independently verified)".to_owned());
    out.push(String::new());
    out.extend(worker_lines(&progress["jobs"]));
    out.join("\n")
}

/// One deliverable: its claim, controller-current check statuses for explicit `check:` refs, the
/// acceptance contract verdict, and the references that remain unverified.
fn deliverable_lines(item: &serde_json::Value) -> Vec<String> {
    let text =
        |value: &serde_json::Value, fallback: &str| value.as_str().unwrap_or(fallback).to_owned();
    let mut lines = vec![format!(
        "  {}: {}",
        text(&item["id"], "<unnamed>"),
        text(&item["description"], "")
    )];
    lines.push(format!(
        "    claimed {} · evidence {} · acceptance {} · owner unknown (not recorded)",
        text(&item["claimed_status"], "unknown"),
        text(&item["evidence_status"], "unknown"),
        text(&item["acceptance"]["status"], "unassessed"),
    ));
    match item["checks"]
        .as_array()
        .filter(|checks| !checks.is_empty())
    {
        None => lines.push("    checks: none linked by check: references".to_owned()),
        Some(checks) => {
            for check in checks {
                lines.push(format!(
                    "    check {}: {}",
                    text(&check["name"], "?"),
                    text(&check["status"], "unknown")
                ));
            }
        }
    }
    let refs: Vec<String> = item["unverified_refs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|reference| reference.as_str().map(str::to_owned))
        .collect();
    if !refs.is_empty() {
        lines.push(format!(
            "    unverified refs (not checked): {}",
            refs.join("; ")
        ));
    }
    lines
}

/// Worker status from the existing work view. Acceptance is the controller's receipt; the
/// configured check owner is named but never presented as having run the checks.
fn worker_lines(jobs: &serde_json::Value) -> Vec<String> {
    let Some(jobs) = jobs.as_array() else {
        return vec!["Workers: status unavailable".to_owned()];
    };
    if jobs.is_empty() {
        return vec!["Workers: none".to_owned()];
    }
    let mut lines = vec!["Workers:".to_owned()];
    for job in jobs {
        let id = job["id"].as_str().or(job["name"].as_str()).unwrap_or("?");
        let status = job["status"].as_str().unwrap_or("unknown");
        let acceptance = job["acceptance"]["state"].as_str().unwrap_or("none");
        let mut line = format!("  {id} {status}: acceptance {acceptance}");
        if let Some(reason) = job["acceptance"]["reason"]
            .as_str()
            .filter(|r| !r.is_empty())
        {
            line.push_str(&format!(" ({reason})"));
        }
        if let Some(owner) = job["candidate"]["check_owner"].as_str() {
            line.push_str(&format!(" · configured check owner: {owner}"));
        }
        lines.push(line);
    }
    lines
}

#[cfg(test)]
mod tests;
