//! The live landing composition. The input stays near the window's midpoint; artwork yields
//! before actions or safety context when the terminal is short. Below the input, the context
//! is plain text on the input's own measure: warnings, then the recent sessions or starters under
//! a quiet heading, then first-run steps. The input is the only box on the screen. Scrollback uses
//! the banner API.
use super::*;
use crate::ui::composer::ComposerView;

/// Narrowest content width that draws a list under its own heading row.
const LIST_MIN: usize = 24;

/// A readable measure, with breathing room on either side of the launch composer. Even a tiny
/// terminal keeps a one-cell margin, so the input card never sits flush against the window edge.
pub fn content_width(width: u16) -> u16 {
    width
        .saturating_sub(if width >= 68 {
            16
        } else if width >= 44 {
            8
        } else if width >= 24 {
            2
        } else {
            0
        })
        .min(56)
}

/// The measure of the launch screen's command menu: wider than the input, so a command's
/// description reads whole, yet still a column rather than the full terminal width.
pub fn menu_width(width: u16) -> u16 {
    width
        .saturating_sub(if width >= 24 { 4 } else { 0 })
        .min(100)
        .max(content_width(width))
}

fn centered(spans: Vec<Span<'static>>, width: usize, theme: &Theme) -> Line<'static> {
    let spans = truncate_spans(spans, width, theme.sym(Sym::Ellipsis));
    let used: usize = text::spans_width(&spans);
    let mut out = vec![Span::raw(" ".repeat(width.saturating_sub(used) / 2))];
    out.extend(spans);
    Line::from(out)
}

/// A heading with an optional hint at its right edge, then its rows, all on the input's text column.
/// `None` when the width cannot hold one.
fn list(
    theme: &Theme,
    head: Vec<Span<'static>>,
    body: Vec<Vec<Span<'static>>>,
    hint: Option<Vec<Span<'static>>>,
    width: usize,
) -> Option<Rows> {
    if width < LIST_MIN {
        return None;
    }
    let mark = theme.sym(Sym::Ellipsis);
    let row = |spans: Vec<Span<'static>>| {
        let mut out = vec![Span::raw("  ")];
        out.extend(truncate_spans(spans, width - 4, mark));
        Line::from(out)
    };
    let mut head = head;
    if let Some(hint) = hint.map(trim_lead) {
        let used = text::spans_width(&head) + text::spans_width(&hint);
        if used + 2 <= width - 4 {
            head.push(Span::raw(" ".repeat(width - 4 - used)));
            head.extend(hint);
        }
    }
    let mut rows = vec![row(head)];
    rows.extend(body.into_iter().map(trim_lead).map(row));
    Some(rows)
}

/// Spans without the blank padding spans that lead them (the list brings its own margin).
fn trim_lead(spans: Vec<Span<'static>>) -> Vec<Span<'static>> {
    spans
        .into_iter()
        .skip_while(|s| s.content.trim().is_empty())
        .collect()
}

/// `v0.4.2 · Your coding agent, wired into this project.`, typed in while the mark powers up.
/// The row keeps its full width at every frame, so the centered text never shifts.
fn tagline(info: &WelcomeInfo, theme: &Theme, sweep: f32) -> Vec<Span<'static>> {
    let version = text::one_line(info.version.trim());
    let mut parts: Vec<(String, Style)> = Vec::new();
    if !version.is_empty() {
        let version = if version.starts_with(|c: char| c.is_ascii_digit()) {
            format!("v{version}")
        } else {
            version
        };
        parts.push((version, theme.fg(Tok::Dim)));
        parts.push((theme.dot_sep(), theme.fg(Tok::Dim)));
    }
    parts.push((TAGLINE.to_owned(), theme.fg(Tok::Muted)));
    let total: usize = parts.iter().map(|(s, _)| s.chars().count()).sum();
    let mut visible = if (0.0..1.0).contains(&sweep) {
        ((sweep * 1.6).min(1.0) * total as f32).round() as usize
    } else {
        total
    };
    let mut spans = Vec::new();
    for (part, style) in parts {
        let n = part.chars().count();
        let shown: String = part.chars().take(visible).collect();
        let hidden = n.saturating_sub(visible);
        visible = visible.saturating_sub(n);
        if !shown.is_empty() {
            spans.push(Span::styled(shown, style));
        }
        if hidden > 0 {
            spans.push(Span::raw(" ".repeat(hidden)));
        }
    }
    spans
}

