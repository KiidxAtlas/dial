//! Classify provider failures and retain only replies that actually answered this request.
use super::*;

impl Agent<'_> {
    pub(super) fn recover_generation(
        &mut self,
        context: &mut StepContext<'_, '_>,
        generation: Generation,
    ) -> Result<Phase<ReceivedReply>> {
        let StepContext {
            turn,
            engine,
            backend,
            schemas: _,
            ui,
        } = context;
        let turn = &mut **turn;
        let engine = &mut **engine;
        let backend = &mut **backend;
        let ui = &mut **ui;
        let Generation {
            result,
            rule_deferred,
            sent,
        } = generation;
        let reply = match result {
            Err(error)
                if error.downcast_ref::<SilentRequest>().is_some()
                    && !self.interrupt.load(Ordering::SeqCst) =>
            {
                let stalled = error.downcast_ref::<SilentRequest>().unwrap();
                if let Some(direction) = stalled.direction.clone() {
                    // Same local resets as ordinary steering: the new direction must not
                    // inherit the old task's restrictions, guidance or recovery counters.
                    if self.accept_steering(vec![direction], ui)? {
                        turn.steering_pending = true;
                    }
                    turn.budget.give_back();
                    return Ok(ControlFlow::Break(crate::agent::run::engine::Tick::Again));
                }
                if !stalled.partial.trim().is_empty()
                    && turn.stall_continues
                        < crate::agent::safety::stream_guards::STREAM_STALL_CONTINUE_MAX_RETRIES
                {
                    turn.stall_continues += 1;
                    let partial = self.normalize_visible_text(&stalled.partial);
                    self.request_phase
                        .recover("the stream stalled after partial text; continuing");
                    ui.event(&crate::agent::ui::ui_event::UiEvent::new(
                        crate::agent::ui::ui_event::EventKind::Recovery,
                        format!(
                            "Stream stalled after partial text; continuing ({}/{})",
                            turn.stall_continues,
                            crate::agent::safety::stream_guards::STREAM_STALL_CONTINUE_MAX_RETRIES
                        ),
                    ));
                    let history_len = self.session.message_count();
                    self.push(json!({"role":"assistant","content":partial}))?;
                    // The partial answer kept in history responded to this request's notes.
                    turn.reply_received(history_len);
                    // Charge shared recovery after retaining the partial answer.
                    if let Some(report) = self.setback(
                        turn,
                        engine,
                        super::super::progress::Setback::StreamStall,
                        sent.step,
                        ui,
                    )? {
                        return Ok(ControlFlow::Break(
                            crate::agent::run::engine::Tick::Finished(report),
                        ));
                    }
                    turn.notices
                        .push_protocol(crate::agent::safety::stream_guards::STREAM_STALL_CONTINUE);
                    turn.refund_unusable(ui);
                    return Ok(ControlFlow::Break(crate::agent::run::engine::Tick::Again));
                }
                self.save_request_policy(None, json!({"state":"request needs recovery","elapsed_ms":sent.started.elapsed().as_millis()}), ui)?;
                return self
                    .stop_turn(
                        ui,
                        format!("{error} Send a direction or retry to resume the unfinished task."),
                        sent.step + 1,
                    )
                    .map(crate::agent::run::engine::Tick::Finished)
                    .map(ControlFlow::Break);
            }
            Ok(reply) => {
                turn.reply_received(self.session.message_count());
                self.admit_rule_triggers(turn, &reply, rule_deferred, ui)?;
                reply
            }
            Err(error)
                if error
                    .downcast_ref::<crate::agent::workflow::reasoning::GateHit>()
                    .is_some()
                    && !self.interrupt.load(Ordering::SeqCst) =>
            {
                turn.reasoning_budget = Some(sent.requested_tokens);
                self.request_phase
                    .recover("reasoning gate intercepted the previous request");
                self.save_request_policy(
                    None,
                    json!({"state":"reasoning gate","elapsed_ms":sent.started.elapsed().as_millis()}),
                    ui,
                )?;
                self.metrics.reasoning_interceptions += 1;
                self.record(
                    sent.step,
                    "reasoning_gate",
                    json!({"reason":error.to_string(),"elapsed_ms":sent.started.elapsed().as_millis()}),
                )?;
                let hit = error.downcast_ref::<crate::agent::workflow::reasoning::GateHit>();
                let digest = hit.and_then(|hit| hit.digest());
                if hit.is_some_and(|hit| hit.is_user_wrap_up()) {
                    let carry = digest
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(|s| format!("\nEarlier reasoning summary (do not re-derive): {s}"))
                        .unwrap_or_default();
                    let nudge = format!(
                        "The user asked you to wrap up thinking and act immediately. Emit the next tool call or direct answer now without further deliberation.{carry}"
                    );
                    ui.notice("Wrapping up thinking and acting now…");
                    turn.wrap_up_next_step = true;
                    self.push(json!({"role":"user","content":nudge}))?;
                } else {
                    let plan_gate = self.config.reasoning_guard.require_plan
                        && !self.todo.has_open()
                        && !hit.is_some_and(|hit| hit.is_repetition());
                    let recovered = if plan_gate {
                        self.reasoning_recovery
                            .intercept_planned_with_digest(&error.to_string(), digest)
                    } else {
                        self.reasoning_recovery
                            .intercept_with_digest(&error.to_string(), digest)
                    };
                    turn.plan_after_gate = plan_gate && recovered.is_ok();
                    match recovered {
                        Ok(message) => {
                            ui.notice(&message);
                            self.push(json!({"role":"user","content":message}))?;
                        }
                        Err(message) => {
                            return self
                                .stop_turn(ui, message, sent.step + 1)
                                .map(crate::agent::run::engine::Tick::Finished)
                                .map(ControlFlow::Break);
                        }
                    }
                }
                return Ok(ControlFlow::Break(crate::agent::run::engine::Tick::Again));
            }
            Err(error)
                if error.downcast_ref::<llm::Interrupted>().is_some()
                    || self.interrupt.load(Ordering::SeqCst) =>
            {
                self.save_request_policy(
                    None,
                    json!({"state":"interrupted","elapsed_ms":sent.started.elapsed().as_millis()}),
                    ui,
                )?;
                return Ok(ControlFlow::Break(
                    crate::agent::run::engine::Tick::Finished(TurnReport::interrupted(
                        sent.step + 1,
                    )),
                ));
            }
            Err(error)
                if !self.hermetic
                    && !turn.restored_rejected_responses_state
                    && self.config.compaction.enabled
                    && self.config.compaction.strategy
                        != crate::config::compaction::CompactionStrategy::Off
                    && !self.config.compaction.experimental_context_management
                    && llm::rejects_encrypted_responses_input(&error)
                    && sent
                        .context_before
                        .iter()
                        .any(|message| !message["dial_compaction_model"].is_null()) =>
            {
                turn.restored_rejected_responses_state = true;
                let request = Chat {
                    messages: sent.context_before.clone(),
                    tools: sent.offer.clone(),
                    temperature: turn.harness.temperature,
                    max_tokens: sent.requested_tokens,
                    seed: None,
                };
                let options = crate::config::compaction::CompactionOptions {
                    reason: crate::config::compaction::CompactionReason::RejectedResponsesState,
                    ..Default::default()
                };
                self.cancel_background_compaction();
                let result = self.compact_using(backend, ui, Some(&request), &options);
                if let Some(problem) = match result {
                    Ok(outcome) => outcome.journal_warning,
                    Err(failure) => Some(format!("{failure:#}")),
                } {
                    return self.stop_turn(ui, format!("Stopped: the provider rejected encrypted compaction state and Dial could not resume from the archive ({problem}). Earlier completed operations were not replayed."), sent.step + 1)
                        .map(crate::agent::run::engine::Tick::Finished).map(ControlFlow::Break);
                }
                self.request_phase
                    .recover("restored archive after encrypted Responses state rejection");
                ui.event(&crate::agent::ui::ui_event::UiEvent::new(
                    crate::agent::ui::ui_event::EventKind::Recovery,
                    "Encrypted Responses state was rejected; retrying with archived conversation evidence",
                ));
                turn.compaction_succeeded();
                self.reset_ephemeral_orientation();
                turn.context_compacted(engine, |id| self.holds_full_result(id));
                turn.budget.give_back();
                return Ok(ControlFlow::Break(crate::agent::run::engine::Tick::Again));
            }
            // Only a fallback that actually took over retries here. Without one, the error
            // continues to the shared failure arm below, so every provider failure is recorded
            // and carries the same recovery guidance whichever class it had.
            Err(error)
                if !self.hermetic
                    && error.downcast_ref::<llm::errors::ThinkingLoop>().is_none()
                    && crate::llm::fallback::should_fallback(
                        &error,
                        self.effective_config().retry.fallback_on,
                    )
                    && self.fail_over(backend, &error, ui) =>
            {
                turn.max_tokens = backend.output_budget(turn.harness.max_tokens);
                turn.budget.give_back();
                return Ok(ControlFlow::Break(crate::agent::run::engine::Tick::Again));
            }
            Err(error)
                if !self.hermetic
                    && looks_like_overflow(&error)
                    && turn.overflow_retries < 3
                    && self.config.compaction.enabled
                    && self.config.compaction.strategy
                        != crate::config::compaction::CompactionStrategy::Off =>
            {
                if let Some(report) = self.setback(
                    turn,
                    engine,
                    super::super::progress::Setback::Overflow,
                    sent.step,
                    ui,
                )? {
                    return Ok(ControlFlow::Break(
                        crate::agent::run::engine::Tick::Finished(report),
                    ));
                }
                self.request_phase
                    .recover("context overflow; bounded compaction retry");
                // Consecutive overflows without a reply; a received reply restarts the count.
                turn.overflow_retries += 1;
                let promote_output = backend.output_budget(sent.requested_tokens);
                if self.try_promote_context(backend, sent.request_context, promote_output, true, ui)
                {
                    turn.max_tokens = backend.output_budget(turn.harness.max_tokens);
                    turn.compaction_failed = false;
                    turn.compaction_retry_floor = None;
                    turn.budget.give_back();
                    return Ok(ControlFlow::Break(crate::agent::run::engine::Tick::Again));
                }
                // The provider measured the prompt it rejected. Calibrate on that real count so
                // the compaction budget checks below stop trusting the estimate that let it through.
                if let Some(actual) = crate::llm::errors::overflow_prompt_tokens(&error) {
                    self.context_meter.complete(
                        sent.request_estimate,
                        sent.request_context,
                        Some(actual),
                        sent.sent_messages,
                    );
                }
                // Out of memory below the served window: plan against what this machine could
                // actually prefill, so later turns compact before failing the same way.
                if crate::llm::errors::is_memory_overflow(&error)
                    && let Some(window) = self.learn_memory_ceiling(sent.request_context)
                {
                    ui.event(&crate::agent::ui::ui_event::UiEvent::new(
                        crate::agent::ui::ui_event::EventKind::Recovery,
                        format!("model server ran out of memory near {} tokens; planning against a {window}-token window", sent.request_context),
                    ));
                }
                if crate::agent::compact::compaction::cut(&sent.context_before, 0).is_some() {
                    ui.event(&crate::agent::ui::ui_event::UiEvent::new(
                        crate::agent::ui::ui_event::EventKind::Recovery,
                        "context window exceeded; compacting and retrying",
                    ));
                }
                let overflow_request = Chat {
                    messages: sent.context_before.clone(),
                    tools: sent.offer.clone(),
                    temperature: turn.harness.temperature,
                    max_tokens: sent.requested_tokens,
                    seed: None,
                };
                let options = crate::config::compaction::CompactionOptions {
                    reason: crate::config::compaction::CompactionReason::Overflow,
                    ..Default::default()
                };
                self.poll_background_compaction(ui);
                let claimed = match self.claim_background_compaction(
                    ui,
                    crate::config::compaction::CompactionReason::Overflow,
                    Some(&overflow_request),
                    Some(backend),
                ) {
                    Ok(Some(outcome)) => Ok(outcome),
                    Ok(None) => self.compact_using(backend, ui, Some(&overflow_request), &options),
                    Err(error) => {
                        ui.diagnostic(&format!("Prepared compaction was not claimed during overflow ({error:#}); using blocking maintenance."));
                        self.compact_using(backend, ui, Some(&overflow_request), &options)
                    }
                };
                // Same degradation as proactive compaction: record the failure and stop with the
                // session intact instead of failing the turn with a bare error.
                let outcome = match claimed {
                    Ok(outcome) => outcome,
                    Err(compaction_error) => {
                        turn.compaction_failed_at(sent.request_context);
                        self.record(sent.step, "generation_error", json!({"error":format!("{error:#}"),"compaction_error":format!("{compaction_error:#}"),"elapsed_ms":sent.started.elapsed().as_millis()}))?;
                        if self.interrupt.load(Ordering::SeqCst) {
                            return Ok(ControlFlow::Break(
                                crate::agent::run::engine::Tick::Finished(TurnReport::interrupted(
                                    sent.step + 1,
                                )),
                            ));
                        }
                        let message = if compaction_error
                            .is::<crate::agent::compact::compaction::NothingToCompact>(
                        ) {
                            // Only the newest message group is left, so neither compacting nor
                            // "continue" can shrink the request; say what the provider refused.
                            let detail: String = format!("{error:#}").chars().take(400).collect();
                            format!(
                                "Stopped: the model rejected the request as too large for its context ({detail}). There is no earlier conversation to compact: the request is only the latest message plus Dial's system prompt and tool definitions, so compacting or saying \"continue\" will not help. Select a model with a larger context window (for a local model, load it with a larger context or more memory), or send a shorter message."
                            )
                        } else {
                            format!(
                                "Stopped: the request exceeded the model's context window and compaction could not make room ({compaction_error:#}). The session and completed work are kept; select a larger-window model, compact manually, or say \"continue\" to retry."
                            )
                        };
                        return self
                            .stop_turn(ui, message, sent.step + 1)
                            .map(crate::agent::run::engine::Tick::Finished)
                            .map(ControlFlow::Break);
                    }
                };
                if !outcome.continue_allowed
                    && outcome.kind
                        != crate::agent::compact::compaction::CompactionOutcomeKind::Compaction
                {
                    return self
                        .pause_after_compaction(ui, sent.step)
                        .map(crate::agent::run::engine::Tick::Finished)
                        .map(ControlFlow::Break);
                }
                turn.compaction_succeeded();
                self.reset_ephemeral_orientation();
                turn.context_compacted(engine, |id| self.holds_full_result(id));
                turn.budget.give_back();
                return Ok(ControlFlow::Break(crate::agent::run::engine::Tick::Again));
            }
            // The constrained retry is an optional aid. A local server that rejects its schema
            // (grammar compilation, unsupported `response_format`) must not end the session: drop
            // the aid for this turn and resend an ordinary request.
            Err(error) if sent.repairing && !self.hermetic => {
                turn.repair.reject();
                self.record(
                    sent.step,
                    "constrained_repair",
                    json!({"phase":"result","outcome":"provider_rejected","error":format!("{error:#}")}),
                )?;
                ui.event(&crate::agent::ui::ui_event::UiEvent::new(
                    crate::agent::ui::ui_event::EventKind::Recovery,
                    "The server rejected the constrained tool-call retry; continuing without it",
                ));
                turn.budget.give_back();
                return Ok(ControlFlow::Break(crate::agent::run::engine::Tick::Again));
            }
            Err(error) => {
                self.save_request_policy(
                    None,
                    json!({"state":"generation failed","elapsed_ms":sent.started.elapsed().as_millis()}),
                    ui,
                )?;
                self.record(sent.step, "generation_error", json!({"error":format!("{error:#}"),"elapsed_ms":sent.started.elapsed().as_millis()}))?;
                crate::telemetry::request_failed(
                    self.config,
                    self.hermetic,
                    self.session.id(),
                    backend.model_label(),
                    sent.started.elapsed(),
                    &error,
                );
                return Err(error.context(crate::agent::run::failure_guidance::PROVIDER_RECOVERY))
                    .map(crate::agent::run::engine::Tick::Finished)
                    .map(ControlFlow::Break);
            }
        };
        Ok(ControlFlow::Continue(ReceivedReply { reply, sent }))
    }
}
