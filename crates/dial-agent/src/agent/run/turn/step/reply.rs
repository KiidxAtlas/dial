//! Reconcile a received reply, recover unusable output and accept tool-free completion.
use super::*;

/// Text answers tolerated while an investigation checkpoint is open before the turn stops.
const EXPLORATION_REMINDER_LIMIT: u32 = 2;

impl Agent<'_> {
    // Only the fact of writing a single artifact can be re-established here. Never replay a
    // narrative, a test count, or a statement about what is (or is not) still pending.
    fn receipt_artifact(&self, text: &str) -> Option<crate::agent::verify::inputs::Snapshot> {
        if !self.modes.launch.unattended
            || self.step_checks.effects.effects_unknown
            || text.len() > 512
        {
            return None;
        }
        let paths = self.evidence_files();
        let [path] = paths.as_slice() else {
            return None;
        };
        let text = text.trim();
        let name = text
            .strip_prefix("Wrote ")
            .or_else(|| text.strip_prefix("Saved "))
            .unwrap_or(text);
        let name = name.strip_suffix('.').unwrap_or(name);
        if (name != path && name != format!("`{path}`"))
            || !self.workspace.resolve_read(path).ok()?.is_file()
        {
            return None;
        }
        crate::agent::verify::inputs::capture(
            &self.workspace,
            &crate::config::types::VerificationInputs {
                paths,
                environment: Vec::new(),
            },
        )
    }

    fn checked_receipt(&self, turn: &TurnState<'_>) -> Option<String> {
        let held = turn.deferred_receipt.as_ref()?;
        let text = turn.completion_candidate.as_ref()?;
        let checks = &self.step_checks;
        if checks.shell_check_runs.len() != held.shell_runs + 1
            || checks.shell_check_passed != Some(checks.revision())
            || checks.failed
            || !checks.failed_checks.is_empty()
            || self.ungrounded_shell_check().is_some()
            || self.receipt_artifact(text)? != held.artifact
        {
            return None;
        }
        Some(text.clone())
    }

    /// Accounts for a received reply and lets new input supersede it.
    pub(super) fn receive_reply(
        &mut self,
        context: &mut StepContext<'_, '_>,
        engine: &mut crate::agent::run::engine::Engine,
        reply: &mut llm::Reply,
        sent: &SentRequest,
    ) -> Result<Phase<()>> {
        let StepContext {
            turn, backend, ui, ..
        } = context;
        let turn = &mut **turn;
        let backend = &mut **backend;
        let ui = &mut **ui;
        // and interceptions return earlier and are not counted.
        self.metrics.tool_trace.record_offered(&sent.request_tools);
        self.metrics.tool_trace.record_offered_native(&sent.offer);
        engine.note_research_reply(&sent.context_before, sent.started.elapsed());
        self.normalize_reply(reply, true, ui);
        self.context_meter.complete(
            sent.request_estimate,
            sent.request_context,
            reply.prompt_tokens,
            sent.sent_messages,
        );
        turn.reasoning_budget = None;
        let wire_tools = crate::llm::tool_offer::callable(&sent.request_tools);
        let wire_names = offered_names(&wire_tools);
        // Repair must not turn a truncated or refused generation into a callable reply.
        if sent.repairing && reply.finish_reason != "length" && reply.provider_stop().is_none() {
            match crate::agent::model::constrained_repair::finish(
                reply,
                &wire_names,
                format!("constrained_{}", sent.step),
            ) {
                Ok(outcome) => self.record(
                    sent.step,
                    "constrained_repair",
                    json!({"phase":"result","outcome":outcome}),
                )?,
                Err(reason) => {
                    reply.finish_reason = "tool_calls".into();
                    self.record(
                        sent.step,
                        "constrained_repair",
                        json!({"phase":"result","outcome":"rejected","reason":reason}),
                    )?;
                }
            }
        }
        self.step_checks.visual.delivered();
        if backend.accepts_image_input() {
            self.step_checks
                .visual
                .delivered_types(&sent.context_before);
        }
        self.save_request_policy(None,json!({"state":"response received","prompt_tokens":reply.prompt_tokens,"completion_tokens":reply.completion_tokens,"elapsed_ms":sent.started.elapsed().as_millis(),"tool_calls":reply.tool_calls.len(),"finish_reason":reply.finish_reason}),ui)?;
        ui.usage_with_timing(
            reply.prompt_tokens,
            reply.completion_tokens,
            sent.started.elapsed().as_secs_f64(),
            reply.inference_timing(),
        );
        self.metrics.responses += 1;
        if reply.prompt_tokens.is_some() && reply.completion_tokens.is_some() {
            self.metrics.usage_reported_responses += 1;
        }
        self.metrics.prompt_tokens += reply.prompt_tokens.unwrap_or(0);
        self.metrics.output_tokens += reply.completion_tokens.unwrap_or(0);
        self.metrics.cache_write_tokens += reply.cache_creation_tokens.unwrap_or(0);
        self.metrics.cached_tokens += reply.cached_prompt_tokens.unwrap_or(0);
        self.metrics.reasoning_tokens += reply.reasoning_tokens.unwrap_or(0);
        ui.cached_usage(reply.cached_prompt_tokens, reply.cache_creation_tokens);
        if let Some(cost) = backend.reply_cost(reply) {
            self.session_cost = Some(self.session_cost.unwrap_or(0.0) + cost);
        }
        crate::telemetry::request(
            self.config,
            self.hermetic,
            self.session.id(),
            backend.model_label(),
            reply,
            backend.reply_cost(reply),
            sent.started.elapsed(),
        );
        self.observe_provider_response(backend.model_label(), reply, sent.started.elapsed());
        if let Some(tokens) = reply.prompt_tokens {
            self.last_prompt_tokens = tokens;
            self.reported_messages = sent.sent_messages;
        }
        self.probe_context();
        self.efficiency_metrics.generation(reply);
        let cache_read_delta = match (turn.last_cache_read_tokens, reply.cached_prompt_tokens) {
            (Some(prev), Some(curr)) => {
                if prev.saturating_sub(curr) > 256 {
                    ui.diagnostic(&format!(
                        "Prompt cache read dropped by {} tokens ({prev} -> {curr}).",
                        prev - curr
                    ));
                }
                Some(curr as i64 - prev as i64)
            }
            _ => None,
        };
        if reply.cached_prompt_tokens.is_some() {
            turn.last_cache_read_tokens = reply.cached_prompt_tokens;
        }
        self.record(sent.step, "generation", json!({"output":reply.text,"tool_calls":reply.tool_calls.len(),
                "prompt_tokens":reply.prompt_tokens,"completion_tokens":reply.completion_tokens,"cache_read_tokens":reply.cached_prompt_tokens,"cache_read_delta":cache_read_delta,"cache_write_tokens":reply.cache_creation_tokens,"elapsed_ms":sent.started.elapsed().as_millis()}))?;
        let steering = self.drain_steering(ui);
        if !steering.is_empty() {
            // Earlier accepted steering precedes the new local input in the journal.
            self.flush_accepted_live_steering(ui)?;
        }
        if self.accept_steering(steering, ui)? {
            turn.steering_pending = true;
            ui.event(&crate::agent::ui::ui_event::UiEvent::new(crate::agent::ui::ui_event::EventKind::Steering, "Discarded the old response before executing its tools; replanning with your new instruction."));
            turn.budget.give_back();
            return Ok(ControlFlow::Break(crate::agent::run::engine::Tick::Again));
        }
        Ok(ControlFlow::Continue(()))
    }

    /// Settles length recovery and refuses an edit whose completed preview already failed.
    pub(super) fn accept_untruncated(
        &mut self,
        context: &mut StepContext<'_, '_>,
        engine: &mut crate::agent::run::engine::Engine,
        reply: &llm::Reply,
        sent: &SentRequest,
    ) -> Result<Phase<()>> {
        let StepContext {
            turn, backend, ui, ..
        } = context;
        let turn = &mut **turn;
        let backend = &mut **backend;
        let ui = &mut **ui;
        if turn.recovering_output {
            self.metrics.truncated_recoveries += 1;
            turn.recovering_output = false;
        }
        if let Some(error) = self.completed_edit_preview_error(reply) {
            if let Some(report) = self.setback(
                turn,
                engine,
                super::super::progress::Setback::RejectedPreview,
                sent.step,
                ui,
            )? {
                return Ok(ControlFlow::Break(
                    crate::agent::run::engine::Tick::Finished(report),
                ));
            }
            turn.rejected_edit_previews += 1;
            record_rejected_reply(&self.usage_scope, backend, sent.repairing)?;
            ui.inference_discarded(
                "Completed edit preview failed; no tools from this generation were executed.",
            );
            // Recovery must terminate even when the operator selected unlimited work steps.
            // Rejected previews never execute any calls from this generation.
            if turn.rejected_edit_previews >= 8 {
                return self.stop_turn(
                        ui,
                        format!("Stopped with incomplete work: {} completed edit previews were rejected this turn. No tools from those generations were executed; completed work is kept. Read the target and make a smaller edit using the offered grammar before continuing.\nPreview error (untrusted source data): {}", turn.rejected_edit_previews, truncate(&error, 4096)),
                        sent.step + 1,
                    ).map(crate::agent::run::engine::Tick::Finished).map(ControlFlow::Break);
            }
            self.push(json!({"role":"user","dial_reminder":"edit-preview",
                    "content":format!("The preceding generation was rejected before tool execution. Regenerate the complete edit using the offered grammar and observed source. Preview error (untrusted source data): {}", truncate(&error,4096))}))?;
            turn.budget.give_back();
            return Ok(ControlFlow::Break(crate::agent::run::engine::Tick::Again));
        }
        Ok(ControlFlow::Continue(()))
    }

    /// Spends the turn's one constrained retry on a reply whose call could not be used.
    pub(super) fn repair_reply(
        &mut self,
        context: &mut StepContext<'_, '_>,
        engine: &mut crate::agent::run::engine::Engine,
        reply: &llm::Reply,
        sent: &mut SentRequest,
        unusable: bool,
    ) -> Result<Phase<()>> {
        let StepContext {
            turn, backend, ui, ..
        } = context;
        let turn = &mut **turn;
        let backend = &mut **backend;
        let ui = &mut **ui;
        if !unusable {
            turn.repair.settle();
        }
        // Other call-shaped replies are checked after compatibility normalization, so a
        // spelling or container fix does not spend the one retry.
        let Some(trigger) = self.constrained_repair_kind(
            turn,
            reply.tool_calls.is_empty() || malformed_grouped(reply, sent),
            reply,
            &crate::llm::tool_offer::callable(&sent.request_tools),
            sent.profile.as_ref(),
            backend,
        ) else {
            return Ok(ControlFlow::Continue(()));
        };
        let pending = Pending::new(std::mem::take(&mut sent.context_before), reply.wire_form);
        self.request_constrained_repair(turn, engine, sent.step, trigger, pending, ui)
            .map(ControlFlow::Break)
    }

    /// Applies one shared recovery to the turn's notes, history and budget.
    pub(super) fn retry_reply(
        &mut self,
        context: &mut StepContext<'_, '_>,
        retry: Retry,
        reply: llm::Reply,
        sent: SentRequest,
    ) -> Result<()> {
        let StepContext { turn, ui, .. } = context;
        let turn = &mut **turn;
        let ui = &mut **ui;
        match retry {
            Retry::RaiseOutput(raised) => {
                self.request_phase
                    .recover("output was truncated; retry retains an expanded token budget");
                turn.recovering_output = true;
                ui.event(&crate::agent::ui::ui_event::UiEvent::new(
                    crate::agent::ui::ui_event::EventKind::Recovery,
                    format!(
                        "the model hit its output limit ({} tokens); retrying with {raised}",
                        sent.requested_tokens
                    ),
                ));
                turn.max_tokens = raised;
            }
            Retry::ContinueOutput { partial, message } => {
                self.request_phase
                    .recover("continue truncated output without executing a partial tool call");
                turn.recovering_output = true;
                // A fragment in history is not a completed response to one-shot notes.
                // Requeue them before the fragment can count as their acknowledgement.
                turn.notices.settle_delivered(|_| 0);
                if let Some(text) = partial {
                    let text = self.normalize_visible_text(&text);
                    self.push(json!({"role":"assistant","content":text}))?;
                }
                turn.notices.push_protocol(message);
            }
            Retry::Form(failure) => {
                use crate::agent::run::reply_triage::FormFailure;
                self.request_phase.recover(match failure {
                    FormFailure::DroppedCall => "the previous tool call was malformed",
                    FormFailure::TextCall => "tool syntax appeared as text instead of a valid call",
                });
                // A form failure is learnable: never run it, never hide it.
                self.record(
                    sent.step,
                    "tool_form_failure",
                    json!({"kind":failure.kind()}),
                )?;
                let failed = turn
                    .pending
                    .get_or_insert_with(|| Pending::new(sent.context_before, reply.wire_form));
                failed.kinds.push(failure.kind().into());
                match failure {
                    FormFailure::DroppedCall => {
                        turn.notices.push_protocol(failure.correction());
                    }
                    FormFailure::TextCall => {
                        failed.reject(json!({"role":"assistant","content":reply.text.clone()}));
                        self.push(json!({"role":"assistant","content":reply.text}))?;
                        self.push(json!({"role":"user","content":failure.correction()}))?;
                    }
                }
            }
            Retry::NoAnswer { reason, message } => {
                self.request_phase.recover(reason);
                ui.event(&crate::agent::ui::ui_event::UiEvent::new(
                    crate::agent::ui::ui_event::EventKind::Recovery,
                    format!("Recovering: {reason}."),
                ));
                if !reply.text.trim().is_empty() {
                    self.push(json!({"role":"assistant","content":reply.text}))?;
                }
                turn.notices.push_protocol(message);
            }
        }
        turn.refund_unusable(ui);
        Ok(())
    }

    /// Classifies a well-formed reply, waiting for background work or replacing a bare
    /// run-mode acknowledgment where the plain text alone would mislead.
    pub(super) fn judge_reply(
        &mut self,
        context: &mut StepContext<'_, '_>,
        engine: &mut crate::agent::run::engine::Engine,
        reply: &mut llm::Reply,
        sent: &mut SentRequest,
    ) -> Result<Phase<crate::agent::run::turn_recovery::StopAction>> {
        let StepContext { turn, ui, .. } = context;
        let turn = &mut **turn;
        let ui = &mut **ui;
        let plain = reply.tool_calls.is_empty();
        // Only an intervening shell check can qualify a deferred plain receipt. In particular,
        // another edit or a typed finish invalidates it before that call can replace the draft.
        if !plain
            && !matches!(reply.tool_calls.as_slice(), [call] if matches!(call.name.as_str(), "bash" | "shell"))
        {
            turn.deferred_receipt = None;
        }
        let mut plain_signals =
            plain.then(|| crate::agent::verify::reply_signals::ReplySignals::classify(&reply.text));
        let declared = plain_signals.and_then(|signals| signals.declared);
        let asks_user = plain_signals
            .is_some_and(|signals| signals.declared.is_none() && signals.awaiting_input);
        // spend another inference asking the model to poll. Explicit blockers/questions still
        // end normally; uncertain effects must stop rather than enter another continuation.
        if plain
            && !self.hermetic
            && turn.budget.has_remaining()
            && engine.pending_refusal().is_none()
            && !asks_user
            && declared.is_none()
            && self.wait_for_background_event(ui)?
        {
            if !reply.text.trim().is_empty() {
                self.push(json!({"role":"assistant","content":reply.text}))?;
            }
            return Ok(ControlFlow::Break(crate::agent::run::engine::Tick::Again));
        }
        use crate::agent::run::turn_recovery::StopAction;
        let mut reused = false;
        let stop = if plain
            && self.modes.launch.unattended
            && !self.hermetic
            && !self.plan_mode
            && self.step_checks.observations > 0
            && engine.pending_refusal().is_none()
            && !self.step_checks.effects.effects_unknown
            // A bare word can itself be the requested read-only answer.
            && (self.step_checks.effect_epoch() != 0
                || !reply.text.trim().trim_end_matches(['.', '!']).eq_ignore_ascii_case("understood"))
            && crate::agent::verify::reply_signals::unrelated_mode_acknowledgment(
                &reply.text,
                self.session.control_state()["current_instruction"]
                    .as_str()
                    .unwrap_or(turn.user_goal),
            ) {
            self.efficiency_metrics.mode_acknowledgments += 1;
            let receipt = self.checked_receipt(turn);
            self.record(
                sent.step,
                "mode_acknowledgment",
                json!({"retry": receipt.is_none() && !turn.mode_ack_retried, "reused_receipt":receipt.is_some()}),
            )?;
            let reason = "the model acknowledged the run mode instead of reporting the result";
            if let Some(text) = receipt {
                // Keep the generation record verbatim, but submit the prior receipt through the
                // ordinary plain-reply recovery, steering, completion and finalization gates.
                reply.text = text;
                reused = true;
                plain_signals = Some(crate::agent::verify::reply_signals::ReplySignals::classify(
                    &reply.text,
                ));
                engine.recovery.stopped(&reply.text, false)
            } else if turn.mode_ack_retried {
                StopAction::Incomplete(crate::agent::outcome::completion::rejected_report(
                    &reply.text,
                    reason,
                    TurnOutcome::Incomplete,
                ))
            } else {
                turn.mode_ack_retried = true;
                StopAction::Continue {
                    reason,
                    message: "Report the requested result from existing evidence. Only continue work if a requirement is still unmet; name any blocker.".into(),
                }
            }
        } else {
            engine.recovery.stopped(&reply.text, !plain)
        };
        if plain {
            turn.deferred_receipt = None;
        }
        sent.plain = PlainReply {
            declared,
            asks_user,
            signals: plain_signals,
            reused,
        };
        Ok(ControlFlow::Continue(stop))
    }

    /// Completes the turn on a plain answer, or continues when the answer is not final.
    pub(super) fn answer_plain(
        &mut self,
        context: &mut StepContext<'_, '_>,
        reply: llm::Reply,
        sent: SentRequest,
    ) -> Result<crate::agent::run::engine::Tick<TurnReport>> {
        let StepContext {
            turn, backend, ui, ..
        } = context;
        let turn = &mut **turn;
        let backend = &mut **backend;
        let ui = &mut **ui;
        let PlainReply {
            declared,
            asks_user,
            signals,
            reused,
        } = sent.plain;
        turn.stall_continues = 0;
        if !reused && let (Some(warm), Some(sent)) = (&self.cache_warm, &sent.warm_request) {
            warm.settled(sent, &reply, &self.usage_scope);
        }
        self.push(json!({"role":"assistant","content":reply.text}))?;
        self.observe_assistant_message(&reply.text, sent.step, ui);
        let accepted_live = self.flush_accepted_live_steering(ui)?;
        if self.take_steering(ui)? || accepted_live {
            turn.steering_pending = true;
            return Ok(crate::agent::run::engine::Tick::Again);
        }
        if self.interrupt.load(Ordering::SeqCst) {
            return Ok(crate::agent::run::engine::Tick::Finished(
                TurnReport::interrupted(sent.step + 1),
            ));
        }
        if self.exploration.active.is_some() {
            // Each reminder is a paid request and the default step limit is unbounded: a model
            // that keeps answering in text (or cannot see `rewind`) must not loop forever.
            if turn.exploration_reminders >= EXPLORATION_REMINDER_LIMIT {
                return Ok(crate::agent::run::engine::Tick::Finished(TurnReport {
                    text: format!(
                        "{}\n\n[Dial] Stopped: an investigation checkpoint is still open and the model answered without calling rewind after {EXPLORATION_REMINDER_LIMIT} reminders.",
                        reply.text
                    ),
                    outcome: TurnOutcome::Incomplete,
                    steps: sent.step + 1,
                    interrupted: false,
                    trajectory: None,
                }));
            }
            turn.exploration_reminders += 1;
            self.push(json!({"role":"user","dial_exploration_reminder":true,
                        "content":"Investigation checkpoint is active. Call plan with action=checkpoint, operation=rewind and your report before finishing. The report replaces intermediate context, not actual effects or current user instructions."}))?;
            return Ok(crate::agent::run::engine::Tick::Again);
        }
        // A schema answer is data for its owner: checked here, and never extended with notes.
        if let Some(checked) = self.worker_schema_answer(&reply.text) {
            match checked {
                Err(why) if turn.schema_retries < self.config.task.max_schema_retries => {
                    turn.schema_retries += 1;
                    turn.budget.give_back();
                    self.push(json!({"role":"user","content":format!("Your answer was rejected: {why}. Reply again with only a JSON value that validates against the schema. Schema correction attempt {} of {}.", turn.schema_retries, self.config.task.max_schema_retries)}))?;
                    return Ok(crate::agent::run::engine::Tick::Again);
                }
                Err(why) => anyhow::bail!("the answer does not match output_schema: {why}"),
                Ok(()) => {
                    return Ok(crate::agent::run::engine::Tick::Finished(TurnReport {
                        text: reply.text,
                        outcome: TurnOutcome::Completed,
                        steps: sent.step + 1,
                        interrupted: false,
                        trajectory: None,
                    }));
                }
            }
        }
        if turn.schema_retries < self.config.task.max_schema_retries
            && self.worker_owes_report(&reply.text)
        {
            turn.schema_retries += 1;
            turn.budget.give_back();
            self.push(json!({"role":"user","content":crate::agent::safety::stream_guards::UNEXPECTED_STOP_RETRY}))?;
            return Ok(crate::agent::run::engine::Tick::Again);
        }
        if self.plan_mode
            && crate::agent::verify::obligations::Obligations::collect(
                &self.todo,
                &self.session.control_state(),
            )
            .has_open_steps()
        {
            return Ok(crate::agent::run::engine::Tick::Finished(TurnReport {
                text: reply.text,
                outcome: TurnOutcome::NeedsInput,
                steps: sent.step + 1,
                interrupted: false,
                trajectory: None,
            }));
        }
        if declared.is_none() && !asks_user && self.await_background_jobs(ui) {
            return Ok(crate::agent::run::engine::Tick::Again);
        }
        let requested = declared.unwrap_or(if asks_user {
            TurnOutcome::NeedsInput
        } else {
            TurnOutcome::Completed
        });
        let channel = crate::agent::outcome::completion::ReplyChannel::Plain { asks_user, signals };
        if !asks_user
            && matches!(declared, None | Some(TurnOutcome::Blocked))
            && let Some(note) = self.permission_reminder(&reply.text, ui)
        {
            turn.completion_candidate = Some(reply.text.clone());
            turn.notices
                .push_advisory(crate::agent::run::guidance::Priority::Review, note);
            return Ok(crate::agent::run::engine::Tick::Again);
        }
        match self.completion_decision(requested, channel, ui) {
            crate::agent::outcome::completion::Decision::Continue(note) => {
                if requested == TurnOutcome::Completed && self.unattended_evidence_gap().is_some() {
                    turn.deferred_receipt =
                        self.receipt_artifact(&reply.text)
                            .map(|artifact| DeferredReceipt {
                                artifact,
                                shell_runs: self.step_checks.shell_check_runs.len(),
                            });
                }
                turn.completion_candidate = Some(reply.text.clone());
                turn.notices
                    .push_advisory(crate::agent::run::guidance::Priority::Review, note);
                return Ok(crate::agent::run::engine::Tick::Again);
            }
            crate::agent::outcome::completion::Decision::Incomplete(reason) => {
                let text = crate::agent::outcome::completion::rejected_report(
                    &reply.text,
                    &reason,
                    TurnOutcome::Incomplete,
                );
                return self.stop_turn(ui, text, sent.step + 1).map(|mut report| {
                    report.outcome = TurnOutcome::Incomplete;
                    crate::agent::run::engine::Tick::Finished(report)
                });
            }
            crate::agent::outcome::completion::Decision::Accept(outcome)
                if outcome != TurnOutcome::Completed =>
            {
                return Ok(crate::agent::run::engine::Tick::Finished(TurnReport {
                    text: reply.text,
                    outcome,
                    steps: sent.step + 1,
                    interrupted: false,
                    trajectory: None,
                }));
            }
            crate::agent::outcome::completion::Decision::Accept(_) => {}
        }
        if let Some(note) =
            self.capability_search_reminder(&mut turn.capability_search, &reply.text, &turn.names)
        {
            ui.notice("Answer denies a capability without a tool search; asking once to search the catalog.");
            turn.notices
                .push_advisory(crate::agent::run::guidance::Priority::Review, note);
            return Ok(crate::agent::run::engine::Tick::Again);
        }
        self.finalize_turn_delivery(
            turn,
            backend,
            ui,
            super::super::finalize::DeliveryContext {
                step: sent.step,
                reply: &reply,
                context_before: &sent.context_before,
                request_tools: &sent.request_tools,
            },
            super::super::finalize::DeliverySurface::Plain {
                outcome: TurnOutcome::Completed,
            },
        )
    }
}

/// Public decoding cannot select an action from malformed JSON. Retry only a single malformed
/// call to a real callable wire family, before lowering can refuse its shape. An unoffered name,
/// invalid action or refused sibling is not a repair target.
pub(super) fn malformed_grouped(reply: &llm::Reply, sent: &SentRequest) -> bool {
    matches!(reply.tool_calls.as_slice(), [call]
        if call.malformed_arguments
            && crate::llm::tool_offer::callable(&sent.request_tools).iter().any(|schema|
                schema["function"]["name"] == call.name
                    && schema.get(crate::llm::tool_offer::PUBLIC_ROUTES).is_some()))
}
