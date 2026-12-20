//! Settle committed effects, evidence and recovery before history publication.
use super::*;

/// Distinct printed values kept per turn for recognizing self-confirming checks.
const PRINTED_VALUES_CAP: usize = 20_000;

impl Agent<'_> {
    pub(super) fn settle_call<'reply>(
        &mut self,
        turn: &mut TurnState<'_>,
        context: &mut DispatchContext<'_>,
        request: &RoundRequest<'_>,
        batch: &mut BatchState,
        executed: ExecutedCall<'reply>,
        outcome: &mut ToolOutcome,
    ) -> Result<SettledCall<'reply>> {
        let step = request.step;
        let single_call = request.single_call;
        let reply = request.reply;
        let engine = &mut *context.engine;
        let ui = &mut *context.ui;
        let BatchState {
            parallel,
            prerequisites,
            ..
        } = batch;
        let ExecutedCall {
            call,
            index,
            mut output,
            image,
            contract_failed,
            recovery_blocked,
            controller_blocked,
            review_admitted,
            tool_seconds,
            todo_before,
            observed_sources,
            target_sources,
        } = executed;
        let todo_owner = request
            .argument_errors
            .get(&index)
            .map_or(call.name == "todo", |error| {
                error.route.is_some_and(|route| route.owner == "todo")
            });
        let status = if controller_blocked {
            tools::ToolStatus::Blocked
        } else {
            tools::ToolStatus::from_output(&output)
        };
        // Whether the call itself showed anything, before Dial appends its own notes.
        let printed = !output.text.trim().is_empty() && !output.text.starts_with("(no output)");
        if matches!(call.name.as_str(), "bash" | "eval") {
            self.note_preserved_input_changes(&mut output)?;
        }
        if !contract_failed
            && !controller_blocked
            && !recovery_blocked
            && !matches!(call.name.as_str(), "todo" | "finish" | "ask" | "tool_load")
        {
            self.step_checks.observations += 1;
        }
        if controller_blocked {
            output.execution.status = Some(status);
            output.execution.effects = tools::surface::outcome::Effects::None;
        }
        // A controller retry/loop refusal did not attempt a native mutation.
        if !recovery_blocked {
            prerequisites.observe(&self.workspace, self.edit_mode(), call, &output, &self.ext);
        }
        self.record(step, "tool_outcome", json!({"name":call.name,"id":call.id,"status":status,"effects":tools::surface::outcome::effects(&output),"duration_ms":tool_seconds*1000.0}))?;
        let callback_intercepted = std::mem::take(&mut self.portable_callback_intercepted);
        if callback_intercepted || self.ext.contains(&call.name) {
            turn.rule_state =
                crate::agent::safety::rules::State::restore(&self.session.control_state());
            outcome.portable_batch_intercepted |=
                turn.rule_state.callback_pending() || callback_intercepted;
        }
        if call.name == "new_context" && output.is_error {
            self.clear_context_rollover();
        }
        if crate::agent::workflow::exploration::TOOL_NAMES.contains(&call.name.as_str())
            && output.is_error
        {
            self.exploration.reject_result(call);
        }
        turn.reliability.observe(
            contract_failed,
            output.is_error,
            !todo_owner
                && !matches!(
                    call.name.as_str(),
                    "finish"
                        | "tool_search"
                        | "tool_load"
                        | "context_notes"
                        | "new_context"
                        | "checkpoint"
                        | "rewind"
                ),
            turn.turn_started
                .elapsed()
                .as_millis()
                .min(u128::from(u64::MAX)) as u64,
        );
        let guardrail_sources = if self.codebase.is_some() {
            observed_sources.clone()
        } else {
            Default::default()
        };
        self.observe_experience(call, &output, observed_sources, ui);
        if output.is_error {
            outcome.last_tool_failure = Some(format!(
                "Most recent tool error (`{}`):\n{}",
                call.name,
                crate::agent::safety::guard::clip_middle(&output.text, 1200)
            ));
        }
        outcome.edit_failed |= output.is_error && matches!(call.name.as_str(), "edit" | "write");
        if matches!(call.name.as_str(), "edit" | "write") {
            self.observe_local_edit(!output.is_error);
            turn.last_edit_refused = output.is_error;
        }
        if call.name == "todo" && !output.is_error {
            self.observe_local_plan_change();
        }
        let foreground_bash = call.name == "bash"
            && call.arguments["background"] != true
            && call.arguments["pty"] != true;
        let explicit_receipt = foreground_bash
            && crate::agent::verify::checks::classify_check_source(
                call,
                &self.config.verification.commands,
            )
            .is_some_and(|source| source.is_explicit_receipt());
        // A command that runs tests, or names a file changed this turn and fails on mismatch,
        // checks the current state as surely as one marked `check:true`; the same masking and
        // display-only rules still apply when it is settled below.
        let implicit = if foreground_bash && !explicit_receipt && !controller_blocked {
            self.implicit_shell_check(call.arguments["command"].as_str().unwrap_or_default())
        } else {
            None
        };
        let shell_receipt = explicit_receipt || implicit.is_some();
        let is_check = shell_receipt || crate::agent::memory::selfplay::is_check_call(call);
        if call.name == "bash"
            && let Some(command) = call.arguments["command"].as_str()
        {
            if output
                .execution
                .process
                .as_ref()
                .is_some_and(|process| process.started)
            {
                self.efficiency_metrics.full_builds +=
                    u64::from(crate::agent::workflow::efficiency::broad_check(command));
            }
            if is_check && tool_seconds >= 5.0 {
                let key = format!(
                    "{}\0{command}",
                    call.arguments["cwd"].as_str().unwrap_or_default()
                );
                let repeated =
                    self.step_checks.slow_checks.get(&key) == Some(&self.step_checks.mutations);
                if self.step_checks.slow_checks.len() < 8
                    || self.step_checks.slow_checks.contains_key(&key)
                {
                    self.step_checks
                        .slow_checks
                        .insert(key, self.step_checks.mutations);
                }
                if repeated {
                    turn.notices.push_advisory(
                        crate::agent::run::guidance::Priority::Pacing,
                        "[Check cost] Same slow check with no recorded edit; reuse its output unless inputs or verification needs changed.",
                    );
                }
            }
        }
        if call.name == "read"
            && !output.is_error
            && let Some(hint) =
                crate::agent::workflow::investigation::large_read_hint(call, &output.text, |path| {
                    crate::tools::outline_available(std::path::Path::new(path))
                })
        {
            turn.notices
                .push_advisory(crate::agent::run::guidance::Priority::Pacing, hint);
        }
        // Runtime check receipts record calls that actually executed. They are local algorithm
        // checks, not blanket verification of all workspace edits at the cell's final revision.
        let mut check_ran = false;
        if call.name == "eval" {
            let (passed, failed) = self
                .step_checks
                .eval_checks
                .observe(&call.arguments, &output);
            let implicit = if failed == 0 {
                self.implicit_check_paths(
                    call.arguments["code"].as_str().unwrap_or_default(),
                    &output,
                )
            } else {
                Vec::new()
            };
            let implicit_bound = if implicit.is_empty() {
                0
            } else {
                self.step_checks.eval_checks.observe_implicit(
                    &self.workspace,
                    &call.arguments,
                    &output,
                    passed > 0,
                    &implicit,
                )
            };
            let passed = passed + u64::from(implicit_bound != 0);
            turn.reliability.failing_checks += failed;
            check_ran |= passed + failed > 0;
            let backend = crate::agent::verify::eval_checks::backend(&output);
            let surrogate = if check_ran {
                self.requested_check_runtime()
                    .filter(|target| *target != backend)
            } else {
                None
            };
            if surrogate.is_none() {
                turn.reliability.passing_checks += passed;
            }
            let notice = self
                .step_checks
                .eval_checks
                .substitute_notice(backend, surrogate);
            if surrogate.is_some() {
                if let Some(note) = notice {
                    output.text.push_str(&note);
                }
            } else if implicit_bound != 0 {
                // Like explicit receipts, this only covers the launch gap while the
                // checked bytes still match every changed file (see unchecked_artifacts).
                output
                    .text
                    .push_str(&crate::agent::verify::checks::implicit_check_note(
                        &implicit,
                    ));
            } else if passed > 0
                && failed == 0
                && let Some(note) = self.unbound_eval_check_note()
            {
                output.text.push_str(&format!("\n{note}"));
            }
        }
        if matches!(call.name.as_str(), "eval" | "bash")
            && output.execution.effects != crate::runtime::execution::Effects::Unknown
            && let Some(changed) = self
                .step_checks
                .turn
                .zip(self.checkpoints.as_ref())
                .map(|(turn, checkpoints)| checkpoints.changed_files(turn))
                .filter(|changed| !changed.is_empty())
        {
            let source = call.arguments[if call.name == "eval" {
                "code"
            } else {
                "command"
            }]
            .as_str()
            .unwrap_or_default();
            let failed = output.is_error
                || output
                    .process_outcome()
                    .is_some_and(|process| process.exit_code.is_some_and(|code| code != 0));
            let root = self.workspace.root().to_path_buf();
            self.step_checks.failed_runs.observe(
                &root,
                &changed,
                &crate::agent::verify::failed_runs::Run {
                    tool: &call.name,
                    source,
                    language: Some(crate::agent::verify::eval_checks::backend(&output)),
                    failed,
                    output: &output.text,
                },
            );
        }
        track_stopped_shell_job(&mut self.step_checks.stopped_shell_job, call, &output);
        let mut shell_check_passed = false;
        let mut shell_check_run = None;
        let check_failed = is_check && crate::agent::verify::verification::check_failed(&output);
        if is_check
            && let Some(process) = output.process_outcome()
            && process.started
            && !process.cancelled
            && (process.exit_code.is_some() || process.timed_out || process.signal.is_some())
        {
            check_ran = true;
            let passed = !(output.is_error
                || check_failed
                || process.exit_code != Some(0)
                || !process.output_complete);
            // A zero exit through `cmd | tail` is the filter's status, not a verdict; a nonzero
            // exit is still a real failure.
            let command = call.arguments["command"].as_str();
            let masked_pass =
                passed && command.is_some_and(crate::agent::verify::checks::exit_status_masked);
            if masked_pass {
                self.step_checks.shell_check_rejected =
                    Some((self.step_checks.revision(), "masked_pass"));
                output
                    .text
                    .push_str(&crate::agent::verify::checks::masked_check_note(
                        command.unwrap_or_default(),
                    ));
            } else if passed
                && let Some(note) = crate::agent::verify::checks::uncounted_pass_note(
                    command.unwrap_or_default(),
                    &self.step_checks.failed_tests,
                    self.session.control_state()["current_instruction"]
                        .as_str()
                        .unwrap_or_default(),
                )
            {
                self.step_checks.shell_check_rejected =
                    Some((self.step_checks.revision(), "uncounted_pass"));
                output.text.push_str(&note);
            } else if passed && self.input_only_check(call) {
                self.step_checks.shell_check_rejected =
                    Some((self.step_checks.revision(), "input_only_check"));
                output.text.push_str(
                    "\n[Dial check] Only the input was checked. Compare it with the saved result.",
                );
            } else if passed {
                self.step_checks.shell_check_rejected = None;
                turn.reliability.passing_checks += 1;
                shell_check_passed = true;
                shell_check_run = Some(true);
            } else {
                turn.reliability.failing_checks += 1;
                shell_check_run = Some(false);
            }
        }
        let self_confirming =
            if shell_check_passed && let Some(command) = call.arguments["command"].as_str() {
                let control = self.session.control_state();
                let instruction = control["current_instruction"].as_str().unwrap_or_default();
                crate::agent::verify::checks::self_confirming_values(
                    command,
                    &self.step_checks.printed_values,
                    instruction,
                )
            } else {
                None
            };
        if matches!(call.name.as_str(), "bash" | "eval")
            && self.step_checks.printed_values.len() < PRINTED_VALUES_CAP
        {
            use crate::agent::verify::checks::{distinctive_numbers, snapshot_words};
            let printed = &mut self.step_checks.printed_values;
            printed.extend(
                distinctive_numbers(&output.text)
                    .into_iter()
                    .map(|(_, value)| value)
                    .chain(snapshot_words(&output.text).map(str::to_owned))
                    .take(PRINTED_VALUES_CAP - printed.len()),
            );
        }
        if matches!(call.name.as_str(), "bash" | "eval" | "verify")
            && self.step_checks.failed_tests.len() < PRINTED_VALUES_CAP
        {
            self.step_checks.failed_tests.extend(
                crate::agent::run::outcome_gradient::failing_tests(&output.text),
            );
        }
        if matches!(call.name.as_str(), "bash" | "eval")
            && !output.is_error
            && !self.hermetic
            && !self.step_checks.text_picture_noted
            && context.backend.accepts_image_input()
            && let Some(hint) =
                crate::agent::workflow::investigation::text_picture_hint(&output.text)
        {
            self.step_checks.text_picture_noted = true;
            turn.notices
                .push_advisory(crate::agent::run::guidance::Priority::Pacing, hint);
        }
        if call.name == "bash"
            && output
                .process_outcome()
                .is_some_and(|process| process.started)
            && let Some(command) = call.arguments["command"].as_str()
            && crate::agent::workflow::investigation::writes_service_state(command)
        {
            self.step_checks.service_write = Some(crate::agent::safety::guard::clip_middle(
                command.trim(),
                160,
            ));
        }
        outcome.observed_check_failure |= check_failed;
        self.step_checks.reproduced |= check_failed;
        if self.config.experimental.outcome_gradient_rounds > 0
            && (is_check || call.name == crate::agent::verify::verify_tool::NAME)
        {
            outcome.checked = true;
            let failing = crate::agent::run::outcome_gradient::failing_tests(&output.text);
            if failing.is_empty() && check_failed {
                outcome.unnamed_failures += 1;
            }
            outcome.failing_tests.extend(failing);
        }
        if self.completion_review_active() || self.config.escalation.enabled {
            let label = if call.name == "bash" {
                format!(
                    "bash {}",
                    crate::agent::safety::guard::clip_middle(
                        call.arguments["command"].as_str().unwrap_or(""),
                        200
                    )
                )
            } else {
                call.name.clone()
            };
            turn.coach_turn.observe(
                &label,
                &output.text,
                output.is_error || check_failed,
                is_check,
            );
        }
        if output.is_error && outcome.form_kinds.is_empty() {
            outcome.execution_failed = true;
        }
        if !output.is_error
            && call.name == "read"
            && let Some(path) = call.arguments["path"].as_str()
            && turn.prechecked_paths.contains(path)
        {
            turn.revalidated_paths.insert(path.to_owned());
        }
        if !output.is_error {
            outcome.succeeded = true;
        }
        // A mutation that ran the batch's `verify` already settled before running it.
        // Do not immediately stale that evidence by advancing the revision a second time.
        let repro_advice = self.settle_tool_mutation(call, &mut output);
        let attached_verify = matches!(call.name.as_str(), "edit" | "write")
            .then(|| crate::agent::verify::verify_tool::post_mutation_verify(&output))
            .flatten();
        let committed = !output.execution.changed_paths.is_empty();
        let has_attached_check = attached_verify.is_some();
        if let Some(check) = attached_verify {
            outcome.checked = true;
            if check["is_error"] == true {
                outcome.execution_failed = true;
                outcome.observed_check_failure |=
                    check["data"]["results"].as_array().is_some_and(|results| {
                        results
                            .iter()
                            .any(|result| result["status"] == "code_failed")
                    });
                outcome.last_tool_failure = Some(format!(
                    "verify after {} failed; the change remains applied:\n{}",
                    call.name,
                    check["text"].as_str().unwrap_or_default()
                ));
                turn.reliability.failing_checks += 1;
            } else if check["data"]["results"]
                .as_array()
                .is_some_and(|results| !results.is_empty())
            {
                turn.reliability.passing_checks += 1;
            }
        }
        let attached_verify_failed = attached_verify
            .filter(|check| check["is_error"] == true)
            .and_then(|check| check["text"].as_str())
            .map(str::to_owned);
        // Phase follows observed check receipts only: a shell check that exited, an eval check
        // that ran, or a verify result with `ran` set (attached or the `verify` tool). A plan or a
        // reused result is not a run. Verification credit above is unchanged.
        let verify_ran = [
            output
                .data
                .as_ref()
                .filter(|_| call.name == "verify")
                .map(|data| &data["results"]),
            attached_verify.map(|check| &check["data"]["results"]),
        ]
        .into_iter()
        .flatten()
        .any(|results| {
            results
                .as_array()
                .is_some_and(|results| results.iter().any(|result| result["ran"] == true))
        });
        self.request_phase.observe(
            &call.name,
            crate::adaptive::Settled {
                succeeded: !output.is_error && !check_failed,
                committed,
                check: check_ran || verify_ran,
            },
        );
        // A call the controller refused (retry barrier, contract or preflight) never ran.
        let shell_effect = call.name == "bash"
            && !controller_blocked
            && call.arguments["command"]
                .as_str()
                .is_some_and(crate::agent::safety::approval::opaque_shell_effect);
        if shell_effect {
            self.step_checks.uncheckpointed_shell_commands += 1;
            self.record_shell_changes(ui);
        } else if !controller_blocked
            && call.name != "bash"
            && let Some(tool) = self.ext.get(&call.name)
            && tool.may_modify_workspace(&call.arguments)
        {
            self.step_checks.uncheckpointed_extension_calls += 1;
            self.step_checks
                .uncheckpointed_extension_tools
                .insert(call.name.clone());
        }
        let search_note = if self.hermetic {
            None
        } else {
            if call.name == "read" && !output.is_error {
                let targets = crate::agent::verify::caller_obligations::read_targets(
                    &self.workspace,
                    &call.arguments,
                );
                self.step_checks.visited_paths.extend(targets);
            }
            let revision = self.step_checks.revision();
            let mut effective = call.clone();
            if crate::agent::window::file_handles::expand(&self.workspace, &mut effective).is_ok() {
                if effective.name == "find" {
                    self.step_checks.empty_searches.observe_find(
                        &effective.arguments,
                        output.data.as_ref(),
                        output.is_error,
                        revision,
                    )
                } else {
                    self.step_checks.empty_searches.observe(
                        &effective.name,
                        &effective.arguments,
                        &output.text,
                        output.is_error,
                        revision,
                    )
                }
            } else {
                None
            }
        };
        self.step_checks
            .evidence
            .settle_call(&call.id, self.step_checks.revision());
        self.step_checks.targets.observe(
            &self.workspace,
            &call.name,
            &call.arguments,
            &output,
            self.step_checks.effect_epoch(),
            target_sources,
        );
        if committed && parallel.is_empty() {
            self.start_background_check(ui);
        }
        // Bound after this call's own shell effect, like the ledger's observations.
        if shell_receipt && check_ran {
            apply_shell_check_outcome(
                &mut self.step_checks,
                shell_check_run,
                self_confirming,
                self.modes.launch.unattended && !self.hermetic && !self.plan_mode,
                implicit.as_deref(),
                &mut output.text,
            );
        }
        if !output.is_error
            && !controller_blocked
            && matches!(call.name.as_str(), "bash" | "eval" | "read" | "browser")
            && (printed || call.name == "read")
            && output
                .process_outcome()
                .is_none_or(|process| process.exit_code == Some(0))
        {
            self.note_inspection(call, &output);
        }
        if committed && self.adaptive_artifact_checks() {
            let control = self.session.control_state();
            if let Some(request) = control["current_instruction"].as_str()
                && let Some(mismatch) = crate::agent::verify::requirements::request_review(
                    &self.workspace,
                    request,
                    false,
                )
            {
                output.text.push('\n');
                output.text.push_str(&mismatch);
            }
        }
        if committed && let Some(reminder) = self.artifact_check_reminder() {
            output.text.push('\n');
            output.text.push_str(reminder);
            // The artifact-specific reminder already explains how to qualify.
            self.step_checks.unattended_check_hint_sent |= self.modes.launch.unattended;
        }
        // Say once, as soon as an unattended run owes verification, what finishing will require,
        // so the model marks its own verification run as the check instead of being sent back.
        if !self.step_checks.unattended_check_hint_sent
            && !self.step_checks.unattended_check_noted
            && !output.is_error
            && matches!(call.name.as_str(), "bash" | "eval" | "edit" | "write")
            && self.unattended_verification_gap().is_some()
        {
            self.step_checks.unattended_check_hint_sent = true;
            output.text.push('\n');
            output
                .text
                .push_str(crate::agent::verify::checks::UNATTENDED_CHECK_HINT);
        }
        // Guide the next action without preempting a check already in the batch.
        if ((committed && call.name == "write") || (foreground_bash && shell_effect && !is_check))
            && !output.is_error
            && reply.tool_calls.len() == 1
            && !has_attached_check
            && self.modes.launch.unattended
            && !self.step_checks.unattended_check_hint_sent
            && !self.step_checks.unattended_check_noted
            && self.config.verification.enabled
            && !self.config.verification.completion_evidence
            && if call.name == "write" {
                crate::agent::verify::targets::standalone_data_write(
                    &self.workspace,
                    self.session.control_state()["current_instruction"]
                        .as_str()
                        .unwrap_or_default(),
                    &output.execution.changed_paths,
                )
            } else {
                !self.evidence_files().is_empty() && self.unattended_evidence_gap().is_some()
            }
        {
            self.step_checks.unattended_check_hint_sent = true;
            output.text.push('\n');
            output
                .text
                .push_str(crate::agent::verify::checks::STANDALONE_WRITE_HINT);
        }
        // A tool receipt can be clipped, and a later call in this batch can supply or
        // invalidate evidence. Schedule a decision, not a precomputed verdict.
        if self.modes.launch.unattended && !self.hermetic && !self.plan_mode {
            if output.is_error
                || controller_blocked
                || check_failed
                || attached_verify_failed.is_some()
            {
                turn.artifact_decision_due = false;
            } else if committed || (foreground_bash && shell_effect) || check_ran || verify_ran {
                turn.artifact_decision_due = true;
            }
        }
        // Warn immediately when an unattended run launches a session-scoped background job so the
        // model does not spend minutes configuring state inside a process Dial will kill on exit.
        if let Some(note) = unattended_session_job_note(self.modes.launch.unattended, call, &output)
        {
            output.text.push_str(&note);
        }
        // A request for speed: say at the start how to measure it without rerunning a slow
        // original, since the completion deferral comes only after that cost is paid.
        if !self.step_checks.speed_hint_noted
            && self.modes.launch.unattended
            && !self.hermetic
            && !output.is_error
            && matches!(call.name.as_str(), "bash" | "eval")
        {
            self.step_checks.speed_hint_noted = true;
            let control = self.session.control_state();
            let instruction = control["current_instruction"].as_str().unwrap_or_default();
            if let Some(word) = crate::agent::verify::checks::requested_speed(instruction) {
                turn.notices.push_advisory(
                    crate::agent::run::guidance::Priority::Pacing,
                    format!(
                        "[Dial] For requested speed (\"{word}\"), save one baseline output and timing; compare against those files and time the final real-input run with check:true."
                    ),
                );
            }
        }
        if let Some(passed) = shell_check_run {
            let command = call.arguments["command"]
                .as_str()
                .unwrap_or(&call.name)
                .to_owned();
            let revision = self.step_checks.revision();
            self.step_checks
                .shell_check_runs
                .push((command, passed, revision));
        }
        let review_stamp = crate::agent::run::enrichment::Stamp {
            revision: self.step_checks.revision(),
            instruction: turn.enrichment_epoch,
        };
        turn.enrichment.invalidate(review_stamp);
        if call.name == "finish" && !output.is_error && self.step_checks.finish_accepted {
            let mut finish = crate::agent::outcome::completion::Finish::parse(&call.arguments)
                .map_err(anyhow::Error::msg)?;
            self.normalize_finish(&mut finish);
            if let Some(data) = output.data.as_ref()
                && matches!(
                    data["accepted_outcome"].as_str(),
                    Some("incomplete" | "blocked")
                )
            {
                let reason = data["reason"]
                    .as_str()
                    .unwrap_or("Completion evidence is missing.");
                finish.outcome = if data["accepted_outcome"] == "blocked" {
                    TurnOutcome::Blocked
                } else {
                    TurnOutcome::Incomplete
                };
                finish.text = crate::agent::outcome::completion::rejected_report(
                    &finish.summary,
                    reason,
                    finish.outcome,
                );
            }
            outcome.finished = Some(finish);
        }
        // The catalog identifies the name; shell prose alone cannot invent a tool or
        // authorize a replacement action. Shared foreground/worker settlement keeps the
        // original failure and unchanged-retry barrier intact.
        if call.name == "bash" {
            let advice = crate::agent::behavior::failure_guidance::shell_tool_recovery(
                call,
                &mut output,
                |name| self.recovery_capability(name, &turn.names),
            )
            .or_else(|| {
                use crate::agent::behavior::failure_guidance::{
                    missing_program_recovery, offered_eval_language,
                };
                missing_program_recovery(call, &output, || {
                    offered_eval_language(
                        self.recovery_capability("eval", &turn.names),
                        self.workspace.root(),
                        self.config,
                    )
                })
            });
            if let Some(advice) = advice {
                output.text.push_str(&advice);
            }
        }
        if let Some(hint) =
            crate::agent::behavior::failure_guidance::command_shape_hint(call, &output)
        {
            output.text.push_str(&hint);
        }
        if let Some(deadline) = self.modes.launch.deadline
            && let Some(note) = crate::agent::run::turn::begin::deadline_overrun_note(
                &call.name,
                &call.arguments,
                deadline.saturating_duration_since(std::time::Instant::now()),
            )
        {
            output.text.push_str(&note);
        }
        if let Some(notice) =
            crate::agent::behavior::failure_guidance::directory_request_unavailable(
                &output,
                !self.hermetic && (self.approval() == Approval::Auto || ui.interactive_input()),
            )
        {
            output.text.push_str(&notice);
        }
        // A command that outlived its bash call is only reachable through `bg`. Load it for the
        // next request (the stable offer through the `tool_load` owner) instead of asking the
        // model to spend a round on `tool_load`.
        if call.name == "bash"
            && output
                .data
                .as_ref()
                .is_some_and(|data| data["background_job"].is_string())
            && output
                .text
                .contains(crate::tools::exec::shell::BG_LOAD_HINT)
            && self.load_bg_for_background_job()
        {
            let hint = crate::tools::exec::shell::BG_OFFERED_HINT;
            output.text = output
                .text
                .replacen(crate::tools::exec::shell::BG_LOAD_HINT, hint, 1);
        }
        if matches!(call.name.as_str(), "bash" | "bg") {
            let capabilities = self.launch_recovery_capabilities(&turn.names);
            if let Some(advice) = crate::agent::behavior::failure_guidance::shell_launch_recovery(
                call,
                &mut output,
                &capabilities,
            ) {
                output.text.push_str(&advice);
            }
        }
        let full_ids = self.full_result_ids();
        let (duplicate, repeat_advice, recovery_stop) = engine.settle(
            &self.workspace,
            call,
            &mut output,
            crate::agent::run::engine::Settlement {
                check_failed,
                disable_probe_advice: !self.config.reliability.enabled,
                task_changed: todo_before != self.todo.snapshot(),
                // A recovery-checkpoint refusal is a controller retry barrier, not a call
                // contract mistake; it keeps its boundary guidance.
                contract_failed: contract_failed && !recovery_blocked,
                tool: self.ext.get(&call.name).map(|tool| tool.as_ref()),
            },
            |id| full_ids.contains(id),
        );
        // An attempt to revisit unchanged evidence counts even if the checkpoint
        // answered it from context instead of executing it.
        let review_facts = if recovery_blocked && !output.execution.retry_barrier {
            engine.withheld_review_observation(call)
        } else if review_admitted
            && !contract_failed
            && !controller_blocked
            && !matches!(
                status,
                tools::ToolStatus::Blocked | tools::ToolStatus::Skipped
            )
        {
            Some(engine.review_facts())
        } else {
            None
        };
        if let Some((read, progress)) = review_facts {
            self.session_review.call(
                crate::agent::run::engine::failed_identity(call),
                &call.name,
                crate::agent::behavior::session_review::selector(call),
                read,
                progress,
            );
            self.publish_session_review(ui);
            self.save_session_review(ui);
        }
        // Only admit optional work after committed facts have settled. The cache owns a
        // single best-effort worker; admission, polling and turn drop never await it.
        if !self.hermetic
            && !output.is_error
            && matches!(call.name.as_str(), "write" | "edit" | "ast_edit")
            && let Some(cache) = self.codebase.as_ref()
        {
            let candidates: Vec<String> = if !output.execution.changed_paths.is_empty() {
                output
                    .execution
                    .changed_paths
                    .iter()
                    .map(|path| self.workspace.rel(path))
                    .collect()
            } else {
                call.arguments["path"]
                    .as_str()
                    .map(|path| vec![path.to_owned()])
                    .unwrap_or_default()
            };
            let mut to_review = Vec::new();
            for path in candidates {
                if turn.reviewed_paths.len() < 4 && turn.reviewed_paths.insert(path.clone()) {
                    to_review.push(path);
                }
            }
            if !to_review.is_empty() {
                turn.enrichment.submit(cache, to_review, review_stamp);
            }
        }
        let is_duplicate = duplicate.is_some();
        if !is_duplicate && !controller_blocked && !recovery_blocked {
            self.attach_codebase_guardrails(
                call,
                &mut output,
                check_failed,
                attached_verify_failed.as_deref(),
                &guardrail_sources,
                ui,
            );
        }
        // A read pointer re-presents evidence the model already holds: it is neither a
        // withheld call nor a new observation.
        let is_pointer = duplicate
            .as_deref()
            .is_some_and(crate::agent::workflow::investigation::is_unchanged_read);
        if is_pointer {
            // An unchanged re-read is not an intervention, but it is still a repeated call.
            self.record(step, "repeated_call", json!({"name":call.name}))?;
        }
        // Read reuse metrics: pointers for unchanged re-reads and narrowed or changed-lines
        // reads. `saved_bytes` is known exactly only for a pointer that replaced a full result.
        if call.name == "read" && !output.is_error {
            let reuse = output.data.as_ref().and_then(|data| data.get("read_reuse"));
            let covered_lines =
                reuse
                    .and_then(|reuse| reuse["covered"].as_array())
                    .map_or(0, |covered| {
                        covered
                            .iter()
                            .filter_map(|part| {
                                Some(part["range"][1].as_u64()? + 1 - part["range"][0].as_u64()?)
                            })
                            .sum::<u64>()
                    });
            if is_pointer || reuse.is_some() {
                let saved_bytes = duplicate
                    .as_deref()
                    .filter(|_| is_pointer)
                    .map_or(0, |pointer| output.text.len().saturating_sub(pointer.len()));
                let kind = if is_pointer
                    || reuse.is_some_and(|reuse| reuse["fully_reused"] == true)
                        && reuse.is_some_and(|reuse| reuse["delta"] != true)
                {
                    "pointer"
                } else if reuse.is_some_and(|reuse| reuse["delta"] == true) {
                    "delta"
                } else {
                    "narrowed"
                };
                self.efficiency_metrics
                    .read_reuse(kind, covered_lines, saved_bytes as u64);
                self.record(
                    step,
                    "read_reuse",
                    json!({
                        "kind": kind,
                        "covered_lines": covered_lines,
                        "saved_bytes": saved_bytes,
                    }),
                )?;
            }
        }
        if is_duplicate && !is_pointer {
            self.record(step, "investigation_gate", json!({"name":call.name}))?;
            ui.diagnostic(&format!("Recovery checkpoint: unchanged observation in this `{}` call; it is withheld while corrected arguments and narrower evidence remain available.", call.name));
        }
        if outcome.stop.is_none() {
            outcome.stop = recovery_stop;
        }
        let todo_advice = if todo_owner
            && let Some(surface) =
                crate::agent::workflow::todo_recovery::Surface::offered(request.request_tools)
        {
            turn.todo_recovery.observe(
                call,
                output.is_error,
                todo_before != self.todo.snapshot(),
                &output.text,
                &self.todo,
                surface,
            )
        } else {
            None
        };
        if output.is_error && status != tools::ToolStatus::Skipped {
            self.efficiency_metrics.failed_tool_results += 1;
            // The first failure speaks for itself; coaching starts when the same tool
            // fails again in a row, so the model is not lectured on every error. Patch
            // syntax errors are the exception: the fix is to the call, never the file.
            let advice = todo_advice.as_deref().or_else(|| {
                (turn.stall.streak(&call.name) >= 1
                    || matches!(call.name.as_str(), "edit" | "ast_edit"))
                .then(|| crate::learn::task_policy::recovery_hint(&call.name, &output.text))
                .flatten()
            });
            if let Some(advice) = advice {
                output.text.push_str("\n\n");
                output.text.push_str(advice);
            }
        }
        if call.name == "todo"
            && !output.is_error
            && let Some(note) = crate::agent::workflow::todo_recovery::solo_update_note(
                &reply.tool_calls,
                !single_call,
                turn.names.iter().map(String::as_str),
                turn.solo_todo_noted,
            )
        {
            turn.solo_todo_noted = true;
            turn.notices
                .push_advisory(crate::agent::run::guidance::Priority::Todo, note);
        }
        if let Some(note) = crate::agent::workflow::todo_recovery::refused_edit_done_note(
            call,
            !output.is_error,
            turn.last_edit_refused,
        ) {
            turn.notices
                .push_advisory(crate::agent::run::guidance::Priority::Review, note);
        }
        if let Some(advice) = repeat_advice {
            ui.diagnostic(&format!("Recovery checkpoint: `{}` failed; correct its arguments or choose a different concrete action.", call.name));
            let advice = crate::agent::safety::guard::record_escalation(&mut output.text, advice);
            turn.notices
                .push_advisory(crate::agent::run::guidance::Priority::Repetition, advice);
        }
        if let Some(advice) = turn.pace.call(call, &output) {
            turn.notices
                .push_advisory(crate::agent::run::guidance::Priority::Pacing, advice);
        }
        let changed: Vec<String> = output
            .execution
            .changed_paths
            .iter()
            .map(|path| {
                path.strip_prefix(self.workspace.root())
                    .unwrap_or(path)
                    .display()
                    .to_string()
            })
            .collect();
        if shell_check_passed {
            let paths: Vec<String> = call.arguments["check_paths"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .filter_map(|path| self.workspace.resolve(path).ok())
                .map(|path| self.workspace.rel(&path))
                .collect();
            turn.edit_churn.checked_paths(&paths);
        }
        let check_passed = call.name == crate::agent::verify::verify_tool::NAME
            && !output.is_error
            && output.data.as_ref().is_some_and(|data| {
                data["results"].as_array().is_some_and(|results| {
                    !results.is_empty()
                        && results.iter().all(|result| {
                            result["status"] == "passed"
                                && result["ran"] == true
                                && result["reused"] == false
                        })
                })
            });
        // A failed mutation that committed nothing is still a repeated attempt on that file.
        // Nothing is recorded while the guard is off, so it can neither advise nor withhold a write.
        let churn_guard = self.config.reliability.edit_churn_guard;
        if churn_guard
            && output.is_error
            && !controller_blocked
            && !recovery_blocked
            && status != tools::ToolStatus::Skipped
            && changed.is_empty()
            && matches!(call.name.as_str(), "edit" | "write" | "ast_edit")
        {
            let failed_targets: Vec<String> = match call.name.as_str() {
                "edit" => crate::tools::editing_targets(self.edit_mode(), &call.arguments)
                    .unwrap_or_default(),
                "write" => {
                    crate::tools::declared_write_targets(&call.arguments).unwrap_or_default()
                }
                _ => call.arguments["path"]
                    .as_str()
                    .map(|p| vec![p.to_owned()])
                    .unwrap_or_default(),
            };
            for target in failed_targets {
                if let Ok(path) = self.workspace.resolve(&target) {
                    turn.edit_churn.observe_failed(&self.workspace.rel(&path));
                }
            }
        }
        if churn_guard && let Some(advice) = turn.edit_churn.observe(&changed, check_passed) {
            ui.event(&crate::agent::ui::ui_event::UiEvent::new(
                crate::agent::ui::ui_event::EventKind::Recovery,
                "Repeated edits to one file without a passing check; asking the model to reconsider",
            ));
            turn.notices
                .push_advisory(crate::agent::run::guidance::Priority::Loop, advice);
        }
        if status != tools::ToolStatus::Skipped {
            match turn.stall.call(call, output.is_error) {
                crate::agent::safety::guard::Stall::Warn(advice) => {
                    if self.config.reliability.enabled {
                        engine.arm(call, &advice);
                        ui.diagnostic(&format!("Recovery checkpoint: `{}` keeps failing; correct its arguments or choose a different concrete action.", call.name));
                    } else {
                        ui.event(&crate::agent::ui::ui_event::UiEvent::new(
                            crate::agent::ui::ui_event::EventKind::Recovery,
                            advice.as_str(),
                        ));
                    }
                    let advice =
                        crate::agent::safety::guard::record_escalation(&mut output.text, advice);
                    turn.notices
                        .push_advisory(crate::agent::run::guidance::Priority::Failure, advice);
                }
                crate::agent::safety::guard::Stall::None => {}
            }
        }
        Ok(SettledCall {
            call,
            output,
            image,
            tool_seconds,
            status,
            duplicate,
            is_duplicate,
            search_note,
            repro_advice,
        })
    }

    /// Close committed effects exactly once, before any verification consumes their revision.
    pub(in crate::agent) fn settle_tool_mutation(
        &mut self,
        call: &ToolCall,
        output: &mut ToolOutput,
    ) -> Option<&'static str> {
        self.step_checks.effects_unknown |=
            output.execution.effects == tools::surface::outcome::Effects::Unknown;
        if let Some(checkpoints) = &self.checkpoints {
            checkpoints.settle_changes();
        }
        // Committed paths count even after partial failure. The name list covers writers
        // that commit without reporting paths.
        if !output.execution.changed_paths.is_empty()
            || (!output.is_error
                && output.execution.effects != tools::surface::outcome::Effects::None
                && matches!(call.name.as_str(), "write" | "edit" | "ast_edit" | "solve"))
        {
            if !self.verify_batch.settle_once(&mut output.execution) {
                return None;
            }
            self.step_checks.mutations += 1;
            self.behavioral_checks.clear();
            // Invalidate the cached portable-rule catalog when a mutation touches a rule path.
            let touches_rules = output.execution.changed_paths.iter().any(|path| {
                path.components().any(|comp| {
                    matches!(
                        comp.as_os_str().to_str(),
                        Some(
                            ".dial"
                                | ".claude"
                                | ".cursor"
                                | ".windsurf"
                                | ".clinerules"
                                | ".github"
                        )
                    )
                })
            });
            if touches_rules {
                self.context_rule_catalog = None;
            }
            if !self.hermetic {
                if !output.execution.changed_paths.is_empty() {
                    for path in &output.execution.changed_paths {
                        self.step_checks.visual.changed(path);
                    }
                } else if let Some(path) = call.arguments["path"].as_str() {
                    self.step_checks.visual.changed(Path::new(path));
                }
            }
            if self.repro_first_fires(call, crate::config::types::ReproFirst::Advise) {
                return Some(crate::agent::verify::repro_first::ADVICE);
            }
        }
        None
    }
}

