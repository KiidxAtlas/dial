//! Global keyboard shortcuts: browse/search the live keymap and edit textual chord tokens.
//! Persistence and validation belong to the controller; an edit stays open until `settled` succeeds.
use super::panel_keys::{Edge, list_move};
use super::{
    DrawCtx, OverlayEvent,
    widgets::{
        editor_spans, filled, hint, hint_line, pair_label, panel, pressed, scroll_cell, typed_char,
    },
};
use crate::ui::{
    chrome::Section,
    editor::Editor,
    keys::{Action, Chord, Keymap},
    text,
    theme::{Sym, Tok},
};
use crossterm::event::{Event, KeyCode};
use ratatui::{
    Frame,
    style::{Modifier, Style},
    text::{Line, Span},
};

pub struct ShortcutOverlay {
    panel_keys: super::panel_keys::PanelKeys,
    search: Editor,
    cursor: usize,
    scroll: usize,
    page: usize,
    edit: Option<(Action, Editor)>,
    /// While editing: the next key pressed is written into the chord field.
    recording: bool,
    message: Option<(String, bool)>,
    /// Pins whether the terminal reports enhanced keys (tests); `None` reads the live state.
    keyboard_enhanced: Option<bool>,
}

/// Display strings are also valid input tokens, including `Ctrl+,`, `Space` and `Plus`.
fn chords(keys: &Keymap, action: Action) -> String {
    keys.chords(action)
        .iter()
        .map(|chord| chord.display())
        .collect::<Vec<_>>()
        .join(" ")
}

impl ShortcutOverlay {
    pub fn new() -> Self {
        Self {
            panel_keys: Default::default(),
            search: Editor::default(),
            cursor: 0,
            scroll: 0,
            page: 8,
            edit: None,
            recording: false,
            message: None,
            keyboard_enhanced: None,
        }
    }

    /// Says so when this terminal may send `chord` as another key.
    fn terminal_limit(&self, chord: &Chord) -> Option<String> {
        let enhanced = self
            .keyboard_enhanced
            .unwrap_or_else(crate::ui::term::reports_key_releases);
        (!enhanced && chord.needs_enhancement())
            .then(|| format!(" {} may not reach Dial in this terminal.", chord.display()))
    }

    fn rows(&self, keys: &Keymap) -> Vec<Action> {
        let query = self.search.text.to_lowercase();
        Action::ALL
            .iter()
            .copied()
            .filter(|&action| {
                let effective = chords(keys, action);
                let haystack = format!(
                    "{} {} {} {} {}",
                    action.describe(),
                    action.id(),
                    action.group(),
                    if effective.is_empty() {
                        "Disabled"
                    } else {
                        &effective
                    },
                    if keys.is_customized(action) {
                        "customized"
                    } else {
                        "default"
                    }
                )
                .to_lowercase();
                query.split_whitespace().all(|word| haystack.contains(word))
            })
            .collect()
    }

    pub fn settled(&mut self, result: Result<String, String>) {
        self.message = Some(match result {
            Ok(message) => {
                self.edit = None;
                self.recording = false;
                (text::one_line(&message), true)
            }
            Err(message) => (text::one_line(&message), false),
        });
    }

