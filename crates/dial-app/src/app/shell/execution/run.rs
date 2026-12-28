//! The idle event loop that turns keystrokes, ticks and agent events into shell work.

use crate::agent::{Agent, Ui};
use crate::app::bridge::Bridge;
use crate::app::core::App;
use crate::app::display::local_time;
use crate::app::drive::Step;
use crate::app::overlay::auth::AuthJob;
use crate::app::shell::{STATUS_TTL, Shell, TICK};
use crate::ui::composer::ComposerEvent;
use crate::ui::input::{poll, read};
use crate::ui::status::Phase;
use crate::ui::statusline;
use crate::ui::welcome;
use anyhow::Result;
use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};
use std::time::{Duration, Instant};

impl Shell {
    // ----- idle loop ----------------------------------------------------------------------

    pub(in crate::app) fn run(&mut self, app: &App, agent: &mut Agent<'_>) -> Result<Step> {
        self.maintenance_control = Some(agent.background_compaction_control());
        self.background_control = agent.background_control();
        // Restored workers exist before the first foreground turn binds its controls.
        self.live_tasks = Some(agent.live_task_control());
        let attachment = agent.session().path().and_then(|_| {
            match crate::cli::watch::attachment::Owner::open(&app.layout, agent.session().id()) {
                Ok(owner) => Some(owner),
                Err(error) => {
                    self.note("Session attachment unavailable", format!("{error:#}"));
                    None
                }
            }
        });
        let mut dirty = true;
        let mut previous_status = None;
        loop {
            if crate::ui::term::termination_requested() {
                return Ok(Step::Done);
            }
            // Actions pressed during a turn run at this boundary, once the turn has unwound.
            if std::mem::take(&mut self.deferred_editor) {
                self.edit_externally();
            }
            if std::mem::take(&mut self.deferred_approval_cycle) {
                self.cycle_approval(agent);
            }
            dirty |= self.refresh_resources(app, false, false);
            // Large @file rankings finish on a worker; land them without waiting for a keystroke.
            dirty |= self.composer.poll_autocomplete();
            if let Some(notice) = self.composer.take_word_notice() {
                self.note("Word completion", notice);
            }
            for (label, failure) in [
                ("Git status", self.git.cache.take_failure()),
                ("Git files", self.git.files.take_failure()),
                ("Git history", self.git.commit.take_failure()),
                ("Learning status", self.learning.cache.take_failure()),
            ] {
                if let Some(failure) = failure {
                    self.note(label, failure);
                    dirty = true;
                }
            }
            for notice in crate::collab::room::pump()
                .into_iter()
                .chain(crate::llm::oauth::take_notice())
            {
                self.notify(
                    crate::ui::overlay::inbox::Category::General,
                    "Notice",
                    notice,
                );
                dirty = true;
            }
            if let Some(config) = self.pending_config.take() {
                if let step @ Step::Rebuild(_) = self.config_changed(app, agent, config) {
                    return Ok(step);
                }
                dirty = true;
            }
            if std::mem::take(&mut self.pending_resource_rebuild) {
                return Ok(Step::Rebuild(Box::new(app.config.clone())));
            }
            if let Some(selection) = self.pending_verification.take() {
                self.verify_lora(app, agent, &selection)?;
                dirty = true;
            }
            if let Some(payload) = self.pending_resume.take() {
                self.resume_worker(app, agent, &payload)?;
                dirty = true;
            }
            if !crate::collab::room::is_guest()
                && let Some(owner) = &attachment
                && owner.session() == agent.session().id()
            {
                match owner.take() {
                    Ok(Some(text)) => {
                        let step = self.run_turn(app, agent, &text)?;
                        if !matches!(step, Step::Done) {
                            return Ok(step);
                        }
                        dirty = true;
                    }
                    Err(error) => self.note("Attached prompt refused", format!("{error:#}")),
                    Ok(None) => {}
                }
            }
            for steer in crate::collab::room::take_steering() {
                match steer {
                    crate::collab::host::Steer::Prompt(text) => {
                        let step = self.run_turn(app, agent, &text)?;
                        if !matches!(step, Step::Done) {
                            return Ok(step);
                        }
                        dirty = true;
                    }
                    // Aborts reach a running turn through `Bridge::pump`; while idle there is nothing to stop.
                    crate::collab::host::Steer::Abort => {}
                }
            }
            if let Some(prompt) = self.loop_due(app, agent, &mut dirty) {
                let step = self.run_turn(app, agent, &prompt)?;
                if !matches!(step, Step::Done) {
                    return Ok(step);
                }
                dirty = true;
            }
            if self.poll_clipboard_image() {
                dirty = true;
            }
            crate::app::commands::commit::poll(self);
            if let Some(layout) = agent.layout()
                && self.poll_search(layout)
            {
                dirty = true;
            }
            self.poll_improve_watch();
            if crate::app::commands::extensions_browser::poll(self, app, agent) {
                dirty = true;
            }
            if self.poll_voice(app) {
                dirty = true;
            }
            for (label, line) in AuthJob::drain_lines(&mut self.auth_job) {
                self.job_line(app, label, &line);
                dirty = true;
            }
            // A job cancelled elsewhere (Esc, sign-out, overlay) must not leave its panel pending.
            if self.auth_job.is_none() {
                self.live_pane.settle_stopped();
                self.transcript.settle_job_notices();
            }
            if let Some((provider, result)) =
                AuthJob::collect_retained(&mut self.auth_job, app, &mut self.last_setup_failure)
            {
                self.job_ended(provider, &result);
                let vision_ready = provider == "Setup"
                    && result.as_ref().is_ok_and(|message| {
                        message.starts_with(crate::setup::vision_models::SUMMARY_PREFIX)
                    });
                if (provider == "Model" && result.is_ok()) || vision_ready {
                    self.pending_config = Some(app.reload()?);
                }
                let step = match result {
                    Err(error) if provider == "Smithery" => {
                        crate::app::commands::smithery::browser_failed(self, app, agent, &error)?
                    }
                    // An embedding setup finished while memory is not semantic: report it, then
                    // offer the switch with a single key (the offer does nothing when semantic).
                    Ok(message)
                        if provider == "Setup"
                            && message.starts_with(crate::setup::embeddings::SUMMARY_PREFIX) =>
                    {
                        self.transcript.notice_merge(provider, &message);
                        self.transcript.settle_job_notices();
                        self.command(
                            app,
                            agent,
                            &format!(
                                "/setup memory {}",
                                crate::setup::embeddings::OFFER_SEMANTIC_ARG
                            ),
                        )?
                    }
                    Ok(message) if provider == "Smithery" => {
                        self.note(provider, message);
                        crate::app::commands::smithery::resume(self, app, agent)?
                    }
                    result => {
                        self.report_job_result(provider, result);
                        Step::Done
                    }
                };
                self.transcript.settle_job_notices();
                self.catalog.refresh(app);
                dirty = true;
                if !matches!(step, Step::Done) {
                    return Ok(step);
                }
            }
            {
                let mut bridge = Bridge::new(app, self);
                agent.pump_subagents(&mut bridge);
                if bridge.failed {
                    anyhow::bail!("terminal draw failed");
                }
            }
            if self.startup.is_none() {
                self.startup = self
                    .deferred
                    .pop_front()
                    .or_else(|| self.composer.take_follow_up());
            }
            let maintenance_busy = self.startup.is_some()
                || !self.deferred.is_empty()
                || self.composer.has_queued_work();
            if agent.foreground_idle_pending(maintenance_busy)?
                && !self.wait_compute_required(app, true, true)?
            {
                agent.note_compaction_input();
                continue;
            }
            {
                let mut bridge = Bridge::new(app, self);
                match agent.maintenance_tick(&mut bridge, maintenance_busy) {
                    Ok(Some(_)) => dirty = true,
                    Ok(None) => {}
                    Err(error) => bridge
                        .background_notice(&format!("Idle maintenance did not commit: {error:#}")),
                }
                if let Some(notice) = agent.memory_reachability_notice() {
                    bridge.background_notice(&notice);
                }
                if bridge.failed {
                    anyhow::bail!("terminal draw failed");
                }
            }
            let handoff = self.yield_compute
                || ((crate::learn::compute::background_pending(&app.layout.user_dir)?
                    || crate::learn::compute::foreground_pending(&app.layout.user_dir)?)
                    && app.compute.borrow().is_some());
            // Queued work takes precedence over the per-server idle timeout.
            if self.startup.is_none() && handoff && app.release_idle_compute(agent) {
                self.yield_compute = false;
                self.note("Compute", "Local models unloaded for queued work. This chat stays open; the next turn reloads the model.");
                dirty = true;
            } else if !maintenance_busy && !handoff && agent.expire_idle_local_models() {
                if !agent.any_local_model_resident() {
                    app.unlock_idle_compute();
                }
                self.note(
                    "Compute",
                    "Unloaded idle local model; it will reload on demand.",
                );
                dirty = true;
            }
            self.sync_live_pane(app, Some(&mut *agent));
            self.refresh_status(app, agent);
            self.status.phase = Phase::Idle;
            self.status.model_progress = None;
            self.status.model_silence_secs = 0;
            self.status.clock = local_time("%H:%M");
            let status = statusline::preview_row(
                &self.ui,
                &self.status,
                self.themes.current(),
                self.term.size().0,
            );
            if self.transcript.has_pending_reveal() {
                self.transcript.advance_reveal(&self.ui);
            }
            let frame_pending = self.term.needs_repaint()
                || self.transcript.has_settled_backlog()
                || self.transcript.has_pending_reveal()
                || self.side.busy();
            if self.busy_overlay.is_some()
                || dirty
                || frame_pending
                || previous_status.as_ref() != Some(&status)
            {
                if self.busy_overlay.is_some() {
                    self.step_busy_overlay(app, None)?;
                } else {
                    self.paint(None)?;
                }
            }
            previous_status = Some(status);
            if let Some(text) = self.startup.take() {
                dirty = true;
                match self.submit(app, agent, text)? {
                    Step::Done => continue,
                    other => return Ok(other),
                }
            }
            // Human input, open panels, and explicit loop scheduling take priority over peer mail.
            if self.peer_turn_available()
                && !crate::collab::room::with(|room| {
                    matches!(room, Some(crate::collab::room::Room::Guest(_)))
                })
                && !poll(Duration::ZERO)?
            {
                if agent.monitor_wake_pending() {
                    match self.run_monitor_turn(app, agent)? {
                        Step::Done => {
                            dirty = true;
                            continue;
                        }
                        other => return Ok(other),
                    }
                }
                let work_settled = {
                    let mut bridge = Bridge::new(app, self);
                    let pending = agent.work_wake_pending(&mut bridge);
                    if bridge.failed {
                        anyhow::bail!("terminal draw failed");
                    }
                    pending
                };
                if work_settled {
                    match self.run_work_turn(app, agent)? {
                        Step::Done => {
                            dirty = true;
                            continue;
                        }
                        other => return Ok(other),
                    }
                }
                match agent.peer_wake_pending() {
                    Ok(true) => match self.run_peer_turn(app, agent)? {
                        Step::Done => {
                            dirty = true;
                            continue;
                        }
                        other => return Ok(other),
                    },
                    Ok(false) => {}
                    Err(error) => {
                        agent.cancel_peer_wake();
                        self.note(
                            "Project peers",
                            format!("Automatic wake-up suspended: {error:#}"),
                        );
                        dirty = true;
                        continue;
                    }
                }
            }
            let (left, right) = statusline::segments(&self.ui);
            let status_pending = self.git.cache.worker.is_some()
                || self.git.commit.worker.is_some()
                || self.learning.cache.worker.is_some()
                || self.auth_job.is_some()
                || self.search.is_pending()
                || self.commit_job.is_some()
                || self.catalog.worker.is_some()
                || self.pending_favorite.is_some()
                || self.busy_overlay.is_some()
                || self.composer.autocomplete_pending()
                || frame_pending;
            let timeout = if status_pending {
                TICK
            } else if left.iter().chain(&right).any(|s| s == "time") {
                Duration::from_secs(1)
            } else {
                STATUS_TTL
            };
            let timeout = agent
                .compaction_wakeup()
                .map_or(timeout, |maintenance| timeout.min(maintenance));
            let timeout = agent
                .peer_wakeup_interval()
                .map_or(timeout, |peer| timeout.min(peer));
            let timeout = agent
                .monitor_wakeup_interval()
                .map_or(timeout, |monitor| timeout.min(monitor));
            let timeout = agent
                .work_wakeup_interval()
                .map_or(timeout, |work| timeout.min(work));
            let timeout = agent
                .worker_message_wakeup_interval()
                .map_or(timeout, |workers| timeout.min(workers));
            let timeout = self.loop_mode.next_due().map_or(timeout, |due| {
                timeout.min(due.saturating_duration_since(Instant::now()))
            });
            let timeout = if self.loop_mode.is_awaiting_condition() {
                timeout.min(crate::agent::modes::loop_runner::CONDITION_POLL)
            } else {
                timeout
            };
            let timeout = if self.composer.clipboard_image_pending() {
                timeout.min(TICK)
            } else {
                timeout
            };
            let timeout = if self.voice_input.is_some() {
                timeout.min(Duration::from_millis(100))
            } else {
                timeout
            };
            // An attached side pane sees requests and fresh state within half a second.
            let timeout = if self.live_pane.attached() {
                timeout.min(Duration::from_millis(500))
            } else {
                timeout
            };
            let animating = self.home.as_ref().is_some_and(welcome::Home::animating);
            let ambient = self.home.as_ref().is_some_and(welcome::Home::ambient);
            if self.held.is_empty() && !self.wait_input(timeout)? {
                dirty = animating || ambient;
                if self.pending_favorite.is_some() {
                    self.catalog.collect();
                    let effective = &app.config;
                    let pending = self.pending_favorite.as_ref().unwrap();
                    if !pending.current(effective, self.scope, self.catalog.request) {
                        self.pending_favorite = None;
                        self.note("Favorites", "Pending switch cancelled because the model, favorites, scope or discovery request changed.");
                        dirty = true;
                    } else if self.catalog.get().is_some() {
                        self.pending_favorite = None;
                        match self.command(app, agent, "/model next")? {
                            Step::Done => dirty = true,
                            other => return Ok(other),
                        }
                    }
                }
                continue;
            }
            dirty = true;
            let event = match self.held.pop_front() {
                Some(event) => event,
                None => read()?,
            };
            if let Event::Key(key) = &event
                && self.consume_voice_edge(key)
            {
                continue;
            }
            if self.busy_overlay.is_some() {
                self.step_busy_overlay(app, Some(event))?;
                continue;
            }
            match event {
                Event::Key(key) if key.kind != KeyEventKind::Release => {
                    // The user is back: the tab stops showing how the last turn ended.
                    self.term_activity = crate::ui::term_state::Activity::Idle;
                    if self.pending_favorite.is_some()
                        && (key.code == KeyCode::Esc
                            || (key.code == KeyCode::Char('c')
                                && key.modifiers.contains(KeyModifiers::CONTROL)))
                    {
                        agent.note_compaction_input();
                        self.pending_favorite = None;
                        self.note(
                            "Favorites",
                            "Pending switch cancelled; discovery may still populate the picker.",
                        );
                        continue;
                    }
                    #[cfg(unix)]
                    if key.code == KeyCode::Char('z')
                        && key.modifiers.contains(KeyModifiers::CONTROL)
                    {
                        if let Err(error) = self.term.suspend_process() {
                            self.note("Suspend", format!("cannot suspend the terminal: {error:#}"));
                        }
                        continue;
                    }
                    if let Some(picked) = self.home_key(&key) {
                        if let Some(command) = picked {
                            match self.submit(app, agent, command)? {
                                Step::Done => {}
                                other => return Ok(other),
                            }
                        }
                        continue;
                    }
                    if self.opens_shortcuts(&key) {
                        match self.submit(app, agent, "/hotkeys".to_owned())? {
                            Step::Done => {}
                            other => return Ok(other),
                        }
                        continue;
                    }
                    let event = self.composer_key(key);
                    // A message is coming: reopen a connection that expired while the user read.
                    if !self.composer.draft().is_empty() {
                        agent.warm_connection();
                    }
                    let step = match event {
                        ComposerEvent::None => Step::Done,
                        ComposerEvent::Interrupt => {
                            agent.cancel_peer_wake();
                            agent.cancel_monitor_wake();
                            agent.cancel_work_wake();
                            self.pause_loop();
                            self.stop_speech();
                            Step::Done
                        }
                        ComposerEvent::Exit => Step::Quit,
                        ComposerEvent::Submit(text) => self.submit(app, agent, text)?,
                        ComposerEvent::Action(action) => {
                            let result = self.on_action(action, app, agent);
                            agent.note_compaction_input();
                            result?
                        }
                    };
                    if !matches!(step, Step::Done) {
                        return Ok(step);
                    }
                }
                Event::Paste(text) => self.composer_paste(&text),
                Event::Resize(..) => self.term.on_resize(),
                _ => {}
            }
        }
    }

