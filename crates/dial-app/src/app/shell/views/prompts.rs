//! Asking the user a question from inside a turn, with optional cancellation.
//!
//! A question has two focus states. Choices own the keyboard: letters are hotkeys and Enter
//! answers. The composer draft owns the keyboard while it has focus, so typing never approves
//! anything. A non-empty draft starts with focus, and Tab hands focus between the two in every
//! prompt. Answers typed before a prompt was visible never answer it: keys already queued are
//! parked, and Enter/hotkeys are ignored for [`TYPE_AHEAD_GUARD`] after the prompt first paints.
//! Esc cancels the prompt (an approval is denied); the stop key also stops the running turn.

use crate::app::panel::{
    CHECK_REVIEW_PANEL, PanelView, RECOVERY_PANEL, panel_body_limit, panel_body_lines,
    panel_has_room, panel_inner, panel_rows_window, panel_scroll,
};
use crate::app::shell::{Shell, TICK};
use crate::ui::composer::ComposerEvent;
use crate::ui::input::{poll, read};
use crate::ui::keys::Action;
use crate::ui::term_state::Prompt;
use crate::ui::text;
use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use std::time::{Duration, Instant};

/// How long after a prompt first paints Enter and answer hotkeys are ignored, so keys typed for
/// the composer just before the prompt appeared cannot answer it.
pub(in crate::app) const TYPE_AHEAD_GUARD: Duration = Duration::from_millis(350);

/// Type-ahead protection shared by every in-turn prompt (choices, questions dialog, ask_user).
#[derive(Default)]
pub(in crate::app) struct TypeAhead {
    shown: Option<Instant>,
}

impl TypeAhead {
    /// Record the first paint; later paints keep the original time.
    pub(in crate::app) fn painted(&mut self, now: Instant) {
        self.shown.get_or_insert(now);
    }

    /// Whether `key` would answer the prompt and arrived too soon after it became visible.
    /// Navigation, paging, focus changes and cancellation are never blocked.
    pub(in crate::app) fn blocks(&self, key: &KeyEvent, now: Instant) -> bool {
        let answers = match key.code {
            KeyCode::Enter => true,
            KeyCode::Char(_) => !key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT),
            _ => false,
        };
        answers && !self.ready(now)
    }

    pub(in crate::app) fn ready(&self, now: Instant) -> bool {
        self.shown
            .is_some_and(|shown| now.saturating_duration_since(shown) >= TYPE_AHEAD_GUARD)
    }
}

/// The key that stops the running turn from inside a prompt. Esc stays "cancel this prompt"
/// even when the interrupt is rebound to it.
pub(in crate::app) fn stop_key(keys: &crate::ui::keys::Keymap, key: &KeyEvent) -> bool {
    key.kind != KeyEventKind::Release
        && key.code != KeyCode::Esc
        && ((key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL))
            || keys.matches(Action::Interrupt, key))
}

/// The key that stops the running turn while no prompt is open: [`stop_key`], or an Esc bound to
/// the interrupt (the default) once `nothing_to_close` says menus, search, choosers and panels have
/// no Esc left to consume. Like the composer, a rebound interrupt without Esc never stops on Esc.
pub(in crate::app) fn turn_stop_key(
    keys: &crate::ui::keys::Keymap,
    key: &KeyEvent,
    nothing_to_close: bool,
) -> bool {
    stop_key(keys, key)
        || (nothing_to_close
            && key.kind != KeyEventKind::Release
            && key.code == KeyCode::Esc
            && keys.matches(Action::Interrupt, key))
}

/// Where keystrokes go while a question is open.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum Focus {
    Choices,
    Draft,
}

/// What one key did while the draft had focus.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum DraftStep {
    Stay,
    Choices,
    Cancel,
}

pub(in crate::app) const ATTENTION_HINT: &str =
    "F6 check workers, jobs and todos (this prompt stays open)";

pub(in crate::app) fn attention_key(key: &KeyEvent) -> bool {
    key.kind != KeyEventKind::Release && key.code == KeyCode::F(6) && key.modifiers.is_empty()
}

#[derive(Debug, PartialEq, Eq)]
pub(in crate::app) enum AttentionExit {
    Returned,
    Cancelled,
    Disconnected,
}

/// This reducer has no command, answer or draft channel. All inspector input is consumed.
#[derive(Default)]
struct AttentionView {
    offset: usize,
}

