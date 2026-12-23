//! The open card heavy work is drawn in. There is no box: the first row carries the title with the
//! facts at its right edge, and the body hangs off one thin rail in the icon gutter. One primitive
//! draws every card (commands, edits, plans, recaps, alerts and the work panel), so their columns,
//! clipping and fills agree with each other and with the one-line tool rows around them.
//!
//! ```text
//! ✗  Test    cargo test trailing                    1 failed · 2.4s
//! │  trailing_comma
//! ```
use crate::ui::{
    Rows, text,
    text::truncate_spans,
    theme::{Sym, Theme, Tok},
    transcript::in_gutter,
};
use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};

/// Narrowest frame worth drawing. Below it callers keep their unframed rows.
pub(in crate::ui) const MIN_W: usize = 12;

/// Widest the work group (tool rows, cards, context lines and the turn recap) is laid out. On a
/// wide terminal a four-line edit should not span 200 columns, and facts at the right edge stay
/// within one glance of the target they describe. Matches the work panel's cap.
pub(in crate::ui) const WORK_MAX_W: u16 = crate::ui::work_panel::MAX_WIDTH as u16;

/// Cells a card takes from each body row: the rail and its gutter on the left, one cell of air on
/// the right.
pub(in crate::ui) const CHROME_W: usize = super::GUTTER + 1;

/// Title cells kept before the facts move from the title row to the end of the body.
const HEAD_MIN: usize = 24;

pub(in crate::ui) struct Frame {
    /// The title. A leading one-cell mark followed by a space takes the icon gutter.
    pub head: Vec<Span<'static>>,
    /// Body sections in order, each under its label when it has one.
    pub sections: Vec<(Option<String>, Rows)>,
    /// Facts at the right edge of the title row, or closing the body when the title needs the room.
    pub foot: Vec<Span<'static>>,
    /// Foreground of the rail.
    pub border: Style,
    /// Background under every cell of the card (the terminal's own when unset).
    pub fill: Style,
}

impl Frame {
    pub fn new(head: Vec<Span<'static>>, border: Style) -> Self {
        Frame {
            head,
            sections: Vec::new(),
            foot: Vec::new(),
            border,
            fill: Style::default(),
        }
    }

    /// The card as rows at most `w` cells wide; exactly `w` when it has a fill. Unfilled rows carry
    /// no trailing padding, so copied output stays clean.
    pub fn rows(self, theme: &Theme, w: usize) -> Rows {
        let Frame {
            head,
            sections,
            foot,
            border,
            fill,
        } = self;
        let mark = theme.sym(Sym::Ellipsis);
        let mut title = in_columns(head);
        let mut closing = None;
        let foot_w = text::spans_width(&foot);
        if foot_w > 0 {
            let title_w = text::spans_width(&title);
            if title_w.min(HEAD_MIN) + 2 + foot_w <= w {
                title = truncate_spans(title, w - foot_w - 2, mark);
                let used = text::spans_width(&title);
                title.push(Span::raw(" ".repeat(w - used - foot_w)));
                title.extend(foot);
            } else {
                closing = Some(Line::from(foot));
            }
        }
        let finish = |spans: Vec<Span<'static>>, style: Style| {
            let mut spans = truncate_spans(spans, w, mark);
            if fill != Style::default() {
                let used = text::spans_width(&spans);
                spans.push(Span::raw(" ".repeat(w.saturating_sub(used))));
            }
            for span in &mut spans {
                span.style = fill.patch(style).patch(span.style);
            }
            Line::from(spans)
        };
        let rail = in_gutter(theme.sym(Sym::BoxV));
        let inner = w.saturating_sub(CHROME_W);
        let mut out = vec![finish(title, Style::default())];
        let mut body = |row: Line<'static>| {
            let mut spans = vec![Span::styled(rail.clone(), border)];
            spans.extend(truncate_spans(row.spans, inner, mark));
            out.push(finish(spans, row.style));
        };
        for (label, rows) in sections {
            if let Some(label) = label {
                body(Line::from(Span::styled(
                    text::one_line(&label),
                    theme.fg(Tok::Muted).add_modifier(Modifier::BOLD),
                )));
            }
            rows.into_iter().for_each(&mut body);
        }
        if let Some(closing) = closing {
            body(closing);
        }
        out
    }
}

/// `mark verb …` with the mark padded to the icon gutter, so titles share the transcript's text
/// column. Titles without a leading mark are left as they are.
fn in_columns(mut head: Vec<Span<'static>>) -> Vec<Span<'static>> {
    let marked = head.len() > 2
        && text::width(&head[0].content) < super::GUTTER
        && !head[0].content.trim().is_empty()
        && head[1].content == " ";
    if marked {
        let pad = super::GUTTER - text::width(&head[0].content);
        head[1] = Span::raw(" ".repeat(pad));
    }
    head
}

/// A status or metadata chip in one foreground color. Themes that give `chipBg` a background (or
/// a modifier such as `reverse`) draw it as a tinted pill, ` done `; otherwise, and always with
/// ASCII glyphs, brackets delimit it, `⟦done⟧` (`[done]`). Both forms are the same width, so a
/// theme change never reflows a row.
pub(in crate::ui) fn chip(theme: &Theme, label: &str, tok: Tok) -> Span<'static> {
    let label = text::one_line(label);
    let pill = theme.bg(Tok::ChipBg);
    if !theme.ascii() && pill != Style::default() {
        return Span::styled(format!(" {label} "), pill.patch(theme.fg(tok)));
    }
    Span::styled(
        format!(
            "{}{label}{}",
            theme.sym(Sym::ChipOpen),
            theme.sym(Sym::ChipClose)
        ),
        theme.fg(tok),
    )
}

/// Whether `rows` are a call with a body on the rail. The transcript gives those room from the rows
/// around them, while one-line calls stay a tight list.
pub(in crate::ui) fn is_card(rows: &[Line<'static>], theme: &Theme) -> bool {
    let rail = in_gutter(theme.sym(Sym::BoxV));
    let railed = |row: &Line<'static>| {
        row.spans
            .first()
            .is_some_and(|span| span.content.as_ref() == rail)
    };
    matches!(rows, [head, .., last] if !railed(head) && railed(last))
}

#[cfg(test)]
mod tests;
