//! Round settlement: refusal, steering, guidance nudges, coaching, stop/finish handling and
//! tool-recovery capture after every call of one reply has run.
use super::*;

impl Agent<'_> {
    pub(super) fn settle_round(
        &mut self,
        turn: &mut TurnState<'_>,
        engine: &mut crate::agent::run::engine::Engine,
        backend: &mut Backend,
        schemas: &mut Vec<Value>,
        ui: &mut dyn Ui,
        round: Round,
    ) -> Result<crate::agent::run::engine::Tick<TurnReport>> {
        let mut progress = engine.take_round_progress();
        let Round {
            step,
            single_call,
            reply,
            context_before,
            request_tools,
            temperature,
            max_tokens,
            seed,
            outcome,
            repeat_streak,
            ..
        } = round;
        let ToolOutcome {
            narration_warning,
            short_circuited,
            form_kinds,
            rejected_calls,
            execution_failed,
            observed_check_failure,
            checked: round_checked,
            failing_tests: round_failing_tests,
            unnamed_failures: round_unnamed_failures,
            stop,
            succeeded: round_succeeded,
            last_tool_failure,
            edit_failed,
            finished,
            steering: round_steering,
            portable_batch_intercepted,
        } = outcome;
        progress = super::progress_machine::normalize_round_progress(
            progress,
            short_circuited,
            execution_failed,
            observed_check_failure,
            !form_kinds.is_empty(),
        );
        turn.review_stalled_round = progress == crate::agent::run::engine::RoundProgress::Stalled;
        if let Some(reason) = engine.pending_refusal() {
            self.accept_steering(round_steering, ui)?;
            return self
                .stop_turn(ui, stop.unwrap_or_else(|| reason.to_owned()), step + 1)
                .map(crate::agent::run::engine::Tick::Finished);
        }
        // A deadline or cost cap reached during this round: stop before settlement spends more
        // (rollover, automatic escalation, coach review) and before another request. A final
        // answer from this round is still delivered, without further model calls.
        let boundary = self.stop_boundary();
        if finished.is_none()
            && let Some(reason) = boundary.clone()
        {
            self.accept_steering(round_steering, ui)?;
            return self
                .stop_turn(ui, reason, step + 1)
                .map(crate::agent::run::engine::Tick::Finished);
        }
        if portable_batch_intercepted && turn.rule_state.callback_retry() {
            // One inference retry per intercepted cell/batch, charged to the shared
            // portable-rule budget. Already completed/prefetched reads retain their results.
            turn.budget.give_back();
        }
        if self.accept_steering(round_steering, ui)? || self.take_steering(ui)? {
            turn.steering_pending = true;
            ui.event(&crate::agent::ui::ui_event::UiEvent::new(crate::agent::ui::ui_event::EventKind::Steering, "Kept completed tool results and skipped unstarted old actions; replanning with your new instruction."));
            return Ok(crate::agent::run::engine::Tick::Again);
        }
        // The first identical repeat past the escalation is answered with references; a model
        // that repeats it again is not changing approach, so the turn stops instead of spending
        // further requests on references to references.
        if let Some(hard_stop) = super::progress_machine::repeated_call_hard_stop(
            short_circuited,
            repeat_streak.as_ref(),
        ) {
            self.record(step, hard_stop.event_kind, hard_stop.event_data)?;
            let mut report = self.stop_turn(ui, hard_stop.reason, step + 1)?;
            report.outcome = hard_stop.outcome;
            return Ok(crate::agent::run::engine::Tick::Finished(report));
        }
        let mut registered_check_failed = false;
        if let Some(check) = self.auto_registered_checks(ui) {
            let results = check
                .data
                .as_ref()
                .and_then(|data| data["results"].as_array());
            if let Some(results) = results {
                registered_check_failed = results
                    .iter()
                    .any(|result| result["reused"] != true && result["status"] != "passed");
                let verdict = results
                    .iter()
                    .map(|result| result["status"].as_str().unwrap_or("unverified"))
                    .collect::<Vec<_>>()
                    .join(",");
                engine.note_check_verdict(&verdict);
            }
            let receipts: Vec<_> = results
                .into_iter()
                .flatten()
                .map(|result| {
                    let mut receipt = json!({
                        "name": result["name"],
                        "status": result["status"],
                        "evidence_ref": result["evidence_ref"],
                    });
                    if result["status"] != "passed" {
                        receipt["command"] = result["command"].clone();
                        receipt["process"] = result["process"].clone();
                    }
                    receipt
                })
                .collect();
            self.push(crate::agent::run::guidance::note(
                crate::agent::run::guidance::Priority::Review,
                format!(
                    "<dial-notice kind=\"registered_acceptance\">{}\n{}</dial-notice>",
                    check.text,
                    serde_json::to_string(&receipts)?,
                ),
            ))?;
        }
        if let Some(finish) = finished.as_ref() {
            // A terminal batch can itself reach the recovery cap; retain its candidate before
            // the shared policy returns the blocked report instead of publishing completion.
            turn.completion_candidate = Some(finish.text.clone());
        }
        if let Some(report) = self.tool_progress(turn, engine, progress, step, ui)? {
            return Ok(crate::agent::run::engine::Tick::Finished(report));
        }
        if portable_batch_intercepted {
            if !turn.rule_state.callback_retry() {
                let reason = if turn.rule_state.callback_pending() {
                    "Portable guidance regeneration limit reached; the intercepted callback and remaining unstarted batch actions were refused. Completed work is preserved."
                } else {
                    "Portable callback guidance could not be journaled; remaining unstarted actions were refused. Restore writable session storage before continuing."
                };
                return self
                    .stop_turn(ui, reason.into(), step + 1)
                    .map(crate::agent::run::engine::Tick::Finished);
            }
            turn.names = self.offered();
            *schemas = self.schemas(&turn.names)?;
            return Ok(crate::agent::run::engine::Tick::Again);
        }
        match self.settle_exploration(backend, ui) {
                Ok(true) => {
                    turn.names = self.offered();
                    *schemas = self.schemas(&turn.names)?;
                    turn.compaction_retry.after_rollover();
                    self.reset_ephemeral_orientation();
                    turn.context_rewritten(engine);
                    return Ok(crate::agent::run::engine::Tick::Again);
                }
                Ok(false) => {}
                Err(error) => return self.stop_turn(ui, format!(
                    "Investigation transition did not receive a successful durable acknowledgement: {error:#}. Automatic continuation stopped; no rollback or retry is implied."),
                    step + 1).map(crate::agent::run::engine::Tick::Finished),
            }
        if boundary.is_none()
            && let Some(requested) = self.pending_context_rollover.take()
        {
            let request = Chat {
                messages: context_before,
                tools: std::mem::take(schemas),
                temperature,
                max_tokens,
                seed,
            };
            match self.rollover_context_using(backend, ui, requested, Some(&request)) {
                Ok(_) => {
                    turn.compaction_retry.after_rollover();
                    self.reset_ephemeral_orientation();
                    turn.context_rewritten(engine);
                    turn.names = self.offered();
                    *schemas = self.schemas(&turn.names)?;
                    return Ok(crate::agent::run::engine::Tick::Again);
                }
                Err(error) => {
                    return self.stop_turn(ui, format!(
                            "New-context processing stopped: {error:#}. Automatic continuation stopped; recorded work and original history are preserved."),
                            step + 1).map(crate::agent::run::engine::Tick::Finished);
                }
            }
        }
        let eval = super::progress_machine::evaluate_round(
            super::progress_machine::RoundSignals {
                raw_progress: progress,
                short_circuited,
                narration_warning,
                round_succeeded,
                tool_calls: &reply.tool_calls,
                repeat_streak: repeat_streak.as_ref(),
                form_kinds: &form_kinds,
                execution_failed,
                edit_failed,
                observed_check_failure,
                round_checked,
                mutations: self.step_checks.mutations,
                failed_checks: self.step_checks.failed_checks.len(),
                failing_tests: round_failing_tests.len(),
                unnamed_failures: round_unnamed_failures,
                gradient_rounds: self.config.experimental.outcome_gradient_rounds,
                reliability_enabled: self.config.reliability.enabled,
                max_contract_failures: self.config.reliability.max_contract_failures,
                hermetic: self.hermetic,
            },
            &mut turn.stall,
            &mut turn.pace,
            &mut turn.reliability,
            &mut self.step_checks.outcome_gradient,
        );
        if let Some(advice) = eval.narration_event {
            ui.event(&crate::agent::ui::ui_event::UiEvent::new(
                crate::agent::ui::ui_event::EventKind::Recovery,
                advice.as_str(),
            ));
        }
        for (priority, advice) in eval.advisories {
            turn.notices.push_advisory(priority, advice);
        }
        if let Some(plan) = self.pending_plan.take() {
            self.push(json!({"role":"user","content":format!("Approved plan:\n{plan}\nProceed with implementation.")}))?;
        }
        // A reached escalation step takes effect at the next turn, so this turn's prompt and
        // offer stay as they are.
        let schema_contract_failed = eval.schema_contract_failed;
        self.observe_local_round(schema_contract_failed || edit_failed, ui);
        let tool_round_failed = eval.tool_round_failed;
        self.request_phase.finish_round(
            eval.effective_progress == crate::agent::run::engine::RoundProgress::Productive
                && !self.step_checks.failed,
            tool_round_failed || edit_failed || registered_check_failed,
        );
        if !self.hermetic {
            let mut control = self.session.control_state();
            settle_reliability(
                &mut control["reliability"],
                &turn.reliability,
                &turn.measured,
                single_call,
                &self.step_checks,
            );
            self.session.set_control_state(control.clone())?;
            ui.request_policy(&control);
            let mut result = control["adaptive_policy"]["result"].clone();
            result["tool_round_failed"] = json!(tool_round_failed);
            result["next_observed_phase"] = json!(self.request_phase.phase);
            self.save_request_policy(None, result, ui)?;
        }
        if tool_round_failed {
            self.step_checks.auto_escalation.remember(
                last_tool_failure
                    .as_deref()
                    .unwrap_or("A tool round failed without a captured error."),
            );
        }
        if turn.automatic_coach_pending {
            self.record(
                step,
                "auto_coach_follow_up",
                json!({
                    "tool_round_failed": tool_round_failed,
                    "observed_check_failure": observed_check_failure,
                    "verified": false,
                    "causal_improvement_claimed": false
                }),
            )?;
            turn.automatic_coach_pending = false;
        }
        let role_configured = self.config.model_roles.contains_key("coach");
        // Round advice needs another request to consume it. Check the remaining budget
        // after refunds, including one-step and hermetic turns without a wrap-up step.
        // Completion review still applies to completed outcomes.
        let continuing = stop.is_none()
            && boundary.is_none()
            && finished.is_none()
            && turn.budget.has_remaining();
        // The previous round's triage choice is judged by whether this round failed.
        if let Some(choice) = self.step_checks.auto_escalation.take_pending() {
            self.record_decision_outcome(
                &crate::agent::verify::auto_escalation::triage_question(""),
                &choice,
                !tool_round_failed,
            );
        }
        let triaged = if continuing
            && tool_round_failed
            && !turn.final_step
            && let Some(triage) = self
                .step_checks
                .auto_escalation
                .triage(&self.config.escalation, role_configured)
        {
            let revision = self.step_checks.revision();
            let probes = crate::agent::verify::auto_escalation::triage_probes(
                self.current_check_paths().len(),
                self.step_checks.shell_check_passed == Some(revision)
                    || self
                        .step_checks
                        .evidence
                        .current_focused_behavior_pass(revision),
                self.step_checks.failed_checks.len(),
                self.step_checks.has_uncheckpointed_operations(),
            );
            triage.local_hint(
                schema_contract_failed,
                edit_failed,
                observed_check_failure,
                execution_failed,
                &probes,
                |question, probes| self.decision_advice_probed(question, probes),
            )
        } else {
            None
        };
        let hint = triaged.and_then(|triaged| {
            self.step_checks
                .auto_escalation
                .await_outcome(triaged.choice);
            triaged.hint
        });
        if let Some(hint) = hint {
            // Hold the streak one round without charging a coach attempt.
            turn.notices.push_advisory(
                crate::agent::run::guidance::Priority::Failure,
                hint.to_owned(),
            );
        } else if continuing
            && !self.interrupt.load(Ordering::SeqCst)
            && self.stop_boundary().is_none()
            && self.step_checks.auto_escalation.round(
                tool_round_failed,
                &self.config.escalation,
                role_configured,
            )
        {
            let mut question = self.step_checks.auto_escalation.question(turn.user_goal);
            let observations = turn.coach_turn.evidence();
            if !observations.is_empty() {
                question["evidence"] = json!(observations);
            }
            let call = ToolCall {
                id: format!("auto-escalation-{step}"),
                name: "escalate".into(),
                arguments: question.clone(),
                malformed_arguments: false,
            };
            let before = self.session_cost;
            // Same approval decision as the escalate tool: Ask prompts, Readonly, plan mode and
            // rules refuse. A refusal never reaches the coach model.
            let outcome = match self.authorize_call(&call, ui) {
                Ok(()) => {
                    backend.release();
                    let env = crate::agent::workers::subagents::Env {
                        config: &self.auth_config,
                        workspace: &self.workspace,
                        ext: &self.ext,
                        layout: self.layout.as_ref(),
                        harness: &self.version.harness,
                        interrupt: &self.interrupt,
                        usage: Some(&self.usage_scope),
                        context_cap: Some(self.context_window()),
                        agents_messages: &self.agents_messages,
                        plan_mode: self.plan_mode,
                        memory: self.memory_runtime.as_ref(),
                    };
                    crate::agent::workflow::solve::ask(
                        env,
                        &question,
                        &mut self.session_cost,
                        ui,
                        self.session.id(),
                        self.hermetic,
                    )
                }
                Err(denial) => Err(anyhow::anyhow!("approval {}", denial.message())),
            };
            match outcome {
                Ok(answer) => {
                    let cost = self.session_cost.unwrap_or(0.0) - before.unwrap_or(0.0);
                    if let Some(note) = crate::agent::verify::auto_escalation::advice_note(
                        answer["advice"].as_str().unwrap_or_default(),
                    ) {
                        turn.automatic_coach_pending = true;
                        turn.notices.push_raw(note);
                        ui.event(&crate::agent::ui::ui_event::UiEvent::new(
                            crate::agent::ui::ui_event::EventKind::Coach,
                            "Automatic escalation: the coach model's unverified advice is added to the next turn.",
                        ));
                        self.record(
                            step,
                            "auto_escalation",
                            json!({"status":"advised","cost":cost}),
                        )?;
                    } else {
                        self.record(
                            step,
                            "auto_escalation",
                            json!({"status":"empty","cost":cost}),
                        )?;
                    }
                }
                Err(error) => {
                    let reason = format!("{error:#}");
                    ui.event(&crate::agent::ui::ui_event::UiEvent::new(
                        crate::agent::ui::ui_event::EventKind::Coach,
                        format!("Automatic escalation skipped: {reason}"),
                    ));
                    self.record(
                        step,
                        "auto_escalation",
                        json!({"status":"skipped","reason":reason}),
                    )?;
                }
            }
        }
        // Live advisor: the coach reviews this round; its note reaches the next request. An
        // ending turn has no next request, so it is not charged for a live review.
        if continuing
            && let Some(note) =
                self.coach_round(&mut turn.coach_turn, backend, turn.user_goal, step, ui)?
        {
            turn.notices.push_raw(note);
        }
        if let Some(mut message) = stop {
            if self.hermetic {
                bail!("{message}");
            }
            if let Some(failure) = last_tool_failure {
                message.push_str("\n\n");
                message.push_str(&failure);
            }
            if engine.pending_refusal().is_some() {
                return self
                    .stop_turn(ui, message, step + 1)
                    .map(crate::agent::run::engine::Tick::Finished);
            }
            // First resume the model on its own:
            // most stalls end with one fresh instruction and nobody has to type "continue".
            if turn.auto_continues < self.config.reliability.auto_continue_rounds
                && !self.interrupt.load(Ordering::SeqCst)
            {
                // A failed batch already paid for this recovery round, regardless of its size.
                if progress != crate::agent::run::engine::RoundProgress::Stalled
                    && let Some(report) = self.setback(
                        turn,
                        engine,
                        super::progress::Setback::AutomaticContinue,
                        step,
                        ui,
                    )?
                {
                    return Ok(crate::agent::run::engine::Tick::Finished(report));
                }
                turn.auto_continues += 1;
                let headline = message.lines().next().unwrap_or_default().to_owned();
                ui.event(&crate::agent::ui::ui_event::UiEvent::new(
                    crate::agent::ui::ui_event::EventKind::Continue,
                    format!(
                        "Auto-continue {}/{}: {headline}",
                        turn.auto_continues, self.config.reliability.auto_continue_rounds
                    ),
                ));
                self.record(
                    step,
                    "auto_continue",
                    json!({"attempt":turn.auto_continues,"reason":headline}),
                )?;
                // Durable: the next reply follows this message in history, so it keeps the
                // user/assistant alternation that providers require.
                self.push(json!({"role":"user","content":format!(
                        "<dial-notice kind=\"auto_continue\">\n{}\nTake a different concrete step toward the latest request; ask only for needed user input or permission.\n</dial-notice>",
                        message.replace("</dial-notice", "<\\/dial-notice")
                    )}))?;

                self.transition_turn(
                    turn,
                    engine,
                    super::transition::Transition::AutomaticContinue,
                    backend,
                    schemas,
                )?;
                return Ok(crate::agent::run::engine::Tick::Again);
            }
            // Warnings and call-specific withholding come first. Interactive users can
            // redirect recovery in this same turn instead of losing their active task.
            // Noninteractive UIs return None, preserving finite evaluation behavior.
            let options = vec![
                "Continue with a different approach".into(),
                "Pause and keep completed work".into(),
            ];
            if !self.interrupt.load(Ordering::SeqCst)
                && let Some(answer) = ui.ask_user("Recovery needs direction", &message, &options)
                && !answer.trim().is_empty()
                && answer != options[1]
            {
                self.push(json!({"role":"user","content":format!(
                        "Recovery direction from the user: {answer}\nResume the existing task using the evidence already returned. Correct the failed call or choose a genuinely different approach; do not repeat unchanged calls or fabricate success."
                    )}))?;

                self.transition_turn(
                    turn,
                    engine,
                    super::transition::Transition::DirectedContinue,
                    backend,
                    schemas,
                )?;
                return Ok(crate::agent::run::engine::Tick::Again);
            }
            message.push_str("\n\nThe chat and completed work are kept. Send a corrected instruction or say \"continue\" to resume.");
            return self
                .stop_turn(ui, message, step + 1)
                .map(crate::agent::run::engine::Tick::Finished);
        }
        if schema_contract_failed || execution_failed || observed_check_failure {
            self.request_phase
                .recover("tool round failed; correct its observed diagnostics");
        }
        if !turn.final_step && observed_check_failure && self.stop_boundary().is_none() {
            self.activate_gap_capabilities(
                crate::agent::run::tool_exposure::CapabilityGap::DiagnosticFailure,
                &mut turn.capability_gaps,
            )?;
        }
        turn.names = self.offered();
        *schemas = self.schemas(&turn.names)?;
        if let Some(finish) = finished {
            return self.finalize_turn_delivery(
                turn,
                backend,
                ui,
                super::finalize::DeliveryContext {
                    step,
                    reply: &reply,
                    context_before: &context_before,
                    request_tools: &request_tools,
                },
                super::finalize::DeliverySurface::Finish(finish),
            );
        }
        if self.interrupt.load(Ordering::SeqCst) {
            return Ok(crate::agent::run::engine::Tick::Finished(
                TurnReport::interrupted(step + 1),
            ));
        }
        if self.take_steering(ui)? {
            turn.steering_pending = true;
        }
        if form_kinds.is_empty()
            && !execution_failed
            && self.capture_training_requests()
            && !crate::agent::behavior::session_review::carried(&context_before)
        {
            let target = self.training_target(&reply);
            self.training_capture
                .record(&context_before, &request_tools, target, reply.wire_form);
        }
        if !form_kinds.is_empty() {
            let failed = turn
                .pending
                .get_or_insert_with(|| Pending::new(context_before, reply.wire_form));
            failed.kinds.extend(form_kinds);
            for rejected in rejected_calls {
                failed.reject(rejected);
            }
        } else if !execution_failed
            && let (Some(failed), Some(store), Some((id, _, _))) =
                (turn.pending.take(), self.store, &self.trajectory)
            && let Some(sample) = failed.recovery_sample(
                &request_tools,
                self.training_target(&reply),
                &self.workspace.root().to_string_lossy(),
            )
        {
            // Corrected turn: every call validated and ran without error.
            match store.tool_recovery(*id, self.version.id, &sample) {
                Ok(true) => {
                    if self
                        .record(step, "tool_recovery", json!({"failure_kinds":failed.kinds}))
                        .is_err()
                    {
                        ui.diagnostic("Tool recovery was captured, but its optional learning event could not be recorded; continuing.");
                    }
                }
                Ok(false) => {} // Duplicate or oversized learning sample, not a failed tool call.
                Err(_) => ui
                    .diagnostic("Optional tool-recovery capture unavailable; continuing the task."),
            }
        }

        Ok(crate::agent::run::engine::Tick::Again)
    }
}
