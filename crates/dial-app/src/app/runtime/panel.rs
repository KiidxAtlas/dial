//! The recovery panel: layout and scrolling for the recovery prompt.

use crate::ui::markdown::truncate_spans;
use crate::ui::theme::{Sym, Tok};
use crate::ui::{Rows, text};
use ratatui::text::{Line, Span};

// ---------------------------------------------------------------------------
// Panels, replay
// ---------------------------------------------------------------------------

/// Title of the agent's stop panel. The summary/raw toggle applies only to this panel.
pub(in crate::app) const RECOVERY_PANEL: &str = "Recovery needs direction";

/// Title of the plan review panel. Its body is markdown (the plan) up to `MARKDOWN_END`.
pub(in crate::app) const PLAN_PANEL: &str = "Review plan";

/// Executable settings must be reviewed without prose wrapping eliding shell whitespace.
pub(in crate::app) const CHECK_REVIEW_PANEL: &str = "Save project check change?";

/// Ends the markdown part of a plan panel's body: what follows (key hints, the draft) stays plain
/// text. A C0 control, so `text::sanitize` drops it wherever the body is shown as plain text.
pub(in crate::app) const MARKDOWN_END: char = '\u{1f}';

/// Below this size an option's scope and the detail viewport cannot both be shown.
/// Confirmation must remain paused (not implicitly accepted) until the panel fits again.
pub(in crate::app) fn panel_has_room(width: u16, height: usize) -> bool {
    width >= 36 && height >= 5
}

/// What the recovery panel shows: its title, body text, choices, and the scroll state of both.
pub(in crate::app) struct PanelView<'a> {
    pub(in crate::app) title: &'a str,
    pub(in crate::app) body: &'a str,
    pub(in crate::app) options: &'a [(&'a str, char)],
    pub(in crate::app) selected: usize,
    pub(in crate::app) offset: usize,
}

pub(in crate::app) fn panel_rows_window(
    theme: &crate::ui::theme::Theme,
    width: u16,
    height: usize,
    view: PanelView<'_>,
) -> Rows {
    let PanelView {
        title,
        body,
        options,
        selected,
        offset,
    } = view;
    if width == 0 || height == 0 {
        return Vec::new();
    }
    if !panel_has_room(width, height) {
        return [
            "Resize terminal to show choices.",
            "Esc cancels; confirmation is paused.",
        ]
        .into_iter()
        .flat_map(|line| text::wrap_words(line, width as usize))
        .take(height)
        .map(|line| Line::from(Span::styled(line, theme.fg(Tok::Warning))))
        .collect();
    }
    let width = width as usize;
    let inner = panel_inner(width as u16);
    let border = theme.fg(Tok::Warning);
    let pad_row = |spans: Vec<Span<'static>>| -> Line<'static> {
        let spans = truncate_spans(spans, inner, "");
        let used: usize = spans.iter().map(|s| text::width(&s.content)).sum();
        let mut row = vec![Span::styled(format!("{} ", theme.sym(Sym::BoxV)), border)];
        row.extend(spans);
        row.push(Span::raw(" ".repeat(inner.saturating_sub(used))));
        row.push(Span::styled(format!(" {}", theme.sym(Sym::BoxV)), border));
        Line::from(row)
    };
    let mut rows = Vec::new();
    // Same title shape as every panel: a mark, then the title in bold body text. Tiny panels
    // have no room for the mark.
    let mark = if width < 14 {
        ""
    } else if theme.ascii() {
        "*"
    } else {
        "\u{25c6}"
    };
    let title_text = text::ellipsize(
        &text::one_line(title),
        inner.saturating_sub(4),
        theme.ascii(),
    );
    let title_text = if mark.is_empty() {
        title_text
    } else {
        format!(" {title_text}")
    };
    let dashes = width.saturating_sub(text::width(&title_text) + text::width(mark) + 5);
    rows.push(Line::from(vec![
        Span::styled(
            format!("{}{} ", theme.sym(Sym::BoxTl), theme.sym(Sym::BoxH)),
            border,
        ),
        Span::styled(mark, border.add_modifier(ratatui::style::Modifier::BOLD)),
        Span::styled(
            format!("{title_text} "),
            theme
                .fg(Tok::Text)
                .add_modifier(ratatui::style::Modifier::BOLD),
        ),
        Span::styled(
            format!(
                "{}{}",
                theme.sym(Sym::BoxH).repeat(dashes),
                theme.sym(Sym::BoxTr)
            ),
            border,
        ),
    ]));
    let body_rows = panel_body_lines(theme, title, body, inner);
    let lines = body_rows.len();
    let body_limit = panel_body_limit(options.len(), height);
    let offset = offset.min(lines.saturating_sub(body_limit));
    for line in body_rows.into_iter().skip(offset).take(body_limit) {
        rows.push(pad_row(line.spans));
    }
    let option_limit = options.len().min(height.saturating_sub(5).max(1));
    let start = selected
        .saturating_sub(option_limit.saturating_sub(1))
        .min(options.len().saturating_sub(option_limit));
    for (index, (label, hotkey)) in options.iter().enumerate().skip(start).take(option_limit) {
        let on = index == selected;
        let marker = if on { theme.sym(Sym::Pointer) } else { " " };
        let style = if on {
            theme
                .on(Tok::Text, Tok::SelectedBg)
                .patch(theme.fg(Tok::Accent))
        } else {
            theme.fg(Tok::Text)
        };
        // The hotkey leads in a fixed column, so the keys line up and are read before the
        // label; options without one keep the column blank instead of showing `( )`.
        let key = if *hotkey == ' ' {
            "   ".to_owned()
        } else {
            format!("{hotkey}  ")
        };
        let label = text::ellipsize(label, inner.saturating_sub(5), theme.ascii());
        rows.push(pad_row(vec![
            Span::styled(format!("{marker} "), style),
            Span::styled(
                key,
                theme
                    .fg(Tok::Accent)
                    .add_modifier(ratatui::style::Modifier::BOLD),
            ),
            Span::styled(label, style),
        ]));
    }
    // Shared footer vocabulary: the action first, the way out last; the shared fitter drops whole
    // hints from the middle at narrow widths, so Esc is never the hint that disappears.
    let details = (lines > body_limit).then(|| {
        format!(
            "details {}-{} of {}",
            offset + 1,
            (offset + body_limit).min(lines),
            lines
        )
    });
    let mut hints = vec![("Enter", "confirm")];
    if let Some(details) = &details {
        hints.push(("PgUp/PgDn", details.as_str()));
    }
    // A prompt with a Deny choice is left by denying; say so rather than a vaguer "cancel".
    let leave = if options.iter().any(|(label, _)| label.starts_with("Deny")) {
        "deny"
    } else {
        "cancel"
    };
    hints.push(("Esc", leave));
    rows.push(pad_row(
        crate::ui::chrome::hint_line(theme, &hints, inner).spans,
    ));
    rows.push(Line::from(Span::styled(
        format!(
            "{}{}{}",
            theme.sym(Sym::BoxBl),
            theme.sym(Sym::BoxH).repeat(width - 2),
            theme.sym(Sym::BoxBr)
        ),
        border,
    )));
    rows
}

