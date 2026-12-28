use super::super::{
    DrawCtx,
    widgets::{Axis, arrows, editor_spans, filled, hint, hint_line, scroll_cell},
};
use super::{
    GitOverlay,
    model::*,
    tree::{self, Entry},
    view,
};
use crate::ui::images::{Placement, Thumbnail};
use crate::ui::{
    chrome,
    keys::Action,
    text,
    theme::{Sym, Theme, Tok},
};
use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};

/// The column split of the panel body. `compose` draws with it and the mouse hit tests read it, so a
/// click lands on the column that was drawn there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Columns {
    /// Width of the diff column, minimap included.
    pub(super) diff_w: usize,
    /// Width of the changes sidebar; zero in narrow panels, where the sidebar stacks under the diff.
    pub(super) side_w: usize,
}

impl Columns {
    pub(super) fn split(width: usize) -> Self {
        let side_w = if width < view::NARROW_COLS {
            0
        } else {
            (width * 3 / 10).clamp(26, 48)
        };
        let sep = usize::from(side_w > 0);
        Self {
            diff_w: width - side_w - sep,
            side_w,
        }
    }
}

impl GitOverlay {
    // ---- rendering ----

    /// The Log tab: recent commits as a selectable list with the shared selection row, a scroll
    /// indicator when they overflow, guidance when there are none, and a key-hint footer.
    /// A recovered outcome persists until input acknowledges it; a recovered pending write stays busy.
    fn job_status_line(&self, theme: &Theme) -> Option<Line<'static>> {
        if self.mutation.is_some() || self.ai_job.is_some() || self.generating.is_some() {
            return Some(Line::from(" Git operation in progress…"));
        }
        if let Some(notice) = &self.repo_job
            && (notice.running || self.show_repo_outcome)
        {
            let tok = if notice.error { Tok::Error } else { Tok::Text };
            return Some(Line::from(Span::styled(
                format!(" {}", text::one_line(&notice.message)),
                theme.fg(tok),
            )));
        }
        self.status.as_ref().and_then(|(message, error, at)| {
            (at.elapsed() < STATUS_TTL).then(|| {
                let tok = if *error { Tok::Error } else { Tok::Success };
                Line::from(Span::styled(format!(" {message}"), theme.fg(tok)))
            })
        })
    }

    pub(super) fn log_lines(&self, width: u16, height: u16, ctx: &DrawCtx) -> Vec<Line<'static>> {
        let (w, h) = (usize::from(width), usize::from(height));
        if w == 0 || h == 0 {
            return Vec::new();
        }
        let theme = ctx.theme;
        let body_h = h.saturating_sub(1);
        let mut out = Vec::new();
        let mut hints = Vec::new();
        let note = |value: String, tok| {
            text::wrap_words(&value, w.saturating_sub(1).max(1))
                .into_iter()
                .map(move |row| Line::from(Span::styled(format!(" {row}"), theme.fg(tok))))
        };
        match &self.recent {
            Ok(entries) if entries.is_empty() => out.extend(note(
                "No commits yet. Stage changes on the Status tab and write a message on the \
                 Commit tab; new commits appear here."
                    .into(),
                Tok::Muted,
            )),
            Ok(entries) => {
                let row_w = w.saturating_sub(1);
                let top = self.log_cursor.saturating_sub(body_h.saturating_sub(1));
                for (index, (_, label)) in entries.iter().enumerate().skip(top).take(body_h) {
                    let selected = index == self.log_cursor;
                    let pointer = if selected {
                        theme.sym(Sym::Pointer)
                    } else {
                        " "
                    };
                    let spans = vec![
                        Span::styled(format!(" {pointer} "), theme.fg(Tok::Accent)),
                        Span::styled(text::one_line(label), theme.fg(Tok::Text)),
                    ];
                    let mut line = if selected {
                        chrome::selected_row(theme, spans, row_w)
                    } else {
                        filled(spans, row_w, Style::default())
                    };
                    line.spans
                        .push(scroll_cell(theme, index - top, body_h, entries.len(), top));
                    out.push(line);
                }
                hints.push(hint(ctx.keys, Action::SelectConfirm, "open commit"));
            }
            Err(error) => out.extend(note(
                format!("Could not read recent commits: {}", text::one_line(error)),
                Tok::Error,
            )),
        }
        hints.push("r refresh".to_owned());
        hints.push("Tab tabs".to_owned());
        hints.push("? keys".to_owned());
        hints.push(hint(ctx.keys, Action::SelectCancel, "close"));
        out.truncate(body_h);
        out.resize(body_h, Line::default());
        out.push(
            self.job_status_line(theme)
                .unwrap_or_else(|| hint_line(theme, &hints, w)),
        );
        out
    }

    pub(super) fn compose(&self, width: u16, height: u16, ctx: &DrawCtx) -> Vec<Line<'static>> {
        let (w, h) = (usize::from(width), usize::from(height));
        if w < 20 || h < 4 {
            return Vec::new();
        }
        let theme = ctx.theme;
        let narrow = w < view::NARROW_COLS;
        let Columns { diff_w, side_w, .. } = Columns::split(w);
        let body_h = h - 2;
        // Narrow terminals stack the changes sheet under the diff and keep the top share for the diff.
        let stack_h = if narrow {
            (body_h / 3).min(body_h.saturating_sub(3))
        } else {
            0
        };
        let diff_h = body_h - stack_h;
        self.body_h.set(diff_h);
        let sep_text = theme.sym(Sym::BoxV).to_owned();
        let join = |left: Vec<Span<'static>>, right: Vec<Span<'static>>| -> Line<'static> {
            let mut spans = left;
            if side_w > 0 {
                spans.push(Span::styled(sep_text.clone(), theme.fg(Tok::BorderMuted)));
                spans.extend(right);
            }
            Line::from(spans)
        };

        let mut out = Vec::with_capacity(h);
        if narrow {
            out.push(Line::from(self.diff_header(w, theme)));
            out.extend(
                self.diff_column(w, diff_h, theme)
                    .into_iter()
                    .map(Line::from),
            );
            if stack_h > 0 {
                // A rule separates the diff from the file list; the branch is already in the
                // panel title, so the list starts with the files.
                out.push(Line::from(vec![Span::styled(
                    theme.sym(Sym::BoxH).repeat(w),
                    theme.fg(Tok::BorderMuted),
                )]));
                out.extend(
                    self.side_column(w, stack_h - 1, true, theme)
                        .into_iter()
                        .map(Line::from),
                );
            }
        } else {
            let side_head = vec![Span::raw(" "), chrome::label(theme, "Changes")];
            out.push(join(
                self.diff_header(diff_w, theme),
                pad(side_head, side_w),
            ));

            let diff_rows = self.diff_column(diff_w, diff_h, theme);
            let side_rows = self.side_column(side_w, body_h, false, theme);
            for index in 0..body_h {
                out.push(join(
                    diff_rows.get(index).cloned().unwrap_or_default(),
                    side_rows.get(index).cloned().unwrap_or_default(),
                ));
            }
        }

        let footer = if let Some(prompt) = &self.ai_prompt {
            let mut spans = vec![Span::raw(" Stage what? ")];
            spans.extend(editor_spans(theme, prompt, w.saturating_sub(13), false));
            Line::from(spans)
        } else {
            self.job_status_line(theme)
                .unwrap_or_else(|| hint_line(theme, &self.hints(ctx), w))
        };
        out.push(footer);
        out
    }

    /// Footer hints, most useful first, with the way out last: what the focused pane can do, then
    /// view options. [`hint_line`] drops hints nearest the end (never the way out) when they do
    /// not fit.
    fn hints(&self, ctx: &DrawCtx) -> Vec<String> {
        if self.editing {
            return vec![
                "Ctrl+S commit".to_owned(),
                "Ctrl+G generate".to_owned(),
                "Ctrl+T amend".to_owned(),
                hint(ctx.keys, Action::SelectCancel, "stop editing"),
            ];
        }
        let arrows = arrows(ctx.theme, Axis::Vertical);
        let mut hints = Vec::new();
        let line_hints = self.line_hints(&arrows);
        let working_tree = self.commit.is_none();
        if working_tree && !self.changes.is_empty() {
            if self.focus == Focus::Diff && !line_hints.is_empty() {
                hints.extend(line_hints.iter().take(1).cloned());
            }
            hints.push(
                if self.focus == Focus::Diff {
                    "Space stage hunk"
                } else {
                    "Space stage file"
                }
                .to_owned(),
            );
            hints.push("c commit".to_owned());
        }
        hints.push("? keys".to_owned());
        if !self.changes.is_empty() {
            hints.push("Tab tabs".to_owned());
            hints.push("]/[ file".to_owned());
            hints.push(format!("Alt+{arrows} hunk"));
            hints.push("v view".to_owned());
        }
        if working_tree && !self.changes.is_empty() {
            hints.push("x discard hunk".to_owned());
            hints.push("Delete discard file".to_owned());
            hints.push("A AI stage".to_owned());
        }
        hints.push("b whitespace".to_owned());
        hints.push("w wrap".to_owned());
        hints.push("r refresh".to_owned());
        if self.focus == Focus::Diff {
            hints.extend(line_hints.into_iter().skip(1));
        }
        if self.focus == Focus::Diff && self.selecting() {
            hints.push(hint(ctx.keys, Action::SelectCancel, "clear lines"));
        } else {
            hints.push(hint(ctx.keys, Action::SelectCancel, "close"));
        }
        hints
    }

    fn diff_header(&self, width: usize, theme: &Theme) -> Vec<Span<'static>> {
        let dim = theme.fg(Tok::Dim);
        let tabs = [
            (View::File, "1 file"),
            (View::Split, "2 split"),
            (View::Inline, "3 inline"),
            (View::Hunk, "4 hunk"),
        ];
        let mut chips = Vec::new();
        let chip = self.whitespace.chip();
        if !chip.is_empty() {
            chips.push(Span::styled(chip, theme.fg(Tok::Warning)));
        }
        if self.wrap {
            chips.push(Span::styled(" wrap", theme.fg(Tok::Warning)));
        }
        let strip = |compact: bool| {
            let mut right = Vec::new();
            for (view, label) in tabs {
                if compact && self.view != view {
                    continue;
                }
                let style = chrome::tab_style(theme, self.view == view);
                right.push(Span::styled(format!(" {label} "), style));
            }
            right.extend(chips.iter().cloned());
            right
        };
        let cells = |spans: &[Span<'static>]| -> usize { text::spans_width(spans) };
        // The file comes first: on a narrow pane its directory, its staging area and finally the
        // other view tabs give way so the file name stays readable.
        let parts = self.shown.as_ref().map(|shown| {
            let change = &shown.change;
            let (dir, base) = split_path(&change.path);
            let mut name = vec![Span::styled(
                format!(" {base}"),
                Style::default().add_modifier(Modifier::BOLD),
            )];
            if let Some(orig) = &change.orig {
                name.push(Span::styled(format!(" ← {orig}"), dim));
            }
            if shown.binary.is_some() {
                name.push(Span::styled("  binary", dim));
            } else {
                name.push(Span::styled(
                    format!("  +{}", shown.doc.additions),
                    theme.fg(Tok::Success),
                ));
                name.push(Span::styled(
                    format!(" -{}", shown.doc.deletions),
                    theme.fg(Tok::Error),
                ));
            }
            let area = Span::styled(
                format!("  {}", area_label(change, self.commit.is_some())),
                theme.fg(Tok::Muted),
            );
            (dir.to_owned(), name, area)
        });
        let Some((dir, name, area)) = parts else {
            let right = strip(width < 60);
            let mut line = pad(
                vec![Span::styled(" no file selected", dim)],
                width.saturating_sub(cells(&right)),
            );
            line.extend(right);
            return line;
        };
        let with_dir = |name: &[Span<'static>]| {
            let mut spans = Vec::with_capacity(name.len() + 1);
            let mut name = name.to_vec();
            if !dir.is_empty() {
                spans.push(Span::styled(format!(" {dir}"), dim));
                if let Some(first) = name.first_mut() {
                    first.content = first.content.trim_start().to_owned().into();
                }
            }
            spans.extend(name);
            spans
        };
        let mut full = with_dir(&name);
        full.push(area.clone());
        let mut no_dir = name.clone();
        no_dir.push(area);
        let candidates = [
            (full, false),
            (no_dir.clone(), false),
            (name.clone(), false),
            (no_dir, true),
            (name.clone(), true),
        ];
        let (left, right) = candidates
            .into_iter()
            .map(|(left, compact)| (left, strip(compact)))
            .find(|(left, right)| cells(left) + cells(right) <= width)
            .unwrap_or_else(|| (name, Vec::new()));
        let right_w = cells(&right);
        let mut line = pad(left, width.saturating_sub(right_w));
        line.extend(right);
        line
    }

    /// Native preview of a binary change: a caption row, the image (both sides side by side in the
    /// split view), a blank row, then the metadata rows. Returns None when no image can be drawn or
    /// the stack does not fit the body, so the text placeholder is drawn instead.
    fn binary_column(
        &self,
        width: usize,
        body_h: usize,
        theme: &Theme,
    ) -> Option<Vec<Vec<Span<'static>>>> {
        let previews = self.shown.as_ref()?.binary.as_ref()?.previews.as_ref()?;
        let muted = theme.fg(Tok::Muted);
        let blank = || vec![Span::raw(" ".repeat(width))];
        let meta: Vec<Vec<Span<'static>>> = self
            .rows
            .iter()
            .filter_map(|row| match &row.kind {
                RowKind::Meta(text) if text.trim() != view::NO_PREVIEW => {
                    Some(pad(vec![Span::styled(text.clone(), muted)], width))
                }
                _ => None,
            })
            .collect();
        // Each side as (label, thumbnail, column origin, column width).
        let sides: Vec<(&str, &Thumbnail, usize, usize)> = match (&previews.before, &previews.after)
        {
            (Some(before), Some(after)) if self.view == View::Split => {
                let left = width.saturating_sub(1) / 2;
                vec![
                    ("before", before, 0, left),
                    ("after", after, left + 1, width.saturating_sub(left + 1)),
                ]
            }
            (_, Some(after)) => vec![("after", after, 0, width)],
            (Some(before), None) => vec![("before", before, 0, width)],
            (None, None) => return None,
        };
        let mut images = Vec::with_capacity(sides.len());
        for (_, thumb, x, col_w) in &sides {
            images.push((*x, thumb.native(u16::try_from(*col_w).ok()?)?));
        }
        let img_h = images.iter().map(|(_, image)| image.rows()).max()?;
        // Caption, image rows, a blank row and the metadata must all fit in the body.
        if 2 + img_h + meta.len() > body_h {
            return None;
        }
        let mut caption = Vec::new();
        let mut cursor = 0;
        for (label, _, x, col_w) in &sides {
            caption.push(Span::raw(" ".repeat(*x - cursor)));
            let text = text::clip(&format!(" {label}"), *col_w);
            // Display columns, not chars: a wide (CJK, emoji) file name would push the row out.
            let fill = col_w.saturating_sub(text::width(&text));
            caption.push(Span::styled(text, muted));
            caption.push(Span::raw(" ".repeat(fill)));
            cursor = x + col_w;
        }
        if cursor < width {
            caption.push(Span::raw(" ".repeat(width - cursor)));
        }
        let mut out = vec![caption];
        out.extend((0..img_h).map(|_| blank()));
        out.push(blank());
        out.extend(meta);
        // Body row 1 is the first image row, directly under the caption.
        self.placements
            .borrow_mut()
            .extend(images.into_iter().map(|(x, image)| Placement {
                x: (x + usize::from(image.indent())) as u16,
                y: 1,
                image,
            }));
        Some(out)
    }

    /// Body rows of the diff column, each exactly `width` wide (minimap included). `diff_top` and
    /// the cursor count visual lines: a row takes several lines when wrapping.
    fn diff_column(&self, width: usize, body_h: usize, theme: &Theme) -> Vec<Vec<Span<'static>>> {
        if let Some(rows) = self.binary_column(width, body_h, theme) {
            return rows;
        }
        let mm = if width >= 40 { 2 } else { 0 };
        let text_w = width - mm;
        let heights: Vec<usize> = self
            .rows
            .iter()
            .map(|row| {
                if self.wrap {
                    view::segments(row, text_w).len()
                } else {
                    1
                }
            })
            .collect();
        let total: usize = heights.iter().sum();
        let cursor = self.cursor_row.min(heights.len().saturating_sub(1));
        let cursor_top: usize = heights.iter().take(cursor).sum();
        let cursor_end = cursor_top + heights.get(cursor).copied().unwrap_or(1);
        let max_top = total.saturating_sub(body_h);
        let mut top = self.diff_top.get().min(max_top);
        if cursor_top < top {
            top = cursor_top;
        } else if cursor_end > top + body_h {
            top = cursor_end.saturating_sub(body_h);
        }
        top = top.min(max_top);
        self.diff_top.set(top);

        // Visual lines in view, each tagged with the row it belongs to.
        let mut visible: Vec<(usize, Vec<Span<'static>>)> = Vec::with_capacity(body_h);
        let mut y = 0;
        for (index, row) in self.rows.iter().enumerate() {
            if y >= top + body_h {
                break;
            }
            let height = heights[index];
            if y + height > top {
                for (k, spans) in self
                    .row_lines(index, row, text_w, theme)
                    .into_iter()
                    .enumerate()
                {
                    let at = y + k;
                    if at >= top && at < top + body_h {
                        visible.push((index, spans));
                    }
                }
            }
            y += height;
        }
        let marks: Vec<Option<Side>> = self
            .rows
            .iter()
            .zip(&heights)
            .flat_map(|(row, &height)| std::iter::repeat_n(row_mark(row), height))
            .collect();

        let focused = self.focus == Focus::Diff;
        let mut empty = if visible.is_empty() {
            super::super::widgets::empty_rows(theme, &self.empty_message(), text_w, body_h)
        } else {
            Vec::new()
        }
        .into_iter();
        let mut visible = visible.into_iter();
        (0..body_h)
            .map(|i| {
                let mut spans = match visible.next() {
                    Some((index, mut spans)) => {
                        if focused && index == self.cursor_row {
                            for span in &mut spans {
                                span.style = span.style.add_modifier(Modifier::BOLD);
                            }
                        }
                        spans
                    }
                    None => empty
                        .next()
                        .map(|line| line.spans)
                        .unwrap_or_else(|| pad(Vec::new(), text_w)),
                };
                spans.extend(Self::minimap_cell(&marks, i, body_h, top, mm, theme));
                spans
            })
            .collect()
    }

    /// Visual lines of one diff row, each padded to `text_w`. Unwrapped rows give exactly one line.
    fn row_lines(
        &self,
        index: usize,
        row: &Row,
        text_w: usize,
        theme: &Theme,
    ) -> Vec<Vec<Span<'static>>> {
        if !self.wrap {
            let content = if self.view == View::Split {
                split_spans(row, text_w, self.hscroll, theme)
            } else {
                inline_spans(row, self.hscroll, theme)
            };
            return vec![pad(self.with_line_marker(index, content, theme), text_w)];
        }
        view::segments(row, text_w)
            .into_iter()
            .enumerate()
            .map(|(k, (left, right))| {
                let first = k == 0;
                let spans = match &row.kind {
                    RowKind::Pair {
                        left: left_col,
                        right: right_col,
                    } => {
                        let (left_w, right_w) = view::split_widths(text_w);
                        let mut spans = wrapped_cell(left_col.as_ref(), first, left, left_w, theme);
                        spans.push(Span::styled("│", theme.fg(Tok::BorderMuted)));
                        spans.extend(wrapped_cell(
                            right_col.as_ref(),
                            first,
                            right,
                            right_w,
                            theme,
                        ));
                        spans
                    }
                    RowKind::Line { side, old, new, .. } => {
                        let mut spans = if first {
                            vec![
                                Span::styled(
                                    format!("{} {} ", num_cell(*old), num_cell(*new)),
                                    theme.fg(Tok::Dim),
                                ),
                                Span::styled(
                                    format!("{} ", sign(*side)),
                                    theme.fg(side_tok(*side)),
                                ),
                            ]
                        } else {
                            vec![Span::raw(" ".repeat(view::INLINE_GUTTER))]
                        };
                        spans.push(Span::styled(left, theme.fg(side_tok(*side))));
                        spans
                    }
                    RowKind::Meta(_) => vec![Span::styled(left, theme.fg(Tok::Muted))],
                    RowKind::Hunk(_) => vec![Span::styled(left, theme.fg(Tok::Accent))],
                };
                pad(self.with_line_marker(index, spans, theme), text_w)
            })
            .collect()
    }

    fn empty_message(&self) -> String {
        if self.commit.is_some() {
            if self.changes.is_empty() {
                " This commit changes no files.".to_owned()
            } else {
                " Select a file to see its changes.".to_owned()
            }
        } else if self.changes.is_empty() {
            " The working tree is clean.".to_owned()
        } else {
            " Select a file to see its changes.".to_owned()
        }
    }

    /// Two-column minimap: a block per slot of visual lines, a highlighted band where the viewport sits.
    fn minimap_cell(
        marks: &[Option<Side>],
        index: usize,
        body_h: usize,
        top: usize,
        mm: usize,
        theme: &Theme,
    ) -> Vec<Span<'static>> {
        if mm == 0 {
            return Vec::new();
        }
        let n = marks.len();
        let start = index * n / body_h;
        let end = ((index + 1) * n / body_h).max(start + 1);
        let mut mark = None;
        for slot in marks.iter().take(end.min(n)).skip(start) {
            match slot {
                Some(Side::Added) => {
                    mark = Some(Side::Added);
                    break;
                }
                Some(_) => mark = mark.or(Some(Side::Removed)),
                None => {}
            }
        }
        let in_view = end > top && start < top + body_h;
        let (glyph, tok) = match mark {
            Some(Side::Added) => ("█", Tok::DiffAdded),
            Some(_) => ("█", Tok::DiffRemoved),
            None if in_view => (theme.sym(Sym::BoxV), Tok::Muted),
            None => (" ", Tok::Dim),
        };
        vec![
            Span::styled(glyph.to_owned(), theme.fg(tok)),
            Span::raw(" "),
        ]
    }

    /// Sidebar body rows, each exactly `width` wide. `stacked` (the narrow layout, under the diff)
    /// leaves out the branch rows: the panel title already names the branch, and the few rows
    /// the stack gets belong to the files.
    fn side_column(
        &self,
        width: usize,
        body_h: usize,
        stacked: bool,
        theme: &Theme,
    ) -> Vec<Vec<Span<'static>>> {
        let muted = theme.fg(Tok::Muted);
        let bold = |tok: Tok| theme.fg(tok).add_modifier(Modifier::BOLD);
        let mut lines: Vec<Vec<Span<'static>>> = Vec::new();
        let mut cursor_line = 0usize;

        let groups: Vec<(Area, &str)> = if let Some(commit) = &self.commit {
            lines.push(vec![
                Span::styled(format!(" {}", commit.short), bold(Tok::Accent)),
                Span::styled(format!(" {}", commit.subject), bold(Tok::Text)),
            ]);
            lines.push(vec![Span::styled(
                format!(" {} · {}", commit.author, commit.date),
                muted,
            )]);
            for body in commit.body.lines() {
                lines.push(vec![Span::styled(format!(" {body}"), theme.fg(Tok::Text))]);
            }
            lines.push(Vec::new());
            vec![(Area::Commit, "Files")]
        } else {
            if !stacked {
                let branch = self
                    .branch
                    .clone()
                    .unwrap_or_else(|| "detached HEAD".to_owned());
                lines.push(vec![Span::styled(
                    format!(" {} {branch}", theme.sym(Sym::IconGit)),
                    bold(Tok::Text),
                )]);
                if let Some((sha, subject)) = &self.head {
                    lines.push(vec![Span::styled(format!(" HEAD {sha} {subject}"), muted)]);
                }
                lines.push(Vec::new());
            }
            if self.changes.is_empty() {
                lines.push(vec![Span::styled(
                    " Nothing to commit: the working tree is clean.",
                    muted,
                )]);
            }
            vec![(Area::Staged, "Staged"), (Area::Unstaged, "Changes")]
        };

        let mut row = 0usize;
        for (area, title) in groups {
            let count = self.changes.iter().filter(|c| c.area == area).count();
            // An empty "Staged (0)" or "Changes (0)" group only pushes the files down.
            if count == 0 && self.commit.is_none() {
                continue;
            }
            lines.push(vec![
                Span::raw(" "),
                chrome::label(theme, &format!("{title} ({count})")),
            ]);
            for entry in tree::flatten(&self.changes, area, &self.collapsed) {
                let selected = row == self.cursor;
                if selected {
                    cursor_line = lines.len();
                }
                lines.push(self.change_row(&entry, selected, width, theme));
                row += 1;
            }
        }

        if self.commit.is_none()
            && (!self.changes.is_empty() || self.editing || !self.message.text.is_empty())
        {
            lines.push(Vec::new());
            let title = if self.amend {
                "Commit message · amend"
            } else {
                "Commit message"
            };
            lines.push(vec![Span::raw(" "), chrome::label(theme, title)]);
            if self.message.text.is_empty() {
                let placeholder = if self.editing {
                    "  ▌"
                } else if self.changes.iter().any(|c| c.area == Area::Staged) {
                    "  c to write it"
                } else {
                    "  stage with space, then c"
                };
                if self.editing {
                    cursor_line = lines.len();
                }
                lines.push(vec![Span::styled(placeholder, muted)]);
            } else {
                let mut offset = 0;
                for line in self.message.text.split('\n') {
                    if self.editing && (offset..=offset + line.len()).contains(&self.message.cursor)
                    {
                        let mut editor = crate::ui::editor::Editor::default();
                        editor.set(line);
                        editor.move_to(self.message.cursor - offset);
                        let mut content = vec![Span::raw("  ")];
                        content.extend(editor_spans(
                            theme,
                            &editor,
                            width.saturating_sub(2),
                            false,
                        ));
                        cursor_line = lines.len();
                        lines.push(content);
                    } else {
                        lines.push(vec![Span::styled(format!("  {line}"), theme.fg(Tok::Text))]);
                    }
                    offset += line.len() + 1;
                }
            }
            if self.editing {
                lines.push(vec![Span::styled(
                    "  Ctrl+S commit · Ctrl+T amend · Ctrl+G generate",
                    muted,
                )]);
            }
        }

        let lines: Vec<Vec<Span<'static>>> = lines.into_iter().map(|l| pad(l, width)).collect();
        let max_top = lines.len().saturating_sub(body_h);
        let mut top = self.side_top.get().min(max_top);
        if cursor_line < top {
            top = cursor_line;
        } else if cursor_line >= top + body_h {
            top = cursor_line + 1 - body_h;
        }
        top = top.min(max_top);
        self.side_top.set(top);
        (0..body_h)
            .map(|i| lines.get(top + i).cloned().unwrap_or_default())
            .collect()
    }

    fn change_row(
        &self,
        entry: &Entry,
        selected: bool,
        width: usize,
        theme: &Theme,
    ) -> Vec<Span<'static>> {
        let pointer = if selected {
            theme.sym(Sym::Pointer).to_owned()
        } else {
            " ".to_owned()
        };
        let indent = "  ".repeat(entry.depth());
        let parts = match entry {
            Entry::Dir {
                name, collapsed, ..
            } => {
                let chevron = if *collapsed { "▸" } else { "▾" };
                vec![
                    Span::styled(format!("{pointer} "), theme.fg(Tok::Accent)),
                    Span::styled(format!("{indent}{chevron} "), theme.fg(Tok::Muted)),
                    Span::styled(format!("{name}/"), theme.fg(Tok::Text)),
                ]
            }
            Entry::File { index, .. } => {
                let change = &self.changes[*index];
                let (letter, tok) = kind_mark(change.kind);
                let label = match &change.orig {
                    Some(orig) => format!("{orig} → {}", change.path),
                    None => split_path(&change.path).1.to_owned(),
                };
                vec![
                    Span::styled(format!("{pointer} "), theme.fg(Tok::Accent)),
                    Span::styled(format!("{indent}{letter} "), theme.fg(tok)),
                    Span::styled(label, theme.fg(Tok::Text)),
                ]
            }
        };
        if selected && self.focus == Focus::Sidebar {
            return chrome::selected_row(theme, parts, width).spans;
        }
        pad(parts, width)
    }
}