fn hero(info: &WelcomeInfo, width: usize, budget: usize, theme: &Theme, view: &View) -> Rows {
    if budget < 2 {
        return Vec::new();
    }
    let (sweep, idle) = (view.sweep, view.idle);
    let art = if theme.ascii() {
        None
    } else if info.recent.len() < MAX_RECENT && budget > mark::LOCKUP.1 && width >= mark::LOCKUP.0 {
        // The full mark greets the first few conversations; after that the small one is enough.
        Some(mark::lockup(theme, sweep, idle))
    } else if budget > mark::WORDMARK.1 && width >= mark::WORDMARK.0 {
        Some(mark::wordmark(theme, sweep, idle))
    } else {
        None
    };
    let has_art = art.is_some();
    let mut rows: Rows = match art {
        Some(art) => art
            .into_iter()
            .map(|spans| centered(spans, width, theme))
            .collect(),
        None => vec![centered(
            vec![Span::styled(
                "d i a l",
                theme.fg(Tok::Text).add_modifier(Modifier::BOLD),
            )],
            width,
            theme,
        )],
    };
    // The tagline sits under the mark when the window can spare the row and its whole width, with
    // a blank row of air between solid pixel art and text when there is room for that too.
    let line = tagline(info, theme, sweep);
    let line_w: usize = text::spans_width(&line);
    if budget >= rows.len() + 2 && line_w <= width {
        if has_art && budget >= rows.len() + 3 {
            rows.push(Line::default());
        }
        rows.push(centered(line, width, theme));
    }
    rows.push(Line::default());
    rows
}