/// Text columns inside a modal panel's border and padding.
pub(in crate::app) fn panel_inner(width: u16) -> usize {
    (width as usize).saturating_sub(4).max(1)
}

/// A panel's sanitized body rows at `inner` columns: the scroll unit of the renderer and the page
/// keys alike. The plan uses markdown; the check review uses literal wrapping; other bodies and
/// the plan's tail use word-wrapped plain text.
pub(in crate::app) fn panel_body_lines(
    theme: &crate::ui::theme::Theme,
    title: &str,
    body: &str,
    inner: usize,
) -> Rows {
    let plain = |body: &str| -> Rows {
        let body = text::sanitize(body);
        if title == CHECK_REVIEW_PANEL {
            return text::wrap(
                body.split('\n')
                    .map(|line| {
                        Line::from(Span::styled(line.to_owned(), theme.fg(Tok::ToolOutput)))
                    })
                    .collect(),
                inner,
            );
        }
        text::wrap_words(&body, inner)
            .iter()
            .map(|line| {
                Line::from(Span::styled(
                    text::clip(line, inner),
                    theme.fg(Tok::ToolOutput),
                ))
            })
            .collect()
    };
    if title != PLAN_PANEL {
        return plain(body);
    }
    let (markdown, rest) = body.split_once(MARKDOWN_END).unwrap_or((body, ""));
    let width = u16::try_from(inner).unwrap_or(u16::MAX);
    let mut rows = crate::ui::markdown::render(markdown, width, theme, theme.ascii());
    while rows.last().is_some_and(|row| row.width() == 0) {
        rows.pop();
    }
    let rest = rest.trim_start_matches('\n');
    if !rest.is_empty() {
        if !rows.is_empty() {
            rows.push(Line::default());
        }
        rows.extend(plain(rest));
    }
    rows
}

/// Body rows a modal panel shows for `options` choices within `height` rows: the same budget the renderer and
/// the page keys use, so paging never jumps past rows the user has not seen. A tall terminal shows a
/// long body whole instead of paging it a few rows at a time.
pub(in crate::app) fn panel_body_limit(options: usize, height: usize) -> usize {
    let option_limit = options.min(height.saturating_sub(5).max(1));
    height.saturating_sub(option_limit + 3).clamp(1, 24)
}

/// The next body offset for a page key: one visible page minus a row of overlap, never past the last page.
pub(in crate::app) fn panel_scroll(
    offset: usize,
    lines: usize,
    visible: usize,
    down: bool,
) -> usize {
    let page = visible.saturating_sub(1).max(1);
    if down {
        offset
            .saturating_add(page)
            .min(lines.saturating_sub(visible))
    } else {
        offset.saturating_sub(page)
    }
}