    pub fn handle(&mut self, event: &Event, keys: &Keymap) -> OverlayEvent {
        if self.panel_keys.handle_key(event, keys, true) {
            return OverlayEvent::None;
        }
        if let Event::Paste(value) = event {
            self.message = None;
            let value = text::one_line(value);
            if let Some((_, editor)) = &mut self.edit {
                editor.insert(&value);
            } else {
                self.search.insert(&value);
                self.cursor = 0;
                self.scroll = 0;
            }
            return OverlayEvent::None;
        }
        let Event::Key(key) = event else {
            return OverlayEvent::None;
        };
        if !pressed(key) {
            return OverlayEvent::None;
        }
        if self.recording
            && self.edit.is_some()
            && super::panel_keys::matches(keys, Action::SelectCancel, key)
        {
            // Esc leaves recording (type `Esc` to bind it); a second Esc leaves the editor.
            self.recording = false;
            self.message = None;
            return OverlayEvent::None;
        }
        if self.recording && self.edit.is_some() {
            let Some(chord) = Chord::from_key(key) else {
                self.message = Some((
                    "Cannot bind that key; press another key or Esc".into(),
                    false,
                ));
                return OverlayEvent::None;
            };
            self.recording = false;
            if let Some((_, editor)) = &mut self.edit {
                let separator = if editor.text.trim().is_empty() {
                    ""
                } else {
                    " "
                };
                let text = format!("{}{separator}{}", editor.text.trim_end(), chord.display());
                editor.set(&text);
            }
            self.message = Some((format!("Recorded {}", chord.display()), true));
            return OverlayEvent::None;
        }
        if super::panel_keys::matches(keys, Action::SelectCancel, key) {
            self.message = None;
            self.recording = false;
            if self.edit.take().is_some() {
                return OverlayEvent::None;
            }
            if !self.search.text.is_empty() {
                self.search.set("");
                self.cursor = 0;
                self.scroll = 0;
                return OverlayEvent::None;
            }
            return OverlayEvent::Close;
        }
        if let Some((action, editor)) = &mut self.edit {
            if keys.matches(Action::SelectConfirm, key) {
                self.message = None;
                return OverlayEvent::Rebind {
                    action: *action,
                    chords: editor.text.split_whitespace().map(str::to_owned).collect(),
                };
            }
            if keys.matches(Action::SectionNext, key) {
                self.recording = true;
                self.message = Some(("Press the key to record…".into(), true));
                return OverlayEvent::None;
            }
            if editor.key_with(*key, keys) {
                self.message = None;
            }
            return OverlayEvent::None;
        }
        let rows = self.rows(keys);
        self.cursor = self.cursor.min(rows.len().saturating_sub(1));
        if let Some(cursor) = list_move(keys, key, self.cursor, rows.len(), self.page, Edge::Stop) {
            self.cursor = cursor;
        } else if self.search.text.is_empty() && key.code == KeyCode::Home {
            self.cursor = 0;
        } else if self.search.text.is_empty() && key.code == KeyCode::End {
            self.cursor = rows.len().saturating_sub(1);
        } else if keys.matches(Action::SelectConfirm, key) {
            if let Some(&action) = rows.get(self.cursor) {
                let mut editor = Editor::default();
                editor.set(&chords(keys, action));
                self.edit = Some((action, editor));
            }
        } else if key.code == KeyCode::Delete && self.search.cursor == self.search.text.len() {
            // Forward-delete has nothing to remove at the end of the search, so Delete restores
            // the selected action there; elsewhere in the query it edits the search text.
            if let Some(&action) = rows.get(self.cursor) {
                if !keys.is_customized(action) {
                    // Nothing to restore: say so instead of saving an identical keymap.
                    self.message = Some(("Already using the default keys".into(), true));
                    return OverlayEvent::None;
                }
                self.message = None;
                return OverlayEvent::Rebind {
                    action,
                    chords: action.defaults().iter().map(|s| (*s).to_owned()).collect(),
                };
            }
        } else if let Some(c) = typed_char(key) {
            self.search.insert(&c.to_string());
            self.cursor = 0;
            self.scroll = 0;
        } else if self.search.key_with(*key, keys) {
            self.cursor = 0;
            self.scroll = 0;
        }
        self.message = None;
        OverlayEvent::None
    }

    pub fn draw(&mut self, frame: &mut Frame, ctx: &DrawCtx) {
        if self.panel_keys.open() {
            self.panel_keys.set_footer(self.hints(ctx.keys, None));
            let (notes, movement) = if self.recording {
                (
                    "Press a key to add it to the field. To bind Esc, type its name instead.",
                    Vec::new(),
                )
            } else if self.edit.is_some() {
                (
                    "Separate chords with spaces. Leave the field empty to disable a shortcut. Confirm and cancel cannot be disabled. Saving checks for conflicts and updates config.toml [keys] globally.",
                    Vec::new(),
                )
            } else {
                (
                    "Type to filter by action, group or key. Esc clears a search first.",
                    super::panel_keys::PanelKeys::movement_rows(ctx.keys),
                )
            };
            self.panel_keys
                .draw_sheet(frame, ctx, "Keyboard shortcuts", notes, movement);
            return;
        }
        panel(
            frame,
            ctx.theme,
            Section::Dial,
            "Keyboard shortcuts",
            "global only",
            |w, h| self.compose(w, h, ctx),
        );
    }