impl AttentionView {
    fn event(
        &mut self,
        event: &Event,
        keys: &crate::ui::keys::Keymap,
        lines: usize,
        visible: usize,
    ) -> Option<AttentionExit> {
        let Event::Key(key) = event else {
            return None;
        };
        if key.kind == KeyEventKind::Release {
            return None;
        }
        if attention_key(key) || key.code == KeyCode::Esc {
            return Some(AttentionExit::Returned);
        }
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            return Some(AttentionExit::Cancelled);
        }
        let down = keys.matches(Action::SelectPageDown, key);
        if down || keys.matches(Action::SelectPageUp, key) {
            self.offset = panel_scroll(self.offset, lines, visible, down);
        }
        None
    }
}

impl Shell {
    // ----- asking the user ------------------------------------------------------------------

    /// Frozen observed data, not another Activity controller. Action values are deliberately
    /// discarded; this view can only return to its still-owned prompt or cancel it.
    fn modal_attention_text(&self, title: &str, body: &str) -> String {
        let workers = crate::ui::subagent_model::HubSnapshot {
            agents: self.workers.agents().to_vec(),
            ..Default::default()
        };
        let jobs = self
            .background_control
            .as_ref()
            .and_then(|control| control.jobs_view(None))
            .map(|view| crate::app::overlay::job_rows(view.jobs));
        let failure = self
            .model_downloads
            .as_ref()
            .and_then(|downloads| downloads.borrow().last_failure().cloned());
        let projection = crate::app::overlay::activity::attention_choices_with_context(
            &workers,
            jobs.as_deref().unwrap_or_default(),
            Some(&self.status),
            Some(&self.todo),
            failure.as_ref(),
            self.last_setup_failure.as_ref(),
        );
        let mut text = format!(
            "F6 / Esc: Return to original prompt · Ctrl+C: cancel original prompt\nRead-only frozen snapshot. Enter, approval letters and paste do nothing.\n\nMain prompt · waiting for you\n{title}\n{body}"
        );
        text.push_str(&format!("\n\nSources · Workers: last observed ({}). Processes: {}. Downloads: {}. Main answer and todos: observed.",
            workers.agents.len(),
            if jobs.is_some() { "observed" } else { "unavailable" },
            if self.model_downloads.is_some() { "observed" } else { "unavailable" }));
        for item in projection.items {
            text.push_str(&format!("\n\n{}\n{}", item.label, item.detail));
        }
        text.push_str("\n\nWorker data is last observed, not refreshed here. Missing snapshots are not an all-clear. Return to the original prompt before operating any owner.");
        text
    }

    pub(in crate::app) fn inspect_modal_attention(
        &mut self,
        title: &str,
        body: &str,
        mut cancelled: impl FnMut() -> bool,
    ) -> AttentionExit {
        let body = self.modal_attention_text(title, body);
        let mut view = AttentionView::default();
        loop {
            if cancelled() {
                return AttentionExit::Cancelled;
            }
            let (cols, height) = self.term.size();
            let available = height.saturating_sub(6) as usize;
            let rows = panel_rows_window(
                self.themes.current(),
                cols,
                available,
                PanelView {
                    title: "Attention · read-only · F6/Esc returns to prompt",
                    body: &body,
                    options: &[],
                    selected: 0,
                    offset: view.offset,
                },
            );
            if self.paint(Some(rows)).is_err() {
                return AttentionExit::Disconnected;
            }
            match poll(TICK) {
                Ok(false) => continue,
                Err(_) => return AttentionExit::Disconnected,
                Ok(true) => {}
            }
            let event = match read() {
                Ok(event) => event,
                Err(_) => return AttentionExit::Disconnected,
            };
            if cancelled() {
                return AttentionExit::Cancelled;
            }
            if matches!(event, Event::Resize(..)) {
                self.term.on_resize();
            }
            let lines = text::wrap_words(&text::sanitize(&body), panel_inner(cols)).len();
            let visible = panel_body_limit(0, available);
            if let Some(exit) = view.event(&event, &self.keys, lines, visible) {
                return exit;
            }
        }
    }

    /// Keep draft-only consent across bridges and turns, but not across app launches.
    pub(in crate::app) fn review_turn_draft(
        &mut self,
        cancel: &std::sync::atomic::AtomicBool,
        ask: impl FnOnce(&mut Self) -> Option<usize>,
    ) -> bool {
        use std::sync::atomic::Ordering;

        if cancel.load(Ordering::Acquire) {
            return false;
        }
        if self.accept_all_turn_drafts {
            return true;
        }
        let choice = ask(self);
        if cancel.load(Ordering::Acquire) {
            return false;
        }
        match choice {
            Some(0) => true,
            Some(1) => {
                self.accept_all_turn_drafts = true;
                true
            }
            _ => false,
        }
    }