/// Records or clears `stopped_shell_job` for `&`-backgrounded commands. Detached launches
/// (`setsid`/`disown`) leave Dial's process group and are not stopped on return, so they neither
/// set nor keep an earlier stopped-job reminder.
pub(in crate::agent) fn track_stopped_shell_job(
    slot: &mut Option<String>,
    call: &ToolCall,
    output: &ToolOutput,
) {
    if call.name == "bash"
        && let Some(command) = call.arguments["command"].as_str()
        && output.execution.process.as_ref().is_some_and(|p| p.started)
    {
        if crate::agent::behavior::failure_guidance::detaches(command) {
            if !output.is_error {
                *slot = None;
            }
        } else if crate::agent::safety::approval::leaves_async_job(command) {
            let shown = crate::agent::safety::guard::clip_middle(command.trim(), 160);
            *slot = Some(shown);
        }
    } else if call.name == "bg" && call.arguments["action"] == "start" && !output.is_error {
        *slot = None;
    }
}

/// Immediate warning appended when an unattended run starts a non-durable session job.
pub(in crate::agent) fn unattended_session_job_note(
    unattended: bool,
    call: &ToolCall,
    output: &ToolOutput,
) -> Option<String> {
    if !unattended || output.is_error {
        return None;
    }
    let job_id = if call.name == "bash" {
        output
            .data
            .as_ref()
            .and_then(|data| data["background_job"].as_str())
    } else if call.name == "bg"
        && call.arguments["action"] == "start"
        && call.arguments["persist"] != true
    {
        output
            .data
            .as_ref()
            .and_then(|data| data["job"]["name"].as_str())
    } else {
        None
    }?;
    Some(format!(
        "\n[Dial] Session job `{job_id}` stops when this unattended run exits. If the task needs it to stay running afterwards, use `jobs` action=kill name={job_id}, then action=start persist=true name=<name> (without `ready`), and verify it."
    ))
}

/// Apply a settled shell check result without letting an uncounted exit-0 probe
/// (for example `display_only`, masked pipeline, or input-only check) erase an
/// earlier passing receipt on the same revision. Real failures still clear it.
fn apply_shell_check_outcome(
    checks: &mut crate::agent::StepChecks,
    outcome: Option<bool>,
    self_confirming: Option<Vec<String>>,
    warn_self_confirming: bool,
    implicit_paths: Option<&[String]>,
    output_text: &mut String,
) {
    let Some(passed) = outcome else {
        return;
    };
    let revision = checks.revision();
    checks.shell_check_passed = passed.then_some(revision);
    if passed {
        // A passing check after a validation command could not launch is its substitute.
        checks.validation_launch_gap = false;
        if warn_self_confirming && let Some(values) = self_confirming.as_deref() {
            output_text.push_str(&crate::agent::verify::checks::self_confirming_tool_note(
                values,
            ));
        } else if let Some(paths) = implicit_paths {
            output_text.push_str(&crate::agent::verify::checks::implicit_check_note(paths));
        }
        checks.self_confirming_check = self_confirming.map(|values| (revision, values));
    } else {
        checks.self_confirming_check = None;
    }
}

#[cfg(test)]
mod tests;