    fn compose(&mut self, width: u16, height: u16, ctx: &DrawCtx) -> Vec<Line<'static>> {
        let (w, h) = (usize::from(width), usize::from(height));
        if w == 0 || h == 0 {
            return Vec::new();
        }
        let theme = ctx.theme;
        let line = |value: String, tok| {
            filled(
                vec![Span::styled(value, theme.fg(tok))],
                w,
                Style::default(),
            )
        };
        let wrapped = |value: String, tok| {
            text::wrap_words(&value, w)
                .into_iter()
                .map(move |row| line(row, tok))
        };
        let mut out = Vec::new();
        if let Some((action, editor)) = &self.edit {
            let mut spans = vec![Span::styled(" Chords: ", theme.fg(Tok::Accent))];
            spans.extend(editor_spans(theme, editor, w.saturating_sub(9), false));
            out.push(filled(spans, w, Style::default()));
            let mut wrap = |message: String, tok| {
                let room = h.saturating_sub(out.len() + 1);
                if room > 0 {
                    out.extend(wrapped(message, tok).take(room));
                }
            };
            // Directly under the field, so short screens keep them.
            for chord in editor
                .text
                .split_whitespace()
                .filter_map(|token| Chord::parse(token).ok())
            {
                if let Some(other) = ctx.keys.conflict(*action, &chord) {
                    wrap(
                        format!(
                            " {} is used by \"{}\". Edit that action first.",
                            chord.display(),
                            other.describe()
                        ),
                        Tok::Error,
                    );
                }
                if let Some(limit) = self.terminal_limit(&chord) {
                    wrap(limit, Tok::Warning);
                }
            }
            wrap(format!(" {}", action.describe()), Tok::Text);
            wrap(format!(" {} [{}]", action.id(), action.group()), Tok::Muted);
            wrap(
                format!(" Defaults: {}", action.defaults().join(" ")),
                Tok::Muted,
            );
            wrap(
                " Separate chords with spaces; empty disables.".into(),
                Tok::Muted,
            );
            wrap(
                " Saved in config.toml [keys]. No project override.".into(),
                Tok::Muted,
            );
            for (chord, by) in ctx.keys.shadowed(*action) {
                wrap(
                    format!(
                        " {} is taken by \"{}\" in the composer.",
                        chord.display(),
                        by.describe()
                    ),
                    Tok::Warning,
                );
            }
            wrap(
                " Conflicts are rejected. Confirm and cancel cannot be disabled.".into(),
                Tok::Muted,
            );
        } else {
            let spans = super::widgets::search_field(
                theme,
                &self.search.text,
                self.search.cursor,
                "type an action, key or group",
                w,
            );
            out.push(filled(spans, w, Style::default()));
            let rows = self.rows(ctx.keys);
            self.cursor = self.cursor.min(rows.len().saturating_sub(1));
            let mut details = Vec::new();
            if let Some(&action) = rows.get(self.cursor) {
                let dot = theme.sym(Sym::Dot);
                let state = if ctx.keys.is_customized(action) {
                    "customized"
                } else {
                    "default keys"
                };
                details.extend(wrapped(
                    format!(" {} {dot} {state} {dot} {}", action.group(), action.id()),
                    Tok::Muted,
                ));
                details.extend(wrapped(format!(" {}", action.describe()), Tok::Text));
                let effective = chords(ctx.keys, action);
                let effective = if effective.is_empty() {
                    "Disabled"
                } else {
                    &effective
                };
                details.extend(wrapped(format!(" Effective: {effective}"), Tok::Accent).take(h));
                details.extend(wrapped(
                    format!(" Defaults: {}", action.defaults().join(" ")),
                    Tok::Muted,
                ));
                for (chord, by) in ctx.keys.shadowed(action) {
                    details.extend(wrapped(
                        format!(
                            " {} is taken by \"{}\" in the composer.",
                            chord.display(),
                            by.describe()
                        ),
                        Tok::Warning,
                    ));
                }
                for chord in ctx.keys.chords(action) {
                    if let Some(limit) = self.terminal_limit(chord) {
                        details.extend(wrapped(limit, Tok::Warning));
                    }
                }
            }
            // Reserve the search, footer and at least one result, even when details wrap.
            let list_h = h
                .saturating_sub(details.len() + 2 + usize::from(self.message.is_some()))
                .max(1)
                .min(h.saturating_sub(1));
            if rows.is_empty() {
                out.extend(super::widgets::empty_rows(
                    theme,
                    "No matching shortcuts. Clear search to see all actions.",
                    w,
                    list_h,
                ));
            }
            self.page = list_h.max(1);
            self.scroll =
                crate::ui::chrome::keep_in_view(self.cursor, self.scroll, list_h, rows.len());
            for (row, &action) in rows.iter().skip(self.scroll).take(list_h).enumerate() {
                let index = self.scroll + row;
                let selected = index == self.cursor;
                let fill = if selected {
                    theme.bg(Tok::SelectedBg).add_modifier(Modifier::BOLD)
                } else {
                    Style::default()
                };
                let effective = chords(ctx.keys, action);
                let effective = if effective.is_empty() {
                    "Disabled"
                } else {
                    &effective
                };
                let prefix = format!(
                    " {}{} ",
                    if selected {
                        theme.sym(Sym::Pointer)
                    } else {
                        " "
                    },
                    if ctx.keys.is_customized(action) {
                        "*"
                    } else {
                        " "
                    }
                );
                // On narrow terminals the selected row's details retain its group and state.
                let group = if w >= 88 {
                    format!(" {}", text::pad(action.group(), 11))
                } else {
                    String::new()
                };
                let key_w = (w / 3).min(27);
                let description_w =
                    w.saturating_sub(text::width(&prefix) + key_w + text::width(&group) + 2);
                let description = text::pad(
                    &text::ellipsize(action.describe(), description_w, theme.ascii()),
                    description_w,
                );
                let mut spans = vec![
                    Span::styled(prefix, theme.fg(Tok::Accent).patch(fill)),
                    Span::styled(description, theme.fg(Tok::Text).patch(fill)),
                    Span::styled(
                        format!(
                            " {}",
                            text::pad(&text::ellipsize(effective, key_w, theme.ascii()), key_w)
                        ),
                        theme.fg(Tok::Accent).patch(fill),
                    ),
                    Span::styled(group, theme.fg(Tok::Muted).patch(fill)),
                ];
                spans.push(scroll_cell(theme, row, list_h, rows.len(), self.scroll));
                out.push(filled(spans, w, fill));
            }
            if !rows.is_empty() {
                out.resize(1 + list_h, Line::default());
                out.extend(details);
            }
        }
        let room = h.saturating_sub(1);
        if let Some((message, ok)) = &self.message {
            let feedback = wrapped(
                format!(" {message}"),
                if *ok { Tok::Success } else { Tok::Error },
            )
            .take(room.saturating_sub(1))
            .collect::<Vec<_>>();
            out.truncate(room - feedback.len());
            out.extend(feedback);
        }
        out.resize(room, Line::default());
        let hints = self.hints(ctx.keys, Some(w));
        out.push(filled(
            hint_line(theme, &hints, w).spans,
            w,
            Style::default(),
        ));
        out
    }

    /// A footer has a width; the full key sheet lists movement and search separately.
    fn hints(&self, keys: &Keymap, footer_width: Option<usize>) -> Vec<String> {
        let compact = footer_width.is_some_and(|w| w < 36);
        if self.recording {
            return vec!["Esc stop recording".into()];
        }
        if self.edit.is_some() {
            vec![
                hint(
                    keys,
                    Action::SelectConfirm,
                    if compact { "save" } else { "save globally" },
                ),
                if compact {
                    String::new()
                } else {
                    hint(keys, Action::SectionNext, "record key")
                },
                if compact {
                    "F1".into()
                } else {
                    "F1 keys".into()
                },
                hint(keys, Action::SelectCancel, "cancel"),
            ]
        } else {
            let movement = pair_label(keys, Action::SelectUp, Action::SelectDown);
            let rows = self.rows(keys);
            let selected = rows.get(self.cursor).copied();
            vec![
                if selected.is_some() {
                    hint(keys, Action::SelectConfirm, "edit")
                } else {
                    String::new()
                },
                if footer_width.is_none() || movement.is_empty() || selected.is_none() {
                    String::new()
                } else {
                    format!("{movement} move")
                },
                if footer_width.is_some() {
                    "type to search".into()
                } else {
                    String::new()
                },
                // Restoring is only offered where it would change something.
                if selected.is_some_and(|action| keys.is_customized(action))
                    && self.search.cursor == self.search.text.len()
                {
                    "Delete restore defaults".into()
                } else {
                    String::new()
                },
                "F1 keys".into(),
                hint(
                    keys,
                    Action::SelectCancel,
                    if self.search.text.is_empty() {
                        "close"
                    } else {
                        "clear search"
                    },
                ),
            ]
        }
    }
}

impl Default for ShortcutOverlay {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests;
