//! Send one request, restore transport state and settle generation-time steering.
use super::*;

impl Agent<'_> {
    pub(super) fn generate_step(
        &mut self,
        context: &mut StepContext<'_, '_>,
        engine: &mut crate::agent::run::engine::Engine,
        prepared: PreparedRequest,
    ) -> Result<Phase<Generation>> {
        let StepContext {
            turn,
            backend,
            schemas: _,
            ui,
        } = context;
        let turn = &mut **turn;
        let backend = &mut **backend;
        let ui = &mut **ui;
        let PreparedRequest {
            step,
            prep_started,
            mut request,
            mut selection,
            request_control,
            local_control,
            request_overhead,
            request_estimate,
            request_context,
            sent_messages,
            lightweight,
            single_call,
            repeat_streak,
        } = prepared;
        // Workers share a provider's request slots; the foreground turn never queues behind them.
        let worker_slot = if self.grant.is_some() {
            let Some(slot) = self.worker_request_slot(ui) else {
                return Ok(self.withdraw_request(turn, step));
            };
            Some(slot)
        } else {
            None
        };
        // One-shot notes stay queued until a reply proves delivery (`TurnState::reply_received`):
        // every path below that discards this request before a reply resends them.
        self.efficiency_metrics
            .request(&request_overhead, lightweight, self.request_phase.phase);
        // Preserved-thinking routes re-send earlier notes; an identical restatement is not repeated.
        self.drop_repeated_notes(&mut request.messages);
        let requested_tokens = request.max_tokens;
        self.record(
            step,
            "tool_call_policy",
            request_control["reliability"]["call_policy"].clone(),
        )?;
        let repairing = turn.repair.take_request();
        let mut request_selection = None;
        if !self.hermetic {
            let mut profile = selection.profile.clone();
            if single_call
                && let Some(profile) = profile.as_mut()
                && crate::config::selection::protocol(
                    &self.auth_config,
                    &self.auth_config.selection(),
                )
                .accepts_parallel_tool_calls()
            {
                profile.capabilities.parallel_tool_calls = Some(false);
            }
            let pending = turn.pending_thinking.is_some();
            let mut automatic_effort = selection.reasoning_effort.is_some();
            self.resolve_turn_effort(turn, profile.as_ref());
            if pending
                && turn.pending_thinking.is_none()
                && turn.turn_effort.is_some()
                && crate::llm::decision::selected(&self.auth_config)
                && let Some(choice) = &self.last_auto_thinking
            {
                ui.omni_activity(&format!("Thinking effort: {choice}"));
            }
            if turn.turn_effort.is_none()
                && let Some(profile) = profile.as_mut()
            {
                let signal = if self.step_checks.failed {
                    crate::adaptive::OutputEffortSignal::CheckFailure
                } else if turn.edit_churn.has_pressure() {
                    crate::adaptive::OutputEffortSignal::RewritePressure
                } else if self.request_phase.phase == crate::config::adaptive::Phase::Recovery {
                    crate::adaptive::OutputEffortSignal::Recovery
                } else {
                    crate::adaptive::OutputEffortSignal::Routine
                };
                if let Some(effort) =
                    crate::adaptive::experimental_output_effort(&self.auth_config, profile, signal)
                {
                    profile.reasoning_effort = Some(effort);
                    automatic_effort = true;
                }
            }
            if let (Some(effort), Some(profile)) = (turn.turn_effort, profile.as_mut())
                && let Some(clamped) =
                    crate::judgment::clamp_effort(effort, &profile.capabilities.reasoning_efforts)
            {
                profile.reasoning_effort = Some(clamped);
                automatic_effort = true;
            }
            // Adjust only this request, never the saved profile or the turn's chosen effort.
            if automatic_effort
                && !repairing
                && !Self::thinking_pinned(backend.model_profile())
                && self.external_thinking_instruction().is_none()
                && !self.preserved_thinking_route()
                && backend.allows_inference_restart()
                && let Some(profile) = profile.as_mut()
            {
                let review = turn
                    .review_restart_evidence
                    .as_ref()
                    .filter(|_| carried(&request.messages));
                let progress = if turn.turn_effort.is_none()
                    && !turn.recovering_output
                    && turn.reasoning_budget.is_none()
                    && !turn.final_step
                {
                    self.request_phase
                        .progress_effort(self.config, profile, review.is_some())
                } else {
                    None
                };
                let adjustment = progress.or_else(|| {
                    let (nudge, _, _) = review?;
                    crate::adaptive::reduce_review_effort(
                        profile,
                        matches!(nudge, ReasoningNudge::ReviewRetry),
                    )
                    .map(|effort| {
                        (
                            effort,
                            "reduced automatic effort after reasoning interruption",
                        )
                    })
                });
                if let Some((effort, source)) = adjustment {
                    profile.reasoning_effort = Some(effort);
                    selection.reasoning_effort = Some(effort);
                    selection.reasoning_source = source.into();
                }
            }
            // A thinking level the user set just ran in circles: lower it for this retry only.
            if local_control.is_some()
                && !repairing
                && turn.review_restart_evidence.is_some()
                && carried(&request.messages)
                && Self::thinking_pinned(backend.model_profile())
                && let Some(profile) = profile.as_mut()
                && profile.lower_for_loop_retry()
            {
                selection.reasoning_effort = profile.reasoning_effort;
                selection.reasoning_source =
                    "lowered for a retry after reasoning interruption".into();
            }
            // Applied last: external thinking keeps provider reasoning off whatever else chose an effort.
            if self.external_thinking_instruction().is_some()
                && let Some(profile) = profile.as_mut()
            {
                profile.reasoning_effort = Some(crate::llm::profiles::ReasoningEffort::None);
            }
            if repairing {
                let model = self.auth_config.selection();
                let profile = profile.get_or_insert_with(|| {
                    crate::llm::profiles::ModelProfile::minimal(&model.provider, &model.model)
                });
                profile.tool_repair = true;
            }
            let effective = local_control.as_ref().map(|local| {
                crate::adaptive::local_request_settings(
                    &request,
                    profile.as_ref(),
                    local,
                    &selection.sampling_source,
                )
            });
            let inference_controls = if self.auth_config.selection().provider == "anthropic" {
                let controls = backend.anthropic_request_controls(&request, profile.as_ref())?;
                self.record(step, "inference_controls", controls.clone())?;
                Some(controls)
            } else {
                None
            };
            backend.next_request_profile(crate::llm::profiles::request_tiers_for(
                profile,
                &self.auth_config.selection(),
                self.auth_config.effective_service_tier(),
                self.auth_config.extended_context,
            )?);
            let signature = json!([
                selection.enabled,
                selection.phase,
                selection.temperature,
                selection.top_p,
                selection.max_tokens,
                selection.reasoning_effort
            ])
            .to_string();
            if signature != turn.policy_signature {
                turn.policy_signature = signature;
                if selection.enabled {
                    ui.diagnostic(&format!(
                        "Policy: {} → {} · temp {} · output {} · /policy shows why",
                        selection.task,
                        selection.phase.label(),
                        selection
                            .temperature
                            .map(|t| t.to_string())
                            .unwrap_or("provider-controlled".into()),
                        selection.max_tokens
                    ));
                }
            }
            let mut control = request_control;
            if let Some(controls) = inference_controls {
                control["inference_controls"] = controls;
            } else if let Some(object) = control.as_object_mut() {
                object.remove("inference_controls");
            }
            control["reliability"]["interface"] = json!(if single_call {
                "compact single call"
            } else {
                "standard"
            });
            // Session snapshot of this turn: reuses the turn's record and actual interface, no probe.
            control["reliability"]["route"] = crate::reliability::route_snapshot(
                self.config,
                self.context_window(),
                turn.measured.as_ref(),
                single_call,
            );
            control["reliability"]["current_tools"] = json!(turn.names);
            self.session.set_control_state(control)?;
            let mut selected = serde_json::to_value(&selection)?;
            // Keep the exact call contract with the existing per-request policy/history.
            selected["call_policy"] =
                self.session.control_state()["reliability"]["call_policy"].clone();
            if let Some(effective) = effective {
                selected["temperature"] = effective["temperature"].clone();
                selected["top_p"] = effective["top_p"].clone();
                selected["max_tokens"] = effective["max_tokens"].clone();
                selected["effective"] = effective;
            }
            request_selection = Some(selected);
        }
        // The headroom gate used this exact projected request, including transient guidance.
        self.record(
            step,
            "request_overhead",
            serde_json::to_value(&request_overhead)?,
        )?;
        let started = Instant::now();
        let timeout = self.request_timeout();
        if let Some(selected) = request_selection {
            self.record(step, "request_policy", selected.clone())?;
            self.save_request_policy(Some(selected), json!({"state":"awaiting response"}), ui)?;
        }
        let interrupt = self.interrupt.clone();
        // Steering cancels only this generation, never the whole user turn or
        // independent workers that share the ordinary interrupt flag.
        let generation_scope = turn.cancel.inference();
        let generation_cancel = generation_scope.flag();
        let mut steered_during_generation = false;
        // `--max-time` passing mid-generation cancels only this generation; the turn then stops.
        let mut deadline_cancelled = false;
        let mut steering_error = None;
        let live_steering_key = backend.live_steering_key();
        let mut live_steering = LiveSteering::default();
        let mut rule_monitor = turn
            .rule_catalog
            .monitor(&turn.rule_root, &turn.rule_state, "main");
        use crate::agent::run::public_tools;
        let offer = crate::llm::tool_offer::callable(&request.tools).into_owned();
        let request_temperature = request.temperature;
        let request_max_tokens = request.max_tokens;
        let request_seed = request.seed;
        let mut provider_request = self.provider_request_with(&request, ui)?.unwrap_or(request);
        // Request hooks can wait, so mail that arrived meanwhile still replaces this request.
        if worker_slot.is_some() && !self.worker_request_current(ui) {
            return Ok(self.withdraw_request(turn, step));
        }
        // Validate/project native contracts and run provider hooks first. The wire facade is
        // derived afterwards from a trusted, request-scoped native offer, never hook metadata.
        if !self.hermetic {
            public_tools::project_request(self, &mut provider_request, &offer);
        }
        let prefix = self.request_prefix.observe(
            &self.auth_config.selection().display_name(),
            &provider_request,
        );
        self.record(step, "request_prefix", serde_json::to_value(&prefix)?)?;
        self.efficiency_metrics.prefix(&prefix);
        prefix.invalidation.count_reset(&mut self.prefix_resets);
        // Wall time before primary inference, including synchronous maintenance and waits.
        self.record(
            step,
            "request_prep",
            json!({"elapsed_ms": prep_started.elapsed().as_millis()}),
        )?;
        ui.diagnostic(&format!(
            "Request prefix: {}; {} stable message bytes",
            prefix.invalidation, prefix.stable_message_bytes
        ));
        // A constrained repair request is tagged as repair; the agent scope is restored after it.
        let previous_usage = repairing.then(|| {
            backend.set_usage_scope(Some(
                self.usage_scope
                    .for_purpose(crate::llm::usage::Purpose::Repair),
            ))
        });
        // Experimental: admitted reads start while the reply still streams (`run/streaming_dispatch.rs`).
        let mut streamed = (!self.hermetic
            && !self.turn_no_tools
            // Scoped owners are checked against the completed, normalized reply before dispatch.
            && !self.has_scoped_selection()
            && !single_call
            && self.effective_config().experimental.streaming_dispatch)
            .then(|| {
                crate::agent::run::streaming_dispatch::StreamingDispatch::new(
                    self.workspace.clone(),
                    self.effective_config().clone(),
                    self.ext.clone(),
                    self.interrupt.clone(),
                    crate::agent::run::streaming_dispatch::Admission {
                        hooks: self.tool_hooks().to_vec(),
                        always: self.always.clone(),
                        schemas: offer.clone(),
                        names: turn.names.clone(),
                        failed_calls: engine.failed_calls(),
                    },
                )
                // Coverage visible when the request was sent; settled reads cannot change it.
                .with_reuse({
                    let full_ids = self.visible_read_ids();
                    engine.reusable_reads(|id| full_ids.contains(id))
                })
                .with_wire_tools(provider_request.tools.clone())
                .with_deferred_tools(
                    (self.direct_deferred_calls()
                        && !repairing
                        && provider_request
                            .tools
                            .iter()
                            .any(|schema| crate::llm::tool_offer::mark_of(schema).callable))
                    .then(|| public_tools::deferred_read_tools(self, &offer))
                    .flatten(),
                )
            });
        // With a configured fallback still untried, failures it accepts come back after a brief
        // retry so the turn fails over instead of waiting out every provider retry first.
        backend.next_request_failover(
            (!self.hermetic && self.fallback_ready())
                .then_some(self.effective_config().retry.fallback_on),
        );
        self.route.note_attempt(backend, &provider_request);
        // `agy` executes its own tools, so do not delegate automatic approval in turns
        // where Dial's sandbox, permission rules or tool hooks would constrain execution.
        let agy_auto_eligible = !self.hermetic
            && !self.has_scoped_selection()
            && !self.plan_mode
            && !repairing
            && self.effective_config().sandbox.mode == crate::config::types::SandboxMode::Off
            && self.tool_hooks().is_empty()
            && !self
                .always
                .iter()
                .any(|rule| rule.effect != crate::agent::safety::approval::Effect::Allow);
        backend.set_agy_approval(agy_auto_eligible.then(|| self.live_approval()));
        use crate::agent::behavior::session_review::{Live, ReasoningNudge, carried};
        let review_base = self.session_review.clone();
        let review_session = self.session.id().to_owned();
        const MAX_REVIEW_RESTARTS: u8 = 3;
        let guards = self.guards_active();
        backend.set_local_loop_guards(guards);
        let review_restart_eligible = guards
            && !repairing
            && turn.review_restarts < MAX_REVIEW_RESTARTS
            && !self.preserved_thinking_route()
            && backend.allows_inference_restart();
        let carried_review = carried(&provider_request.messages);
        let can_take_action = self.external_thinking_instruction().is_none()
            && provider_request
                .tools
                .iter()
                .any(|schema| crate::llm::tool_offer::mark_of(schema).callable);
        let mut review = Live::new(
            &review_session,
            &review_base,
            review_restart_eligible && !carried_review,
            turn.review_stalled_round,
            can_take_action,
        );
        // Each local retry of an actual interruption gets a shorter reasoning window. After
        // MAX_REVIEW_RESTARTS the last attempt runs unwatched, so a slow model can still finish.
        // Ordinary tool-round review notes stay exempt.
        if review_restart_eligible
            && carried_review
            && can_take_action
            && !turn.final_step
            && backend.allows_local_recovery_advisor()
            && turn.review_restart_evidence.is_some()
        {
            review.watch_review_retry();
        }
        if backend.allows_local_recovery_advisor()
            && self.effective_config().experimental.local_recovery_advisor
            && !turn.final_step
        {
            review.capture_advisor_trace();
        }
        turn.loops.site = (!self.hermetic).then(|| crate::agent::behavior::loop_stop::Site {
            dir: self.config.state_dir.join("loops"),
            session: self.session.id().to_owned(),
            step,
        });
        let experimental = self.effective_config().experimental;
        backend.set_hesitation_pivots(
            experimental
                .hesitation_loop_guard
                .then_some(usize::from(experimental.hesitation_loop_pivots)),
        );
        let review_started = Instant::now();
        let mut result = if self.hermetic {
            crate::learn::compute::background_call(self.config, backend, |backend, cancel| {
                chat_with_ui(
                    backend,
                    turn.adapter.as_deref(),
                    &provider_request,
                    ChatOptions {
                        timeout,
                        render_text: false,
                        context_tokens: Some(request_context),
                        recovery: Some(&self.config.request_recovery),
                    },
                    if crate::learn::compute::background_active() {
                        cancel
                    } else {
                        interrupt.clone()
                    },
                    &mut NullUi,
                    &mut |_| {},
                )
            })
        } else {
            let wrap_up_thinking = Arc::clone(&self.wrap_up_thinking);
            let previews = (!self.plan_mode
                && !self.turn_no_tools
                && !self.has_scoped_selection()
                && self.approval() != Approval::Readonly
                && turn.names.iter().any(|n| n == "edit"))
            .then(|| crate::agent::ui::chat::edit_preview::Policy {
                workspace: self.workspace.clone(),
                approval: self.approval(),
                rules: self.always.clone(),
            });
            chat_with_ui_streaming(
                backend,
                turn.adapter.as_deref(),
                &provider_request,
                ChatOptions {
                    timeout,
                    render_text: self.external_thinking_instruction().is_none() && !repairing,
                    context_tokens: Some(request_context),
                    recovery: Some(&self.config.request_recovery),
                },
                generation_cancel.clone(),
                crate::agent::ChatSinks {
                    ui,
                    on_idle: &mut |ui| {
                        self.pump_subagents(ui);
                        if self.modes.launch.expired() {
                            deadline_cancelled = true;
                            generation_cancel.store(true, Ordering::SeqCst);
                        }
                        generation_scope.sync();
                        // The user already chose a separate worker: start it now instead of
                        // making it wait for this reply to finish. The generation is untouched.
                        if let Err(error) = self.start_independent_messages(ui) {
                            steering_error.get_or_insert(error);
                            generation_cancel.store(true, Ordering::SeqCst);
                        }
                        let result = self.steer_during_generation(
                            ui,
                            live_steering_key.as_deref(),
                            &mut live_steering,
                        );
                        match result {
                            Ok(true) => {
                                steered_during_generation = true;
                                generation_cancel.store(true, Ordering::SeqCst);
                            }
                            Ok(false) => {}
                            Err(error) => {
                                steering_error = Some(error);
                                generation_cancel.store(true, Ordering::SeqCst);
                            }
                        }
                    },
                },
                crate::agent::ChatMonitors {
                    previews: previews.as_ref(),
                    review: Some(&mut review),
                    rules: Some(&mut rule_monitor),
                    stream: streamed.as_mut().map(|stream| {
                        stream as &mut dyn crate::agent::run::streaming_dispatch::ToolStream
                    }),
                    wrap_up: Some(wrap_up_thinking),
                    loops: Some(&mut turn.loops),
                },
            )
        };
        self.metrics.tool_trace.generation(
            repairing,
            std::mem::take(&mut engine.after_tool_error),
            review_started.elapsed(),
            result.as_ref().ok(),
            |reply| backend.reply_cost(reply),
        );
        if let Some(stream) = streamed.as_mut() {
            stream.end_reply();
        }
        backend.set_agy_approval(None);
        let review_nudge = result
            .as_ref()
            .err()
            .and_then(|error| error.downcast_ref::<ReasoningNudge>())
            .copied();
        let review_interrupted = review_nudge.is_some();
        self.session_review
            .inference(&review.stream, review_started.elapsed().as_millis() as u64);
        if result.is_ok() && carried_review {
            self.session_review.delivered();
            turn.review_restart_evidence = None;
        }
        // Local models can loop at several steps of one turn: count restarts in a row, so later
        // steps stay watched. The turn's step limit still bounds the total.
        if result.is_ok() && backend.allows_local_recovery_advisor() {
            turn.review_restarts = 0;
        }
        self.publish_session_review(ui);
        self.save_session_review(ui);
        // Matches whose interruptMode let this reply proceed; journaled once the reply is accepted.
        let rule_deferred = std::mem::take(&mut rule_monitor.deferred);
        if let Some(previous) = previous_usage {
            backend.set_usage_scope(previous);
        }
        self.session
            .runtime()
            .check_persistence()
            .map_err(anyhow::Error::msg)?;
        // Also clear a profile if the model worker failed before entering the provider.
        if let Some(observation) = backend.wire_observation() {
            self.record(step, "provider_wire", serde_json::to_value(observation)?)?;
        }
        backend.next_request_profile(None);
        backend.next_request_failover(None);
        if !self.hermetic && !review_interrupted {
            self.observe_main_request(result.is_ok());
        }
        match &result {
            Ok(reply) => {
                self.observe_local_reply(reply, backend);
                self.note_fallback_served(ui);
            }
            Err(error) if !review_interrupted => self.observe_local_failure(error, backend),
            Err(_) => {}
        }
        let mut advisor_action = None;
        if matches!(review_nudge, Some(ReasoningNudge::Repetition))
            && backend.allows_local_recovery_advisor()
            && self.effective_config().experimental.local_recovery_advisor
            && !turn.final_step
            && !steered_during_generation
            && steering_error.is_none()
            && !generation_cancel.load(Ordering::SeqCst)
            && !self.modes.launch.expired()
            && let Some(trace) = review.advisor_trace()
        {
            use super::advisor::{self, TIMEOUT_SECS};
            let request = advisor::request(turn.user_goal, trace, &provider_request);
            // Optional recovery must not turn a refused request hook into a failed turn.
            if let Ok(rewritten) = self.provider_request_with(&request, ui) {
                let mut advice = rewritten.unwrap_or(request);
                advice.tools.clear();
                let usage = backend.set_usage_scope(Some(
                    self.usage_scope
                        .for_purpose(crate::llm::usage::Purpose::Auxiliary),
                ));
                let started = Instant::now();
                let advisor_scope = generation_scope.child();
                let advisor_cancel = advisor_scope.flag();
                let timeout = match self.request_timeout() {
                    0 => TIMEOUT_SECS,
                    remaining => remaining.min(TIMEOUT_SECS),
                };
                ui.diagnostic("Local recovery advisor: selecting one next action from the trace.");
                let choice = backend.with_isolated_request_controls(|backend| {
                    crate::agent::ui::chat::chat_attempt_with_ui(
                        backend,
                        turn.adapter.as_deref(),
                        &advice,
                        ChatOptions {
                            timeout,
                            render_text: false,
                            context_tokens: None,
                            recovery: None,
                        },
                        advisor_cancel.clone(),
                        crate::agent::ChatSinks {
                            ui,
                            on_idle: &mut |ui| {
                                self.pump_subagents(ui);
                                deadline_cancelled |= self.modes.launch.expired();
                                advisor_scope.sync();
                                if deadline_cancelled || started.elapsed().as_secs() >= timeout {
                                    advisor_scope.cancel();
                                }
                            },
                        },
                        crate::agent::ChatMonitors {
                            previews: None,
                            rules: None,
                            stream: None,
                            review: None,
                            wrap_up: None,
                            loops: None,
                        },
                    )
                });
                backend.set_usage_scope(usage);
                self.record_aux_request(backend, &choice, started);
                generation_scope.sync();
                deadline_cancelled |= self.modes.launch.expired();
                if let Some(error) = ui.execution_error() {
                    return Err(anyhow::Error::msg(error));
                }
                if !deadline_cancelled
                    && !generation_cancel.load(Ordering::SeqCst)
                    && !advisor_cancel.load(Ordering::SeqCst)
                    && started.elapsed().as_secs() < timeout
                    && let Some(action) = choice.ok().and_then(advisor::next_action)
                {
                    advisor_action = Some(action);
                }
            }
        }
        drop(worker_slot);
        self.observe_cost_warnings(&mut turn.turn_cost_warn, ui);
        // The projected request is not reused after inference: move its history instead of
        // deep-copying it each iteration. Recovery and training still see the exact bytes sent.
        // Retain the effective request, including hook-rewritten sampling parameters, only
        // when paid warming is enabled. Recovery may subsequently consume its messages.
        let warm_request =
            (!carried_review && self.cache_warm.is_some()).then(|| provider_request.clone());
        let context_before = provider_request.messages;
        let request_tools = provider_request.tools;
        // Receipts still outstanding after the stream ends: wait to their deadline, then commit.
        match self.settle_live_steering(ui, &mut live_steering) {
            Ok(true) => steered_during_generation = true,
            Ok(false) => {}
            Err(error) => {
                steering_error.get_or_insert(error);
            }
        }
        // Undecided input never cancels a live generation or a running tool. Classify only at
        // this safe boundary, before admitting any calls from the completed response.
        if !steered_during_generation
            && !self.interrupt.load(Ordering::SeqCst)
            && self.route_pending_messages(backend, ui)?
        {
            if result.is_ok() {
                record_rejected_reply(&self.usage_scope, backend, repairing)?;
            }
            steered_during_generation = true;
        }
        let rule_hit = result
            .as_ref()
            .err()
            .and_then(|e| e.downcast_ref::<crate::agent::safety::rules::Hit>())
            .cloned();
        let scoped_paths = result.as_ref().ok().and_then(|reply| {
            turn.rule_catalog.pending_paths(
                &turn.rule_root,
                &turn.rule_state,
                "main",
                &reply.tool_calls,
            )
        });
        let interrupted = self.interrupt.load(Ordering::SeqCst);
        if let Some(discard) = classify_generation_discard(
            deadline_cancelled && result.is_err(),
            steering_error,
            steered_during_generation,
            rule_hit,
            scoped_paths,
            interrupted,
        ) {
            // A reply's thinking is bound to the notes this request carried; keep them on the wire
            // whenever the generation completed before a portable-rule discard.
            if result.is_ok() && matches!(discard, GenerationDiscard::PortableRule { .. }) {
                self.record_sent_notes(&context_before, ui);
                record_rejected_reply(&self.usage_scope, backend, repairing)?;
            }
            return self
                .apply_generation_discard(turn, engine, step, started, discard, ui)
                .map(ControlFlow::Break);
        }
        if let Some(nudge) = review_nudge.filter(|_| !interrupted) {
            turn.review_restarts = turn.review_restarts.saturating_add(1);
            if matches!(nudge, ReasoningNudge::ReviewRetry) {
                advisor_action = turn
                    .review_restart_evidence
                    .take()
                    .and_then(|(_, _, action)| action);
            }
            turn.review_restart_evidence = Some((
                nudge,
                review.stream.longest_excerpt().to_owned(),
                advisor_action,
            ));
            // This is Dial's own bounded redirect, not a model failure or an extra work step.
            turn.budget.give_back();
            return Ok(ControlFlow::Break(crate::agent::run::engine::Tick::Again));
        }
        if interrupted && review_interrupted {
            // A user stop takes precedence over restarting with advice.
            result = Err(llm::Interrupted.into());
        }
        // A reply's thinking is bound to the notes this request carried; keep them on the wire.
        if result.is_ok() {
            self.record_sent_notes(&context_before, ui);
        }
        Ok(ControlFlow::Continue(Generation {
            result,
            rule_deferred,
            sent: SentRequest {
                step,
                started,
                single_call,
                repairing,
                requested_tokens,
                request_estimate,
                request_context,
                sent_messages,
                context_before,
                request_tools,
                offer,
                profile: selection.profile,
                temperature: request_temperature,
                max_tokens: request_max_tokens,
                seed: request_seed,
                warm_request,
                repeat_streak,
                streamed,
                plain: PlainReply::default(),
            },
        }))
    }
}