// ---- rendering helpers ----

fn pad(spans: Vec<Span<'static>>, width: usize) -> Vec<Span<'static>> {
    filled(spans, width, Style::default()).spans
}

fn skip_chars(text: &str, count: usize) -> String {
    text.chars().skip(count).collect()
}

fn sign(side: Side) -> char {
    match side {
        Side::Added => '+',
        Side::Removed => '-',
        Side::Context => ' ',
    }
}

fn side_tok(side: Side) -> Tok {
    match side {
        Side::Added => Tok::DiffAdded,
        Side::Removed => Tok::DiffRemoved,
        Side::Context => Tok::Text,
    }
}

fn num_cell(num: Option<u32>) -> String {
    num.map_or_else(|| "    ".to_owned(), |n| format!("{n:>4}"))
}

fn inline_spans(row: &Row, hscroll: usize, theme: &Theme) -> Vec<Span<'static>> {
    match &row.kind {
        // One cell of margin, like every other panel row.
        RowKind::Meta(text) => vec![Span::styled(
            format!(" {}", skip_chars(text, hscroll)),
            theme.fg(Tok::Muted),
        )],
        RowKind::Hunk(text) => vec![Span::styled(
            format!(" {}", skip_chars(text, hscroll)),
            theme.fg(Tok::Accent),
        )],
        RowKind::Line {
            side,
            old,
            new,
            text,
        } => vec![
            Span::styled(
                format!("{} {} ", num_cell(*old), num_cell(*new)),
                theme.fg(Tok::Dim),
            ),
            Span::styled(
                format!("{} {}", sign(*side), skip_chars(text, hscroll)),
                theme.fg(side_tok(*side)),
            ),
        ],
        RowKind::Pair { .. } => Vec::new(),
    }
}