/// Assemble the actual launch viewport, including input cursor translation. Callers render the
/// composer at [`content_width`] first. Auxiliary work rows keep their full terminal width.
/// The first `view.wide_lead` composer rows (a command menu drawn at [`menu_width`]) are centered
/// at that wider measure, so command descriptions are not cut to the narrow input.
pub fn frame(
    info: &WelcomeInfo,
    width: u16,
    height: u16,
    theme: &Theme,
    view: View,
    composer: ComposerView,
    auxiliary: Rows,
) -> ComposerView {
    let width = width as usize;
    let height = height as usize;
    let inner = content_width(width as u16) as usize;
    let inset = (width - inner) / 2;
    let remaining = height.saturating_sub(composer.rows.len() + auxiliary.len());
    // Safety context is reserved first; recent sessions use only spare space below it.
    let mut notices = Vec::new();
    if info.doctor_issues > 0 {
        notices.push(vec![Span::styled(
            format!("{} issues · /doctor", info.doctor_issues),
            theme.fg(Tok::Warning),
        )]);
    }
    let mut notice = |message: &str| {
        let room = inner.saturating_sub(4).max(1); // The input's own margins.
        notices.extend(
            text::wrap_words(message, room)
                .into_iter()
                .map(|row| vec![Span::styled(row, theme.fg(Tok::Warning))]),
        );
    };
    if info.model.trim().is_empty() {
        notice(&format!(
            "no model selected  {}",
            text::one_line(&info.setup_hint)
        ));
    }
    if let Some(warning) = safety_notice(&info.approval, &info.sandbox) {
        notice(&warning);
    }
    let place = place(info, theme, inner);
    let reserve =
        (usize::from(!place.is_empty()) + notices.len() + 2 + usize::from(view.selected.is_some()))
            .min(remaining);
    let above = (height / 2)
        .saturating_sub(composer.cursor.0 as usize)
        .min(remaining.saturating_sub(reserve));
    let hero = hero(info, inner, above, theme, &view);
    let mut rows = vec![Line::default(); above.saturating_sub(hero.len())];
    let indent = |mut line: Line<'static>| {
        line.spans.insert(0, Span::raw(" ".repeat(inset)));
        line
    };
    rows.extend(hero.into_iter().map(&indent));
    let cursor = (
        rows.len() as u16 + composer.cursor.0,
        inset as u16 + composer.cursor.1,
    );
    let wide_inset = (width - menu_width(width as u16) as usize) / 2;
    for (i, line) in composer.rows.into_iter().enumerate() {
        if i < view.wide_lead {
            let mut line = line;
            line.spans.insert(0, Span::raw(" ".repeat(wide_inset)));
            rows.push(line);
        } else {
            rows.push(indent(line));
        }
    }

    let budget = height.saturating_sub(rows.len() + auxiliary.len());
    let mut context = Vec::new();
    let place_rows = place.len();
    context.extend(place.into_iter().take(budget));
    if place_rows < 2 && budget > context.len() {
        context.push(Line::default());
    }

    // Warnings: the warning mark leads the first row.
    let left = budget.saturating_sub(context.len());
    let warned = !notices.is_empty();
    if let Some(first) = notices.first_mut() {
        let mark = format!("{} ", theme.sym(Sym::Warn));
        first.insert(0, Span::styled(mark, theme.fg(Tok::Warning)));
    }
    context.extend(
        notices
            .into_iter()
            .take(left)
            .map(|spans| centered(spans, inner, theme)),
    );

    // The key hint stays whenever there is a row for it, so the way to send never disappears
    // behind a list. `↓ browse` is offered only while the list is not already on screen.
    let mut limit = budget.saturating_sub(context.len());
    // At rest, a first visit to the project shows its starters, as long as the first-run steps
    // do not need the room and the list (its heading and rows, with a blank row above) fits whole.
    let starters = info.recent.is_empty()
        && !info.tour
        && view.selected.is_none()
        && limit >= STARTERS.len() + 3 + usize::from(warned);
    let wants_list = view.selected.is_some() || (!info.recent.is_empty() && limit >= 4) || starters;
    if view.selected.is_none() && limit > 0 {
        let browse = if items(info) > 0 && !wants_list {
            let what = if info.recent.is_empty() {
                "suggestions"
            } else {
                "recent"
            };
            format!("  {} {what}", if theme.ascii() { "Down" } else { "↓" })
        } else {
            String::new()
        };
        let send = if info.submit_key.is_empty() {
            String::new()
        } else {
            format!("{} send  ", text::one_line(&info.submit_key))
        };
        let base = format!("{send}/ commands{browse}");
        // How Dial will act on the first request, and the key that changes it, before it is sent.
        // The mode name is padded to the longest one, so cycling never shifts the centered row.
        let hint = if info.approval.is_empty() {
            base
        } else {
            let key = text::one_line(&info.approval_key);
            let mode_key = if key.is_empty() {
                String::new()
            } else {
                format!("{key} mode: ")
            };
            let label = crate::ui::status::approval_label(&info.approval);
            let longest = ["ask", "write", "auto", "readonly"]
                .into_iter()
                .map(|mode| text::width(crate::ui::status::approval_label(mode)))
                .max()
                .unwrap_or(0);
            let label = format!(
                "{label}{}",
                " ".repeat(longest.saturating_sub(text::width(label)))
            );
            [
                format!("{base}  {mode_key}{label}"),
                format!("{base}  {key} {label}"),
                format!("{base}  {label}"),
                format!("{send}/ commands  {label}"),
                format!("{send}{label}"),
            ]
            .into_iter()
            .find(|hint| text::width(hint) <= inner)
            .unwrap_or(label)
        };
        context.push(centered(
            vec![Span::styled(hint, theme.fg(Tok::Dim))],
            inner,
            theme,
        ));
        limit -= 1;
    }
    if wants_list && limit >= 6 && (warned || view.selected.is_none()) {
        context.push(Line::default());
        limit -= 1;
    }
    // The recent sessions or starters under their heading.
    if wants_list {
        let listed = (limit >= 3)
            .then(|| {
                let parts = list_parts(info, theme, &view, inner.saturating_sub(4), limit - 1);
                list(theme, parts.heading, parts.rows, parts.hint, inner)
            })
            .flatten();
        match listed {
            Some(rows) => context.extend(rows),
            None => context.extend(
                list_lines(info, theme, &view, inner, limit)
                    .into_iter()
                    .map(|spans| centered(spans, inner, theme)),
            ),
        }
    }
    let left = budget.saturating_sub(context.len());
    if info.tour && view.selected.is_none() && left >= 4 {
        let dismiss = if info.dismiss_key.is_empty() {
            String::new()
        } else {
            format!(
                " {} {} dismisses",
                theme.sym(Sym::Dot),
                text::one_line(&info.dismiss_key)
            )
        };
        let hints = [
            ("1", "/models picks a model".to_owned()),
            (
                "2",
                "/approval chooses what Dial may do without asking".to_owned(),
            ),
            ("3", format!("Type a request in your own words{dismiss}")),
        ];
        let steps: Vec<Vec<Span<'static>>> = hints
            .iter()
            .map(|(n, hint)| {
                vec![
                    Span::styled(
                        format!("{n}  "),
                        theme.fg(Tok::Accent).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(hint.clone(), theme.fg(Tok::Text)),
                ]
            })
            .collect();
        let head = vec![Span::styled(
            "first steps",
            theme.fg(Tok::Accent).add_modifier(Modifier::BOLD),
        )];
        let listed = (left >= hints.len() + 2)
            .then(|| list(theme, head, steps, None, inner))
            .flatten();
        match listed {
            Some(rows) => {
                context.push(Line::default());
                context.extend(rows);
            }
            None => {
                // One left-aligned block centered as a whole, so the step numbers form a column.
                let lines: Vec<String> = hints
                    .iter()
                    .map(|(n, hint)| format!("{n}  {hint}"))
                    .collect();
                let block = lines.iter().map(|l| text::width(l)).max().unwrap_or(0);
                for line in lines {
                    let pad = block.saturating_sub(text::width(&line));
                    context.push(centered(
                        vec![Span::styled(
                            format!("{line}{}", " ".repeat(pad)),
                            theme.fg(Tok::Muted),
                        )],
                        inner,
                        theme,
                    ));
                }
            }
        }
    }
    rows.extend(context.into_iter().map(indent));
    rows.extend(auxiliary);
    // Occupy the launch viewport so the graphic and input are centered in the window, rather
    // than merely centered inside a short block at the top of the terminal.
    rows.resize(rows.len().max(height), Line::default());
    ComposerView { rows, cursor }
}