    /// Keys typed before a question appeared must not answer it. Text keeps editing the draft;
    /// the stop key is reported (`true`) so the caller can stop the turn at once; anything else
    /// (Enter, shortcuts, navigation) is dropped rather than replayed after the prompt, where it
    /// could submit a new turn.
    pub(in crate::app) fn park_pending_input(&mut self) -> bool {
        let mut stop = false;
        while matches!(poll(std::time::Duration::ZERO), Ok(true)) {
            match read() {
                Ok(Event::Paste(text)) => self.composer_paste(&text),
                Ok(Event::Key(key)) if stop_key(&self.keys, &key) => stop = true,
                Ok(Event::Key(key))
                    if key.kind != KeyEventKind::Release
                        && (key.modifiers - KeyModifiers::SHIFT).is_empty()
                        && matches!(
                            key.code,
                            KeyCode::Char(_)
                                | KeyCode::Backspace
                                | KeyCode::Delete
                                | KeyCode::Left
                                | KeyCode::Right
                                | KeyCode::Home
                                | KeyCode::End
                        ) =>
                {
                    self.draft_key(key);
                }
                Ok(Event::Resize(..)) => self.term.on_resize(),
                Ok(_) => {}
                Err(_) => break,
            }
        }
        stop
    }

    /// A modal choice drawn in place of the composer. `None` means the user cancelled.
    pub(in crate::app) fn ask(
        &mut self,
        title: &str,
        body: &str,
        options: &[(&str, char)],
    ) -> Option<usize> {
        self.ask_selected(title, body, options, 0)
    }

    /// Same modal safety and draft routing, with an existing list selection restored.
    pub(in crate::app) fn ask_selected(
        &mut self,
        title: &str,
        body: &str,
        options: &[(&str, char)],
        selected: usize,
    ) -> Option<usize> {
        self.ask_with_selection(Prompt::Question, title, body, options, None, selected)
    }

    pub(in crate::app) fn ask_with_cancel(
        &mut self,
        prompt: Prompt,
        title: &str,
        body: &str,
        options: &[(&str, char)],
        cancel: Option<&std::sync::atomic::AtomicBool>,
    ) -> Option<usize> {
        self.ask_with_selection(prompt, title, body, options, cancel, 0)
    }

    fn ask_with_selection(
        &mut self,
        prompt: Prompt,
        title: &str,
        body: &str,
        options: &[(&str, char)],
        cancel: Option<&std::sync::atomic::AtomicBool>,
        selected: usize,
    ) -> Option<usize> {
        if options.is_empty() {
            return None;
        }
        if self.park_pending_input() {
            // The stop key was pressed before the prompt appeared: stop, never answer.
            if let Some(flag) = cancel {
                flag.store(true, std::sync::atomic::Ordering::Release);
            }
            return None;
        }
        if prompt == Prompt::Approval && self.ui.notify {
            crate::ui::termcaps::notify(
                crate::ui::termcaps::NotifyKind::Question,
                "Dial",
                "Approval is needed",
                &self.session_id,
            );
        }
        // The terminal tab shows that Dial waits for an answer while the panel is up.
        let was_waiting = self.awaiting_user.replace(prompt);
        // Writable collab guests may answer questions when the host allows it; approvals never.
        let remote = if prompt == Prompt::Question {
            let labels: Vec<&str> = options.iter().map(|(label, _)| *label).collect();
            crate::collab::room::offer_question(title, body, &labels)
        } else {
            None
        };
        let answer = self.ask_loop(title, body, options, cancel, selected, remote);
        if let Some(id) = remote {
            crate::collab::room::close_question(id);
        }
        self.awaiting_user = was_waiting;
        answer
    }

