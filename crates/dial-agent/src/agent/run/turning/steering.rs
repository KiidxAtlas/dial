//! User steering between steps and live steering during generation.

use crate::agent::*;

mod routing;

/// Server acknowledgement deadline for live Codex steering; afterwards the receipt is uncertain.
pub(in crate::agent) const LIVE_STEER_ACK: Duration = Duration::from_secs(10);
pub(in crate::agent) struct PendingSteer {
    pub(in crate::agent) message: Value,
    pub(in crate::agent) text: String,
    pub(in crate::agent) ticket: Option<llm::codex_ws::SteerTicket>,
    pub(in crate::agent) deadline: Instant,
}
/// Steering submitted during one generation. Journaled strictly in submission order.
#[derive(Default)]
pub(in crate::agent) struct LiveSteering {
    pub(in crate::agent) pending: std::collections::VecDeque<PendingSteer>,
    pub(in crate::agent) replanning: bool,
}

impl<'a> Agent<'a> {
    pub(in crate::agent) fn drain_steering(&mut self, ui: &mut dyn Ui) -> Vec<String> {
        let mut messages = std::mem::take(&mut self.steering.pending_tool);
        messages.extend(ui.take_steering());
        messages
    }

    /// Read steering at a model-request boundary, including input that waits for one.
    pub(in crate::agent) fn take_steering(&mut self, ui: &mut dyn Ui) -> Result<bool> {
        let mut messages = self.drain_steering(ui);
        messages.extend(ui.take_boundary_steering());
        self.accept_steering(messages, ui)
    }

    pub(in crate::agent) fn accept_steering(
        &mut self,
        messages: Vec<String>,
        ui: &mut dyn Ui,
    ) -> Result<bool> {
        let mut received = false;
        for text in messages {
            let Some(message) = self.prepare_steering(&text, ui) else {
                continue;
            };
            if self.commit_steering(message, &text)? {
                ui.steering_applied(&text);
            }
            received = true;
        }
        if received {
            self.finish_steering(
                ui,
                "Steering received; continuing with the new instruction.",
            )?;
        }
        Ok(received)
    }

    /// Expand one steering text into the exact message that will be journaled; nothing is persisted.
    pub(in crate::agent) fn prepare_steering(&self, text: &str, ui: &mut dyn Ui) -> Option<Value> {
        if text.trim().is_empty() {
            return None;
        }
        let mut message = if let Some(layout) = &self.layout {
            let (message, warnings) = crate::agent::window::context::expand_message(
                &layout.project_root,
                text,
                &self.interrupt,
            );
            for warning in warnings {
                ui.notice(&warning);
            }
            message
        } else {
            json!({"role":"user","content":text})
        };
        for reference in message["dial_images"].as_array().into_iter().flatten() {
            ui.image(reference);
        }
        message["dial_context_request"] = json!(true);
        message["dial_structured_text"] = json!(true);
        Some(message)
    }

    /// Journal a prepared steering message exactly once and make it the current instruction.
    /// Returns `false` when the turn optimizer deferred it instead: the drafter needs the main
    /// backend, so the message is drafted and journaled at the next step boundary.
    pub(in crate::agent) fn commit_steering(&mut self, message: Value, text: &str) -> Result<bool> {
        if self.turn_optimizer_enabled() {
            self.steering.undrafted.push((message, text.to_owned()));
            return Ok(false);
        }
        self.journal_steering(message, text)?;
        Ok(true)
    }

    /// Append a steering message to the journal and make `text` the current instruction.
    pub(in crate::agent) fn journal_steering(&mut self, message: Value, text: &str) -> Result<()> {
        let original = message[crate::storage::session::TURN_DRAFT_KEY]["original"]
            .as_str()
            .unwrap_or(text)
            .to_owned();
        let entry_id = self.push(message)?;
        self.efficiency_metrics
            .intervention("steering_message_journaled");
        self.task_policy = crate::learn::task_policy::Policy::for_prompt(text);
        self.request_phase = crate::adaptive::State::begin(self.task_policy.kind, text);
        if !self.hermetic
            && self.config.verification.enabled
            && self.config.verification.target_evidence
        {
            self.step_checks
                .targets
                .retarget(&self.workspace, &original);
        }
        let mut control = self.session.control_state();
        crate::agent::run::intent::record(
            &mut control,
            &original,
            json!(entry_id),
            crate::agent::run::intent::Kind::Steering,
        );
        control["current_instruction_entry_id"] = json!(entry_id);
        control["current_instruction"] = json!(text);
        control["steering_active"] = json!(true);
        self.session.set_control_state(control)?;
        self.capture_requested_inputs();
        self.bind_monitor_instruction(&entry_id);
        Ok(())
    }

    pub(in crate::agent) fn finish_steering(
        &mut self,
        ui: &mut dyn Ui,
        notice: &str,
    ) -> Result<()> {
        self.invalidate_exploration(
            "new external user steering superseded the retained checkpoint",
            ui,
        )?;
        self.clear_context_rollover();
        self.task_packet.clear();
        self.pending_plan = None;
        let running = self.waitable_background_jobs();
        if !running.is_empty() {
            self.push(crate::agent::run::guidance::note(
                crate::agent::run::guidance::Priority::Review,
                format!(
                    "<dial-notice kind=\"steering_background\">Background job(s) are still running:\n{}\nPrioritize the user's new instruction first; do not poll these jobs unless the new instruction depends on their output.</dial-notice>",
                    running.join("\n")
                ),
            ))?;
        }
        ui.notice(notice);
        Ok(())
    }