fn cell_spans(col: Option<&Col>, hscroll: usize, theme: &Theme) -> Vec<Span<'static>> {
    match col {
        None => Vec::new(),
        Some(col) => vec![
            Span::styled(format!("{:>4} ", col.num), theme.fg(Tok::Dim)),
            Span::styled(
                format!("{} {}", sign(col.side), skip_chars(&col.text, hscroll)),
                theme.fg(side_tok(col.side)),
            ),
        ],
    }
}

fn split_spans(row: &Row, width: usize, hscroll: usize, theme: &Theme) -> Vec<Span<'static>> {
    match &row.kind {
        RowKind::Pair { left, right } => {
            let left_w = width.saturating_sub(1) / 2;
            let right_w = width.saturating_sub(1 + left_w);
            let mut spans = pad(cell_spans(left.as_ref(), hscroll, theme), left_w);
            spans.push(Span::styled("│", theme.fg(Tok::BorderMuted)));
            spans.extend(pad(cell_spans(right.as_ref(), hscroll, theme), right_w));
            spans
        }
        _ => inline_spans(row, hscroll, theme),
    }
}

/// One side of a wrapped split row, `width` columns wide. The line number and sign show on the
/// first visual line only; continuation lines keep the gutter blank.
fn wrapped_cell(
    col: Option<&Col>,
    first: bool,
    text: String,
    width: usize,
    theme: &Theme,
) -> Vec<Span<'static>> {
    let Some(col) = col else {
        return pad(Vec::new(), width);
    };
    let mut spans = if first {
        vec![
            Span::styled(format!("{:>4} ", col.num), theme.fg(Tok::Dim)),
            Span::styled(format!("{} ", sign(col.side)), theme.fg(side_tok(col.side))),
        ]
    } else {
        vec![Span::raw(" ".repeat(view::CELL_GUTTER))]
    };
    spans.push(Span::styled(text, theme.fg(side_tok(col.side))));
    pad(spans, width)
}