    fn ask_loop(
        &mut self,
        title: &str,
        body: &str,
        options: &[(&str, char)],
        cancel: Option<&std::sync::atomic::AtomicBool>,
        selected: usize,
        remote: Option<u64>,
    ) -> Option<usize> {
        let mut body_offset = 0usize;
        let mut selected = selected.min(options.len().saturating_sub(1));
        let mut show_raw = false;
        let mut focus = self.initial_focus();
        let mut guard = TypeAhead::default();
        let mut check_save_shown = false;
        // Ctrl+C (the stop key) denies like Esc and also stops the running turn.
        let stop = |flag: Option<&std::sync::atomic::AtomicBool>| {
            if let Some(flag) = flag {
                flag.store(true, std::sync::atomic::Ordering::Release);
            }
            None
        };
        loop {
            if cancel.is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Acquire)) {
                return None;
            }
            let mut shown = if title == RECOVERY_PANEL {
                format!(
                    "{}\n\n{} {}",
                    crate::ui::recovery::panel_text(body, show_raw),
                    self.keys.label(Action::ToolsExpand),
                    if show_raw {
                        "to hide details"
                    } else {
                        "for details"
                    }
                )
            } else {
                body.to_owned()
            };
            // The action leads; the Attention hint follows it instead of pushing it down.
            shown = format!("{shown}\n\n{ATTENTION_HINT}");
            if let Some(note) = self.draft_note(focus) {
                shown = format!("{shown}\n\n{note}");
            }
            let (cols, height) = self.term.size();
            // Project checks contain executable settings. Page through their complete literal
            // review before enabling Save; cancellation never requires paging.
            let check_review_complete = title != CHECK_REVIEW_PANEL
                || body_offset + panel_body_limit(options.len(), height.saturating_sub(6) as usize)
                    >= panel_body_lines(self.themes.current(), title, &shown, panel_inner(cols))
                        .len();
            let check_panel = title == CHECK_REVIEW_PANEL;
            let check_save_ready = check_review_complete && guard.ready(Instant::now());
            let mut disabled_options = Vec::new();
            let shown_options = if check_panel && !check_save_ready {
                disabled_options.extend_from_slice(options);
                disabled_options[0] = (
                    if check_review_complete {
                        "Waiting to arm Save"
                    } else {
                        "Page down to review"
                    },
                    ' ',
                );
                &disabled_options
            } else {
                options
            };
            let rows = panel_rows_window(
                self.themes.current(),
                cols,
                height.saturating_sub(6) as usize,
                PanelView {
                    title,
                    body: &shown,
                    options: shown_options,
                    selected,
                    offset: body_offset,
                },
            );
            if check_panel
                && !check_save_shown
                && check_save_ready
                && self.term.output_backlogged()
                && self.term.flush_output().is_err()
            {
                return None;
            }
            if self.paint(Some(rows)).is_err() {
                return None;
            }
            if check_panel {
                if check_save_ready && !check_save_shown && self.term.flush_output().is_err() {
                    return None;
                }
                check_save_shown = check_save_ready;
            }
            guard.painted(Instant::now());
            if !poll(TICK).ok()? {
                if let Some(id) = remote {
                    let (answer, notices) = crate::collab::room::take_question_answer(id);
                    for notice in notices {
                        self.notify(
                            crate::ui::overlay::inbox::Category::General,
                            "Collab",
                            notice,
                        );
                    }
                    if let Some((index, guest)) = answer.filter(|(index, _)| *index < options.len())
                    {
                        self.note(
                            "Collab",
                            format!("{guest} answered “{}”: {}", title, options[index].0),
                        );
                        return Some(index);
                    }
                }
                continue;
            }
            match read() {
                Ok(Event::Key(key)) if key.kind != KeyEventKind::Release => {
                    if attention_key(&key) {
                        match self.inspect_modal_attention(title, &shown, || {
                            cancel
                                .is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Acquire))
                        }) {
                            AttentionExit::Returned => continue,
                            AttentionExit::Cancelled | AttentionExit::Disconnected => return None,
                        }
                    }
                    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
                    if !panel_has_room(cols, height.saturating_sub(6) as usize) {
                        // A tiny viewport cannot show what a confirmation would authorize. Keep
                        // cancellation available, but never act on Enter or an approval hotkey.
                        if stop_key(&self.keys, &key) {
                            return stop(cancel);
                        }
                        if self.keys.matches(Action::Dismiss, &key) || key.code == KeyCode::Esc {
                            return None;
                        }
                        continue;
                    }
                    // Page by the body rows actually visible, keeping one row of overlap, so a short
                    // terminal never skips details the user has not seen. Paging works in both focuses.
                    let down = self.keys.matches(Action::SelectPageDown, &key);
                    if down || self.keys.matches(Action::SelectPageUp, &key) {
                        let (cols, height) = self.term.size();
                        let lines = panel_body_lines(
                            self.themes.current(),
                            title,
                            &shown,
                            panel_inner(cols),
                        )
                        .len();
                        let visible =
                            panel_body_limit(options.len(), height.saturating_sub(6) as usize);
                        body_offset = panel_scroll(body_offset, lines, visible, down);
                        continue;
                    }
                    if focus == Focus::Draft {
                        match self.draft_step(key) {
                            DraftStep::Stay => {}
                            DraftStep::Choices => focus = Focus::Choices,
                            DraftStep::Cancel => return stop(cancel),
                        }
                        continue;
                    }
                    if title == RECOVERY_PANEL && self.keys.matches(Action::ToolsExpand, &key) {
                        show_raw = !show_raw;
                        body_offset = 0;
                        continue;
                    }
                    if stop_key(&self.keys, &key) {
                        return stop(cancel);
                    }
                    if self.keys.matches(Action::Dismiss, &key) {
                        return None;
                    }
                    if matches!(key.code, KeyCode::Tab | KeyCode::BackTab) {
                        focus = Focus::Draft;
                        continue;
                    }
                    if self.keys.matches(Action::SelectUp, &key) {
                        selected = (selected + options.len() - 1) % options.len();
                        continue;
                    }
                    if self.keys.matches(Action::SelectDown, &key) {
                        selected = (selected + 1) % options.len();
                        continue;
                    }
                    if guard.blocks(&key, Instant::now()) {
                        continue;
                    }
                    match key.code {
                        KeyCode::Up => selected = (selected + options.len() - 1) % options.len(),
                        KeyCode::Down => selected = (selected + 1) % options.len(),
                        KeyCode::Enter if selected != 0 || !check_panel || check_save_shown => {
                            return Some(selected);
                        }
                        KeyCode::Esc => return None,
                        KeyCode::Char(c) if !ctrl => {
                            if let Some(index) = options.iter().position(|(_, hotkey)| {
                                *hotkey != ' ' && hotkey.eq_ignore_ascii_case(&c)
                            }) && (index != 0 || !check_panel || check_save_shown)
                            {
                                return Some(index);
                            }
                        }
                        _ => {}
                    }
                }
                Ok(Event::Resize(..)) => {
                    if title == CHECK_REVIEW_PANEL {
                        body_offset = 0;
                        check_save_shown = false;
                    }
                    self.term.on_resize()
                }
                // Pasted text is never an answer: it goes to the draft, which takes focus.
                Ok(Event::Paste(text)) => {
                    self.composer_paste(&text);
                    focus = Focus::Draft;
                }
                Ok(_) => {}
                Err(_) => return None,
            }
        }
    }

    /// Where a prompt's keys go first. A draft typed before the prompt keeps the keyboard, so its
    /// next keys cannot answer the prompt.
    pub(in crate::app) fn initial_focus(&self) -> Focus {
        if self.composer.draft().is_empty() {
            Focus::Choices
        } else {
            Focus::Draft
        }
    }

    /// The draft as shown under a prompt, with the key that moves focus. `None` when empty.
    pub(in crate::app) fn draft_note(&self, focus: Focus) -> Option<String> {
        let draft = self.composer.draft();
        if draft.is_empty() && focus == Focus::Choices {
            return None;
        }
        let hint = match focus {
            Focus::Choices => "Tab to edit your draft",
            Focus::Draft => "Tab to return to the choices",
        };
        Some(format!("Your draft ({hint}):\n{draft}"))
    }

    /// Routes one key pressed while the draft has focus. A newline never submits.
    pub(in crate::app) fn draft_step(&mut self, key: KeyEvent) -> DraftStep {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc | KeyCode::Tab => DraftStep::Choices,
            KeyCode::Char('c') if ctrl => DraftStep::Cancel,
            _ if self.keys.matches(Action::Dismiss, &key) => DraftStep::Choices,
            KeyCode::Enter => {
                self.composer.handle_paste("\n");
                DraftStep::Stay
            }
            _ => {
                self.draft_key(key);
                DraftStep::Stay
            }
        }
    }

    /// Edits the draft during a prompt. Submitting or running a composer action would act on the
    /// prompt's behalf, so the composer only keeps the text it would have submitted.
    fn draft_key(&mut self, key: KeyEvent) {
        if let ComposerEvent::Submit(text) = self.composer_key(key) {
            self.composer.set_draft(&text);
        }
    }
}

#[cfg(test)]
mod tests;