    /// Wait up to `timeout` for input. While the home mark moves, frames before the deadline only
    /// repaint, so each costs one diffed draw instead of a pass through the loop's disk, status and
    /// maintenance polling, which on slow file systems (Windows) made the start-up motion stutter.
    fn wait_input(&mut self, timeout: Duration) -> Result<bool> {
        wait_frames(
            self,
            timeout,
            |shell| match shell.home.as_ref() {
                _ if shell.busy_overlay.is_some() => None,
                Some(home) if home.animating() => Some(crate::ui::fx::FRAME),
                Some(home) if home.ambient() => Some(crate::ui::fx::AMBIENT),
                _ => None,
            },
            poll,
            |shell| shell.paint(None),
        )
    }

    fn peer_turn_available(&self) -> bool {
        self.startup.is_none()
            && self.busy_overlay.is_none()
            && self.held.is_empty()
            && self.deferred.is_empty()
            && self.pending_config.is_none()
            && !self.pending_resource_rebuild
            && !self.composer.has_queued_work()
            && !self.composer.has_pending_input()
            && self.composer.draft().is_empty()
            && self.loop_mode.next_due().is_none()
            && !self.loop_mode.is_awaiting_condition()
    }
}

/// Poll for input for up to `timeout`, painting `state` every `frame` interval in between while
/// one is set. True when input is ready.
fn wait_frames<S>(
    state: &mut S,
    timeout: Duration,
    frame: impl Fn(&S) -> Option<Duration>,
    mut poll: impl FnMut(Duration) -> std::io::Result<bool>,
    mut paint: impl FnMut(&mut S) -> Result<()>,
) -> Result<bool> {
    let deadline = Instant::now() + timeout;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let step = frame(state).map_or(left, |frame| frame.min(left));
        if poll(step)? {
            return Ok(true);
        }
        if step >= left || Instant::now() >= deadline {
            return Ok(false);
        }
        paint(state)?;
    }
}

#[cfg(test)]
mod tests;