/// Ordered reasons a streaming or completed generation is discarded before tool admission.
enum GenerationDiscard {
    DeadlineCancelled,
    SteeringError(anyhow::Error),
    SteeringSuperseded,
    PortableRule {
        hit: Option<crate::agent::safety::rules::Hit>,
        scoped_paths: Option<std::collections::BTreeSet<String>>,
    },
}

/// Classify generation-discard reasons in deterministic precedence order:
/// `DeadlineCancelled` > `SteeringError` > `SteeringSuperseded` > `PortableRule`.
fn classify_generation_discard(
    deadline_cancelled_err: bool,
    steering_error: Option<anyhow::Error>,
    steered_during_generation: bool,
    rule_hit: Option<crate::agent::safety::rules::Hit>,
    scoped_paths: Option<std::collections::BTreeSet<String>>,
    interrupted: bool,
) -> Option<GenerationDiscard> {
    if deadline_cancelled_err && !interrupted {
        return Some(GenerationDiscard::DeadlineCancelled);
    }
    if let Some(error) = steering_error {
        return Some(GenerationDiscard::SteeringError(error));
    }
    if steered_during_generation && !interrupted {
        return Some(GenerationDiscard::SteeringSuperseded);
    }
    if !interrupted && (rule_hit.is_some() || scoped_paths.is_some()) {
        return Some(GenerationDiscard::PortableRule {
            hit: rule_hit,
            scoped_paths,
        });
    }
    None
}

