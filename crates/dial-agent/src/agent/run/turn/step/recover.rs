//! Classify provider failures and retain only replies that actually answered this request.
use super::*;

impl Agent<'_> {
    pub(super) fn recover_generation(
        &mut self,
        context: &mut StepContext<'_, '_>,
        engine: &mut crate::agent::run::engine::Engine,
        generation: Generation,
    ) -> Result<Phase<(llm::Reply, SentRequest)>> {
        let StepContext {
            turn,
            backend,
            schemas,
            ui,
        } = context;
        let turn = &mut **turn;
        let backend = &mut **backend;
        let ui = &mut **ui;
        let schemas = &mut **schemas;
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
                    let hints = turn.enrichment.settle_offered(&sent.context_before);
                    self.record_edit_hints(hints, ui);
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
                let hints = turn.enrichment.settle_offered(&sent.context_before);
                self.record_edit_hints(hints, ui);
                self.admit_rule_triggers(turn, &reply, rule_deferred, ui)?;
                reply
            }
            Err(error)
                if error
                    .downcast_ref::<crate::agent::workflow::reasoning::WrapUp>()
                    .is_some()
                    && !self.interrupt.load(Ordering::SeqCst) =>
            {
                turn.reasoning_budget = Some(sent.requested_tokens);
                self.request_phase
                    .recover("the user wrapped up thinking on the previous request");
                self.save_request_policy(
                    None,
                    json!({"state":"wrapped up","elapsed_ms":sent.started.elapsed().as_millis()}),
                    ui,
                )?;
                self.record(
                    sent.step,
                    "wrap_up",
                    json!({"reason":error.to_string(),"elapsed_ms":sent.started.elapsed().as_millis()}),
                )?;
                let carry = error
                    .downcast_ref::<crate::agent::workflow::reasoning::WrapUp>()
                    .and_then(|hit| hit.digest())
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
                let full_ids = self.full_result_ids();
                turn.context_compacted(engine, |id| full_ids.contains(id));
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
                    turn.compaction_retry.reset();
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
                let out_of_memory = crate::llm::errors::is_memory_overflow(&error);
                if out_of_memory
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
                        if out_of_memory {
                            "model server ran out of memory; compacting and retrying"
                        } else {
                            "context window exceeded; compacting and retrying"
                        },
                    ));
                }
                // If the previous request's output ceiling (e.g. 32k sized for a 128k window)
                // exceeds or crowds the current window after a memory-ceiling shrink, cap it to
                // the policy's response reserve before compacting so prompt_budget does not
                // collapse to 0. Truncation recovery can still raise max_tokens later if needed.
                let reserve = self.config.compaction.reserve(self.budget_window());
                let overflow_max_tokens = if reserve > 0
                    && backend.output_budget(sent.requested_tokens) > reserve
                    && crate::agent::compact::compaction::prompt_budget(
                        &self.config.compaction,
                        self.context_window(),
                        backend.output_budget(sent.requested_tokens),
                    ) < crate::agent::compact::compaction::prompt_budget(
                        &self.config.compaction,
                        self.context_window(),
                        reserve,
                    ) / 2
                {
                    turn.max_tokens = reserve;
                    reserve
                } else {
                    sent.requested_tokens
                };
                let overflow_request = Chat {
                    messages: sent.context_before.clone(),
                    tools: sent.offer.clone(),
                    temperature: turn.harness.temperature,
                    max_tokens: overflow_max_tokens,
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
                        turn.compaction_retry.failed_at(sent.request_context);
                        self.record(sent.step, "generation_error", json!({"error":format!("{error:#}"),"compaction_error":format!("{compaction_error:#}"),"elapsed_ms":sent.started.elapsed().as_millis()}))?;
                        if self.interrupt.load(Ordering::SeqCst) {
                            return Ok(ControlFlow::Break(
                                crate::agent::run::engine::Tick::Finished(TurnReport::interrupted(
                                    sent.step + 1,
                                )),
                            ));
                        }
                        // The fixed request (instructions, tool definitions) may be what does not
                        // fit. Try the lean tier once before stopping: `lean_tools` stays set, so a
                        // further overflow in this chain stops below instead of looping.
                        if !self.lean_tools {
                            let fixed_overflow = compaction_error
                                .is::<crate::agent::compact::compaction::FixedContextOverflow>();
                            self.enter_lean_context(turn, schemas)?;
                            if fixed_overflow {
                                // Plan the retry against the policy's response reserve rather
                                // than the model's full output ceiling; truncation recovery can
                                // still raise it if the answer needs more room.
                                let floor = self.config.compaction.reserve(self.budget_window());
                                if floor > 0 && backend.output_budget(turn.max_tokens) > floor {
                                    turn.max_tokens = floor;
                                }
                            }
                            // Retry only when the lean instructions and tools leave room for a
                            // response; otherwise stop with the explanation below.
                            let mut lean_fixed = self.system_messages();
                            lean_fixed.extend(
                                sent.context_before
                                    .iter()
                                    .filter(|m| {
                                        m["dial_transient"] == true
                                            && !matches!(
                                                m["role"].as_str(),
                                                Some("system" | "developer")
                                            )
                                    })
                                    .cloned(),
                            );
                            let lean_tokens = self.projected_tokens(&Chat {
                                messages: lean_fixed,
                                tools: schemas.clone(),
                                temperature: turn.harness.temperature,
                                max_tokens: turn.max_tokens,
                                seed: None,
                            });
                            let lean_budget = crate::agent::compact::compaction::prompt_budget(
                                &self.config.compaction,
                                self.context_window(),
                                backend.output_budget(turn.max_tokens),
                            );
                            if lean_tokens < lean_budget {
                                // The smaller fixed context gives history compaction room again.
                                turn.compaction_retry.reset();
                                self.request_phase.recover(
                                    "context overflow; retrying with lean instructions and tools",
                                );
                                ui.event(&crate::agent::ui::ui_event::UiEvent::new(
                                    crate::agent::ui::ui_event::EventKind::Recovery,
                                    format!("{} and compaction could not make room ({compaction_error:#}); retrying with lean instructions and tools (others load on demand)", if out_of_memory { "model server ran out of memory" } else { "context window exceeded" }),
                                ));
                                turn.budget.give_back();
                                return Ok(ControlFlow::Break(
                                    crate::agent::run::engine::Tick::Again,
                                ));
                            }
                        }
                        let message = if out_of_memory {
                            // The token window is not the limit here, so advice about larger
                            // windows would send the user the wrong way.
                            let detail: String = format!("{error:#}").chars().take(400).collect();
                            format!(
                                "Stopped: the model server ran out of memory for this request ({detail}). Dial could not make the request small enough to fit ({compaction_error:#}). The session and completed work are kept. Free memory by closing other apps or unloading other models, load this model with a smaller context, or use a smaller model, then say \"continue\"."
                            )
                        } else if compaction_error
                            .is::<crate::agent::compact::compaction::NothingToCompact>()
                        {
                            // Only the newest message group is left, so neither compacting nor
                            // "continue" can shrink the request; say what the provider refused.
                            let detail: String = format!("{error:#}").chars().take(400).collect();
                            format!(
                                "Stopped: the model rejected the request as too large for its context ({detail}). There is no earlier conversation to compact: the request is only the latest message plus Dial's system prompt and tool definitions, so compacting or saying \"continue\" will not help. Select a model with a larger context window (for a local model, load it with a larger context or more memory), or send a shorter message."
                            )
                        } else if compaction_error
                            .is::<crate::agent::compact::compaction::FixedContextOverflow>()
                        {
                            format!(
                                "Stopped: the request exceeded the model's context window and compaction could not make room ({compaction_error:#}). Dial's system prompt, tool definitions and retained state alone exceed the window even with lean instructions and tools, so compacting or saying \"continue\" will not help. The session and completed work are kept; select a larger-window model or start a new session."
                            )
                        } else {
                            format!(
                                "Stopped: the request exceeded the model's context window and compaction could not make room ({compaction_error:#}), even with lean instructions and tools. The session and completed work are kept; select a larger-window model or start a new session."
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
                let full_ids = self.full_result_ids();
                turn.context_compacted(engine, |id| full_ids.contains(id));
                turn.budget.give_back();
                return Ok(ControlFlow::Break(crate::agent::run::engine::Tick::Again));
            }
            // The constrained retry is an optional aid. A local server that rejects its schema
            // (grammar compilation, unsupported `response_format`) must not end the session: drop
            // the aid for this turn and resend an ordinary request.
            Err(error) if sent.repairing && !self.hermetic => {
                if let Some(reason) = turn.repair.reject() {
                    turn.notices
                        .push_protocol(crate::agent::prompts::recovery::notice(
                            "tool_contract",
                            &format!(
                                "{reason}. Fix the arguments to match the offered schema and retry."
                            ),
                        ));
                }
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
                // Every retry went in circles too. Ask again as a new step, which checks the turn's
                // limits and waiting messages first. Training still needs the error itself.
                if !self.hermetic && error.is::<llm::errors::ThinkingLoop>() {
                    self.request_phase
                        .recover("the model kept repeating itself; asking again");
                    return Ok(ControlFlow::Break(crate::agent::run::engine::Tick::Again));
                }
                // Transport retries and fallback are exhausted. Pause at the settled tool
                // boundary instead of losing the step count and marking every effect unknown.
                // Only an explicit continuation can start a fresh request; never persist the
                // dropped stream's partial text or calls as an executable assistant reply.
                let class = llm::errors::classify(&error);
                // An unanswered first request has nothing to keep; it stays an error so Retry can
                // replay the prompt.
                if (sent.step > 0 || self.step_checks.effect_epoch() > 0)
                    && !self.step_checks.effects.effects_unknown
                    && engine.pending_refusal().is_none()
                    && class.is_retryable()
                    && !error.is::<llm::errors::ThinkingLoop>()
                    && !llm::errors::is_model_output_rejection(&error)
                {
                    let cause = match class {
                        llm::errors::ErrorClass::RateLimited { .. } => {
                            "the provider rate-limited the request"
                        }
                        _ => "the provider request failed temporarily",
                    };
                    self.step_checks.provider_pause = Some((
                        crate::agent::run::turn_loop::failure_cause(&error),
                        class.label(),
                    ));
                    return self
                        .stop_turn(
                            ui,
                            format!(
                                "Paused: {cause} before the next tool dispatch. Saved file edits: {}. Outside checkpoint tracking: {} shell commands, {} extension calls. When the provider is ready, say \"continue\" to resume from the saved results. Check current state rather than replaying completed actions.",
                                self.step_checks.mutations,
                                self.step_checks.effects.uncheckpointed_shell_commands,
                                self.step_checks.effects.uncheckpointed_extension_calls,
                            ),
                            sent.step + 1,
                        )
                        .map(crate::agent::run::engine::Tick::Finished)
                        .map(ControlFlow::Break);
                }
                return Err(
                    error.context(crate::agent::behavior::failure_guidance::PROVIDER_RECOVERY)
                )
                .map(crate::agent::run::engine::Tick::Finished)
                .map(ControlFlow::Break);
            }
        };
        Ok(ControlFlow::Continue((reply, sent)))
    }
}