/// The one-line safety warning the landing shows, or `None` when the mode itself keeps the user
/// in control. Without a sandbox only the modes that run commands unasked are worth a warning:
/// Ask first and Read-only never run a command the user did not approve.
pub(super) fn safety_notice(approval: &str, sandbox: &str) -> Option<String> {
    let unsandboxed = sandbox.trim().eq_ignore_ascii_case("off");
    match (approval, unsandboxed) {
        ("yolo", true) => Some(
            "YOLO, no sandbox: tool calls recovered from model text run without asking".to_owned(),
        ),
        ("yolo", false) => {
            Some("YOLO: tool calls recovered from model text run without asking".to_owned())
        }
        ("auto", true) => Some("Full auto, no sandbox: tools run without asking".to_owned()),
        ("auto", false) => Some("Full auto: tools run without asking".to_owned()),
        ("write", true) => Some("No sandbox: commands run without isolation".to_owned()),
        _ => None,
    }
}

/// What will answer and where it will work: the model, then the current directory and branch.
/// A long branch uses the spacer below the project rather than disappearing.
fn place(info: &WelcomeInfo, theme: &Theme, width: usize) -> Rows {
    let ascii = theme.ascii();
    let model = text::one_line(info.model.trim());
    let project = text::one_line(info.project.trim());
    let branch = text::one_line(info.branch.trim());
    let mut spans = Vec::new();
    let mut room = width;
    if !model.is_empty() {
        let model = text::ellipsize(&model, (width / 2).max(8), ascii);
        room = room.saturating_sub(text::width(&model));
        spans.push(Span::styled(model, theme.fg(Tok::Accent)));
    }
    if project.is_empty() {
        return if spans.is_empty() {
            Vec::new()
        } else {
            vec![centered(spans, width, theme)]
        };
    }
    let sep = if spans.is_empty() {
        String::new()
    } else {
        theme.dot_sep()
    };
    let branch = if branch.is_empty() {
        String::new()
    } else {
        let icon = theme.sym(Sym::IconGit);
        let icon = if icon.is_empty() { "on" } else { icon };
        format!("  {icon} {branch}")
    };
    // Prefer the project name to a path cut mid-word.
    let fits = |project: &str, branch: &str| {
        text::width(&sep) + text::width(project) + text::width(branch) <= room
    };
    let last = project
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .filter(|name| !name.is_empty())
        .unwrap_or(&project)
        .to_owned();
    // The change count is the first thing to go when the row is short.
    let changed = match info.changes {
        Some(n) if n > 0 && !branch.is_empty() => {
            format!("{branch}{}{n} changed", theme.dot_sep())
        }
        _ => branch.clone(),
    };
    let mut extra = None;
    let (project, branch) = if fits(&project, &changed) {
        (project, changed)
    } else if fits(&last, &changed) {
        (last, changed)
    } else if fits(&last, &branch) {
        (last, branch)
    } else {
        if !branch.is_empty() {
            extra = Some(Span::styled(
                branch.trim_start().to_owned(),
                theme.fg(Tok::StatusGitClean),
            ));
        }
        let keep = room.saturating_sub(text::width(&sep));
        (text::ellipsize_start(&last, keep, ascii), String::new())
    };
    spans.push(Span::styled(sep, theme.fg(Tok::Dim)));
    spans.push(Span::styled(project, theme.fg(Tok::Muted)));
    if !branch.is_empty() {
        spans.push(Span::styled(branch, theme.fg(Tok::StatusGitClean)));
    }
    let mut rows = vec![centered(spans, width, theme)];
    if let Some(branch) = extra {
        rows.push(centered(vec![branch], width, theme));
    }
    rows
}

#[cfg(test)]
mod tests;