impl Agent<'_> {
    /// Ends a step whose request was never sent, without charging it.
    fn withdraw_request<T>(&self, turn: &mut TurnState<'_>, step: u32) -> Phase<T> {
        use crate::agent::run::engine::Tick;
        ControlFlow::Break(if self.interrupt.load(Ordering::SeqCst) {
            Tick::Finished(TurnReport::interrupted(step))
        } else {
            turn.budget.give_back();
            Tick::Again
        })
    }

    fn apply_generation_discard(
        &mut self,
        turn: &mut TurnState<'_>,
        engine: &mut crate::agent::run::engine::Engine,
        step: u32,
        started: std::time::Instant,
        discard: GenerationDiscard,
        ui: &mut dyn Ui,
    ) -> Result<crate::agent::run::engine::Tick<TurnReport>> {
        match discard {
            GenerationDiscard::DeadlineCancelled => {
                self.record(
                    step,
                    "deadline_cancelled_generation",
                    json!({"elapsed_ms": started.elapsed().as_millis()}),
                )?;
                self.stop_turn(
                    ui,
                    "Stopped: --max-time deadline reached during a model request; the unfinished generation was discarded.".into(),
                    step + 1,
                )
                .map(crate::agent::run::engine::Tick::Finished)
            }
            GenerationDiscard::SteeringError(error) => Err(error),
            GenerationDiscard::SteeringSuperseded => {
                turn.steering_pending = true;
                self.record(
                    step,
                    "steering_superseded_generation",
                    json!({"elapsed_ms": started.elapsed().as_millis()}),
                )?;
                ui.event(&crate::agent::ui::ui_event::UiEvent::new(
                    crate::agent::ui::ui_event::EventKind::Steering,
                    "Stopped the old generation; replanning with your new instruction.",
                ));
                turn.budget.give_back();
                Ok(crate::agent::run::engine::Tick::Again)
            }
            GenerationDiscard::PortableRule { hit, scoped_paths } => {
                let discarded = scoped_paths.is_some().then_some(
                    "New file-scoped guidance must be delivered before these tools; discarded the entire tool attempt.",
                );
                self.regenerate_for_guidance(turn, engine, step, (hit, scoped_paths), discarded, ui)
            }
        }
    }
}

#[cfg(test)]
mod tests;