fn row_mark(row: &Row) -> Option<Side> {
    match &row.kind {
        RowKind::Line {
            side: Side::Context,
            ..
        } => None,
        RowKind::Line { side, .. } => Some(*side),
        RowKind::Pair { left, right } => match (left, right) {
            (
                _,
                Some(Col {
                    side: Side::Added, ..
                }),
            ) => Some(Side::Added),
            (
                Some(Col {
                    side: Side::Removed,
                    ..
                }),
                _,
            ) => Some(Side::Removed),
            _ => None,
        },
        _ => None,
    }
}

fn kind_mark(kind: Kind) -> (&'static str, Tok) {
    match kind {
        Kind::Modified => ("M", Tok::Warning),
        Kind::Added => ("A", Tok::Success),
        Kind::Deleted => ("D", Tok::Error),
        Kind::Renamed => ("R", Tok::Accent),
        Kind::Untracked => ("?", Tok::Muted),
        Kind::Conflicted => ("U", Tok::Error),
    }
}

fn area_label(change: &Change, pinned: bool) -> &'static str {
    if pinned {
        return "commit";
    }
    match (change.area, change.kind) {
        (Area::Staged, _) => "staged",
        (_, Kind::Untracked) => "untracked",
        (_, Kind::Conflicted) => "conflicted",
        _ => "unstaged",
    }
}