    /// One poll of user steering while a response streams. Returns `true` when the generation must
    /// be discarded and replanned locally. Live Codex steering is journaled only after the server
    /// acknowledges it, in submission order; any rejection, uncertain receipt, missing live
    /// session or later local message journals every outstanding message once and replans.
    pub(in crate::agent) fn steer_during_generation(
        &mut self,
        ui: &mut dyn Ui,
        live_key: Option<&str>,
        live: &mut LiveSteering,
    ) -> Result<bool> {
        if live.replanning {
            // Already discarding this generation; keep journaling new input for the replay.
            return self.take_steering(ui);
        }
        // The drafter needs the backend this stream holds, so with the turn optimizer on every
        // message replans locally and is drafted before the next request.
        let live_key = live_key.filter(|_| !self.turn_optimizer_enabled());
        let mut local_replan = false;
        for text in self.drain_steering(ui) {
            let Some(message) = self.prepare_steering(&text, ui) else {
                continue;
            };
            let ticket = match live_key.filter(|_| !local_replan) {
                Some(key) => llm::responses::input_items(std::slice::from_ref(&message))
                    .and_then(|input| llm::codex_ws::submit(key, input)),
                None => Ok(None),
            };
            let ticket = ticket.ok().flatten();
            let local = ticket.is_none();
            live.pending.push_back(PendingSteer {
                message,
                text,
                ticket,
                deadline: Instant::now() + LIVE_STEER_ACK,
            });
            // Drain the whole batch before returning: returning on the first local message
            // would drop later instructions already taken from the UI. Once local replay is
            // needed, preserve the remaining suffix locally rather than steering a stale stream.
            local_replan |= local;
        }
        if local_replan {
            return self.replan_live_steering(ui, live);
        }
        self.poll_live_steering(ui, live)
    }

    /// Move the acknowledged prefix to `accepted_live_steering`; any failed or expired receipt
    /// switches to local replay. Accepted input is journaled after the reply it steered (and that
    /// reply's tool results), which is where the server placed it.
    pub(in crate::agent) fn poll_live_steering(
        &mut self,
        ui: &mut dyn Ui,
        live: &mut LiveSteering,
    ) -> Result<bool> {
        while let Some(front) = live.pending.front() {
            let Some(ticket) = front.ticket.as_ref() else {
                return self.replan_live_steering(ui, live);
            };
            let outcome = ticket.try_outcome().or_else(|| {
                (Instant::now() >= front.deadline).then_some(llm::codex_ws::SteerOutcome::Uncertain)
            });
            match outcome {
                None => break,
                Some(llm::codex_ws::SteerOutcome::Accepted { id }) => {
                    let steer = live.pending.pop_front().expect("front exists");
                    self.record(
                        self.cur_step,
                        "steering_accepted_live",
                        json!({"steer_id":id}),
                    )?;
                    ui.event(&crate::agent::ui::ui_event::UiEvent::new(
                        crate::agent::ui::ui_event::EventKind::Steering,
                        "Steering delivered to the running response.",
                    ));
                    self.steering
                        .accepted_live
                        .push((steer.message, steer.text));
                }
                Some(_) => return self.replan_live_steering(ui, live),
            }
        }
        Ok(false)
    }

    /// Journal accepted and outstanding steering once, in submission order, and discard the generation.
    pub(in crate::agent) fn replan_live_steering(
        &mut self,
        ui: &mut dyn Ui,
        live: &mut LiveSteering,
    ) -> Result<bool> {
        live.replanning = true;
        let mut received = !self.steering.accepted_live.is_empty();
        for (message, text) in std::mem::take(&mut self.steering.accepted_live) {
            if self.commit_steering(message, &text)? {
                ui.steering_applied(&text);
            }
        }
        while let Some(steer) = live.pending.pop_front() {
            if self.commit_steering(steer.message, &steer.text)? {
                ui.steering_applied(&steer.text);
            }
            received = true;
        }
        if received {
            self.finish_steering(
                ui,
                "Steering received; continuing with the new instruction.",
            )?;
        }
        Ok(true)
    }

    /// Journal steering the server accepted for an already-journaled reply. Returns `true` when the
    /// turn must continue so the next request lines up with the server's steered successor.
    pub(in crate::agent) fn flush_accepted_live_steering(
        &mut self,
        ui: &mut dyn Ui,
    ) -> Result<bool> {
        if self.steering.accepted_live.is_empty() {
            return Ok(false);
        }
        for (message, text) in std::mem::take(&mut self.steering.accepted_live) {
            if self.commit_steering(message, &text)? {
                ui.steering_applied(&text);
            }
        }
        self.finish_steering(
            ui,
            "Continuing with the steering the running response accepted.",
        )?;
        Ok(true)
    }

    /// After the stream ends, resolve outstanding receipts (bounded by each ACK deadline).
    pub(in crate::agent) fn settle_live_steering(
        &mut self,
        ui: &mut dyn Ui,
        live: &mut LiveSteering,
    ) -> Result<bool> {
        while !live.pending.is_empty() {
            // Keep the original receipt deadlines, but never wait on the transport while the
            // controller cannot service abort, approvals, or newer user input.
            ui.heartbeat();
            self.pump_subagents(ui);
            if self.interrupt.load(Ordering::SeqCst) {
                return self.replan_live_steering(ui, live);
            }
            let steering = self.drain_steering(ui);
            if !steering.is_empty() {
                // The stream has ended: later input must replan locally, not attach to it.
                // Commit the accepted prefix and uncertain suffix before the newer input.
                self.replan_live_steering(ui, live)?;
                self.accept_steering(steering, ui)?;
                return Ok(true);
            }
            if self.poll_live_steering(ui, live)? {
                return Ok(true);
            }
            if let Some(front) = live.pending.front() {
                thread::sleep(
                    front
                        .deadline
                        .saturating_duration_since(Instant::now())
                        .min(Duration::from_millis(20)),
                );
            }
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests;
