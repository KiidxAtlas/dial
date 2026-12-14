//! Execute one admitted call, retaining launch-time and controller facts for settlement.
use super::*;

impl Agent<'_> {
    pub(super) fn dispatch_one<'reply>(
        &mut self,
        turn: &mut TurnState<'_>,
        context: &mut DispatchContext<'_>,
        request: &RoundRequest<'reply>,
        index: usize,
        batch: &mut BatchState,
        outcome: &mut ToolOutcome,
    ) -> Result<ExecutedCall<'reply>> {
        let RoundRequest {
            step,
            single_call,
            reply,
            deferred_calls,
            argument_routes,
            argument_errors,
            request_tools,
        } = *request;
        let call = &reply.tool_calls[index];
        let provenance = crate::agent::safety::approval::CallProvenance::from_reply(reply);
        let engine = &mut *context.engine;
        let backend = &mut *context.backend;
        let schemas = context.schemas;
        let ui = &mut *context.ui;
        let streamed = &mut *context.streamed;
        let BatchState {
            parallel,
            prerequisites,
            launch_sources,
            ..
        } = batch;
        let todo_before = self.todo.snapshot();
        let observed_sources = self.experience_sources(call, ui);
        let check_form = |index, call: &ToolCall| {
            if let Some(schema) = deferred_calls.get(&index) {
                call_form_error(
                    call,
                    std::slice::from_ref(schema),
                    std::slice::from_ref(&call.name),
                )
            } else {
                call_form_error(call, schemas, &turn.names)
            }
        };
        // Read-only batch results may already have finished before a prior
        // result arms recovery. Consume those results honestly; never label
        // a prefetched operation as unexecuted or shift its result to another call.
        // One-call contract: a leading admitted read-only inspection still runs, so the round
        // is not wasted; every other call in the batch is skipped unexecuted. Computed once in
        // `prepare_batch` so call 0 arming a retry barrier cannot flip it mid-batch.
        let first_ran = batch.single_call_first_ran;
        let mut retry_barrier = false;
        let form = (if parallel.contains_key(&index) {
                None
            } else if let Some(reason) = engine.rejection_at(&self.workspace, call) {
                retry_barrier = reason.execution.retry_barrier;
                Some(("recovery_checkpoint", reason.text))
            } else if single_call && reply.tool_calls.len() > 1 && !(first_ran && index == 0) {
                Some(("batch_contract", if first_ran {
                    "This request permits one tool call. Only the first call (a read-only inspection) ran; this call was skipped without executing it. Await that result, then choose one action.".into()
                } else {
                    "This request permits one tool call. The entire batch is rejected without executing it; choose one action and await its result.".into()
                }))
            } else if let Some(error) = argument_errors.get(&index) {
                Some(("invalid_arguments", error.reason.clone()))
            } else { check_form(index, call) }).map(|(kind, why)| {
                if kind == "unknown_tool"
                    && !self.hermetic
                    && !self.plan_mode
                    && turn.names.iter().any(|n| n == "tool_search")
                    && self.catalog().iter().any(|n| n == &call.name)
                {
                    (kind, format!("`{}` is a loadable tool not yet active in this turn. Use `tools` action=discover to find its public label, then use `tools` action=load with that label in names. Use the supplied schema on the next request.", call.name))
                } else if kind == "schema" && let Some((keys, owners)) = argument_routes.get(&index) {
                    let keys = keys.iter().map(|key| format!("`{key}`")).collect::<Vec<_>>().join(", ");
                    let owners = owners.iter().map(|name| format!("`{name}`")).collect::<Vec<_>>().join(" or ");
                    (kind, format!("`{}` does not accept {keys} ({why}). The matching capability ({owners}) has been loaded for the next request; this call was not executed. Use its new schema and action; normal approvals and sandbox restrictions still apply.", call.name))
                } else if kind == "schema" && let Some(help) = self.parameter_help(&call.name) {
                    // The full parameter list replaces the short guide: one field list, not two.
                    let problem = why
                        .split_once(crate::runtime::arguments::GUIDE_SEPARATOR)
                        .map_or(why.as_str(), |(problem, _)| problem);
                    (kind, format!("{problem}. Not run; fix the arguments and call again.\n{help}"))
                } else {
                    (kind, why)
                }
            }).or_else(|| {
                (call.name == "finish" && index + 1 != reply.tool_calls.len()).then(|| {
                    (
                        "invalid_arguments",
                        "finish must be the last call in a batch".to_owned(),
                    )
                })
            });
        let contract_failed = form.is_some();
        let recovery_blocked = form
            .as_ref()
            .is_some_and(|(kind, _)| *kind == "recovery_checkpoint");
        let mut image = None;
        let mut preflight = None;
        if form.is_none() && parallel.is_empty() {
            preflight = self.native_edit_preflight(turn, call, ui);
        }
        let controller_blocked = preflight.is_some() || form.is_some();
        let mut tool_seconds = 0.0;
        // Batched launches retain the snapshot captured before their group was dispatched.
        // A hook may rewrite the command, so no source identity is credited for that path.
        let target_sources = launch_sources.remove(&index).unwrap_or_else(|| {
            if crate::agent::safety::hooks::wanted_for_tool(
                self.tool_hooks(),
                "pre_tool_use",
                &call.name,
            ) {
                Default::default()
            } else {
                self.step_checks
                    .targets
                    .prepare(&self.workspace, &call.name, &call.arguments)
            }
        });
        // Duration, execution and reuse facts for the per-call trace; only the dispatch branch sets them.
        let mut dispatch_facts: Option<(f64, bool, bool)> = None;
        let output = if let Some(output) = preflight {
            ui.tool_call_with_args(&call.id, &call.name, &summarize(call), &call.arguments);
            ui.tool_result_with_id(&call.id, &call.name, &output);
            output
        } else if let Some((kind, why)) = form {
            self.metrics.tool_contract_errors += 1;
            self.record(
                step,
                "tool_form_failure",
                json!({"kind":kind,"name":call.name}),
            )?;
            outcome.form_kinds.push(kind.to_owned());
            if !call.malformed_arguments {
                outcome
                    .rejected_calls
                    .push(rejected_tool_call_message(call));
            }
            let problem = match kind {
                "invalid_arguments" => argument_errors.get(&index).and_then(|e| e.problem.clone()),
                "schema" => deferred_calls
                    .get(&index)
                    .or_else(|| schemas.iter().find(|s| s["function"]["name"] == call.name))
                    .and_then(|s| {
                        crate::runtime::arguments::field_problem(
                            &s["function"]["parameters"],
                            &call.arguments,
                        )
                    }),
                _ => None,
            };
            let mut output = ToolOutput {
                execution: Default::default(),
                // Typed refusal kind for the stats ledger (`telemetry::error_class`).
                data: Some(json!({"call_form": {"kind": kind, "executed":false, "effects":"none", "problem":problem}})),
                text: format!("invalid tool call: {why}"),
                is_error: true,
            }.with_effects(tools::surface::outcome::Effects::None);
            if recovery_blocked {
                output = output
                    .with_status(tools::ToolStatus::Blocked)
                    .with_effects(tools::surface::outcome::Effects::None);
                output.execution.retry_barrier = retry_barrier;
            }
            if kind == "batch_contract" {
                output = output.with_result_origin(tools::surface::outcome::ResultOrigin::Skipped);
            }
            if first_ran && kind == "batch_contract" {
                output = output
                    .with_status(tools::ToolStatus::Skipped)
                    .with_effects(tools::surface::outcome::Effects::None);
            }
            ui.tool_call_with_args(&call.id, &call.name, &summarize(call), &call.arguments);
            ui.tool_timing(&call.id, &call.name, 0.0);
            ui.tool_result_with_id(&call.id, &call.name, &output);
            output
        } else {
            if parallel.is_empty() {
                ui.tool_call_with_args(&call.id, &call.name, &summarize(call), &call.arguments);
            }
            self.record(
                step,
                "tool_call",
                json!({"name":call.name,"input":call.arguments}),
            )?;
            if deferred_calls.contains_key(&index)
                || self.enabled_tools.contains(&call.name)
                || self.discovered_tools().contains(&call.name)
                || self.tool_routing.selected.contains(&call.name)
            {
                self.metrics.dynamic_tools_used += 1;
            }
            if self.effective_config().experimental.dependency_dispatch
                && !reply.text_calls_lifted
                && !self.hermetic
                && !single_call
                && parallel.is_empty()
            {
                let mut plan = self.dependency_wave(&reply.tool_calls[index..]);
                let mut admitted = 0;
                for candidate in &plan.calls {
                    let candidate_index = index + admitted;
                    let candidate_form_err =
                        if let Some(schema) = deferred_calls.get(&candidate_index) {
                            call_form_error(
                                candidate,
                                std::slice::from_ref(schema),
                                std::slice::from_ref(&candidate.name),
                            )
                        } else {
                            call_form_error(candidate, schemas, &turn.names)
                        };
                    if argument_errors.contains_key(&candidate_index)
                        || candidate_form_err.is_some()
                        || engine.rejection_at(&self.workspace, candidate).is_some()
                        || prerequisites
                            .rejection(&self.workspace, self.edit_mode(), &self.ext, candidate)
                            .is_some()
                        || (admitted > 0 && self.may_need_native_edit_preflight(turn, candidate))
                    {
                        break;
                    }
                    admitted += 1;
                }
                if admitted < plan.calls.len() {
                    plan.close_at(admitted, "admission");
                    self.efficiency_metrics
                        .scheduling
                        .barrier("admission", plan.barrier_tool.as_deref());
                }
                let dispatchable = plan.dispatchable();
                let verifies = plan
                    .calls
                    .iter()
                    .any(|call| crate::agent::verify::verify_tool::check_option(call).is_some());
                let footprints = std::mem::take(&mut plan.footprints);
                let group = plan.calls;
                if dispatchable
                    && !streamed
                        .as_ref()
                        .is_some_and(|s| group.first().is_some_and(|call| s.has(call)))
                {
                    self.drain_background_check(ui, true);
                    // Waves admit only hook-free calls with resolved footprints; a closing
                    // verification may touch anything, so it discards the stream.
                    let mut beside = 0;
                    if let Some(streamed) = streamed.as_mut() {
                        if verifies {
                            streamed.invalidate();
                        } else {
                            streamed.retain_disjoint(&footprints);
                            // A member waits for a human: start later reads disjoint from the
                            // whole wave meanwhile; they are held until the wave settles.
                            if group
                                .iter()
                                .any(|member| self.approval_prompt_pending(member, provenance))
                            {
                                beside = streamed.start_beside(
                                    &footprints,
                                    &reply.tool_calls[index + group.len()..],
                                    &mut |offset, later| {
                                        let later_index = index + group.len() + offset;
                                        !argument_errors.contains_key(&later_index)
                                            && self.groupable_read(
                                                engine,
                                                schemas,
                                                &turn.names,
                                                deferred_calls.get(&later_index),
                                                prerequisites,
                                                later,
                                            )
                                    },
                                );
                                if beside > 0 {
                                    ui.diagnostic(&format!("Streaming dispatch: {beside} later read(s) started while the native wave awaits approval."));
                                }
                            }
                        }
                    }
                    for candidate in group.iter().skip(1) {
                        ui.tool_call_with_args(
                            &candidate.id,
                            &candidate.name,
                            &summarize(candidate),
                            &candidate.arguments,
                        );
                    }
                    for (offset, candidate) in group.iter().enumerate().skip(1) {
                        let sources = if crate::agent::safety::hooks::wanted_for_tool(
                            self.tool_hooks(),
                            "pre_tool_use",
                            &candidate.name,
                        ) {
                            Default::default()
                        } else {
                            self.step_checks.targets.prepare(
                                &self.workspace,
                                &candidate.name,
                                &candidate.arguments,
                            )
                        };
                        launch_sources.insert(index + offset, sources);
                    }
                    let read_reuse = engine.reusable_reads(|id| self.holds_full_result(id));
                    let outputs =
                        self.dispatch_dependency_wave(backend, &group, ui, Some(&read_reuse));
                    if beside > 0
                        && let Some(streamed) = streamed.as_mut()
                    {
                        for (output, _) in &outputs {
                            streamed.settled_beside(output);
                        }
                    }
                    for (candidate, (output, seconds)) in group.iter().zip(&outputs) {
                        // Image results are announced below, after their large wire payload has
                        // been replaced with the immutable preview URI.
                        if crate::agent::run::dispatch::has_image_payload(output) {
                            continue;
                        }
                        ui.tool_timing(&candidate.id, &candidate.name, *seconds);
                        ui.tool_result_with_id(&candidate.id, &candidate.name, output);
                    }
                    parallel.extend((index..).zip(outputs));
                }
            }
            if !single_call
                    && !reply.text_calls_lifted
                    && parallel.is_empty()
                    // Rewrites must pass the serial controller's schema and approval checks.
                    && !crate::agent::safety::hooks::wanted_for_tool(
                        self.tool_hooks(),
                        "pre_tool_use",
                        &call.name,
                    )
                    && crate::agent::safety::approval::parallel_read(&self.ext, &call.name, &call.arguments)
                    && !crate::agent::safety::approval::denied_by_rule(&self.always, call, self.workspace.root())
            {
                let count = reply.tool_calls[index..]
                    .iter()
                    .take(crate::agent::run::dispatch::MAX_BATCH_ENTRIES)
                    .enumerate()
                    .take_while(|(offset, candidate)| {
                        let candidate_index = index + offset;
                        !argument_errors.contains_key(&candidate_index)
                            && self.groupable_read(
                                engine,
                                schemas,
                                &turn.names,
                                deferred_calls.get(&candidate_index),
                                prerequisites,
                                candidate,
                            )
                    })
                    .count();
                let group = &reply.tool_calls[index..index + count];
                if count > 0 {
                    let group_started = Instant::now();
                    let reused_before = streamed.as_ref().map_or(0, |s| s.statistics().1);
                    let mut steering = Vec::new();
                    let read_reuse = engine.reusable_reads(|id| self.holds_full_result(id));
                    let outputs = crate::agent::run::dispatch::parallel_round_reads(
                        ParallelToolContext {
                            workspace: &self.workspace,
                            config: self.effective_config(),
                            ext: &self.ext,
                            interrupt: &self.interrupt,
                            ui,
                            pending_steering: &mut steering,
                            deadline: self.modes.launch.deadline,
                        },
                        group,
                        Some(&call.id),
                        Some(&read_reuse),
                        streamed.as_mut(),
                    );
                    self.efficiency_metrics.scheduling.group(
                        "reads",
                        count,
                        group_started.elapsed(),
                        outputs.iter().map(|(_, seconds)| *seconds),
                    );
                    self.pending_tool_steering.extend(steering);
                    parallel.extend((index..).zip(outputs));
                    let reused = streamed
                        .as_ref()
                        .map_or(0, |s| s.statistics().1)
                        .saturating_sub(reused_before);
                    if reused > 0 {
                        ui.diagnostic(&format!("Streaming dispatch: {reused} of {count} grouped read(s) reused results started while the reply streamed."));
                    }
                }
            }

            let result_presented = parallel
                .get(&index)
                .is_some_and(|(out, _)| !crate::agent::run::dispatch::has_image_payload(out));
            let (mut out, seconds, executed, action) = match parallel.remove(&index) {
                Some(result) => {
                    // Batched bash skips `dispatch`; record verification evidence as the serial path does.
                    if call.name == "bash" {
                        self.note_verification(call, &result.0, ui);
                    }
                    // Batched and streamed-reuse calls also skip the mode hooks `dispatch` runs:
                    // without this, goal mode saw a turn of batched reads as no activity and
                    // stopped its automation as stalled.
                    crate::agent::modes::lifecycle::Lifecycle::dispatched(self, call, &result.0);
                    let action =
                        crate::agent::run::public_tools::public_action(&call.name, &call.arguments);
                    (result.0, result.1, true, action)
                }
                None if call.name == "finish"
                    && call.arguments["outcome"] == "completed"
                    && (outcome.execution_failed || !outcome.form_kinds.is_empty()) =>
                {
                    self.step_checks.finish_accepted = true;
                    (
                        ToolOutput::structured(json!({
                            "accepted_outcome": self.completion_rejection_outcome(),
                            "reason": "Completion cannot follow a failed or refused call in the same batch.",
                        })),
                        0.0,
                        false,
                        None,
                    )
                }
                None => {
                    // A serial call may change what an early read observed; keep only results it
                    // provably cannot have changed.
                    let mut beside = 0;
                    if let Some(streamed) = streamed.as_mut() {
                        let hooked = ["pre_tool_use", "post_tool_use"].iter().any(|event| {
                            crate::agent::safety::hooks::wanted_for_tool(
                                self.tool_hooks(),
                                event,
                                &call.name,
                            )
                        });
                        let footprint = crate::agent::run::dependency_dispatch::footprint_for(
                            &self.workspace,
                            self.edit_mode(),
                            &self.ext,
                            call,
                        );
                        let verifies =
                            crate::agent::verify::verify_tool::check_option(call).is_some();
                        // While this call waits for a human, later reads it cannot affect start;
                        // their results are held until it settles. Scheduling grants nothing:
                        // the call is still authorized below, and a denied call never runs.
                        if let Some(barrier) = footprint.as_ref()
                            && !hooked
                            && !verifies
                            && !single_call
                            && !reply.text_calls_lifted
                            && self.approval_prompt_pending(call, provenance)
                        {
                            beside = streamed.start_beside(
                                std::slice::from_ref(barrier),
                                &reply.tool_calls[index + 1..],
                                &mut |offset, later| {
                                    let later_index = index + 1 + offset;
                                    !argument_errors.contains_key(&later_index)
                                        && self.groupable_read(
                                            engine,
                                            schemas,
                                            &turn.names,
                                            deferred_calls.get(&later_index),
                                            prerequisites,
                                            later,
                                        )
                                },
                            );
                            if beside > 0 {
                                ui.diagnostic(&format!("Streaming dispatch: {beside} later read(s) started while {} awaits approval.", call.name));
                            }
                        }
                        streamed.ran(call, hooked, footprint);
                    }
                    let started = Instant::now();
                    let reuse = engine.reusable_reads(|id| self.holds_full_result(id));
                    let (out, action) =
                        crate::agent::run::public_tools::with_callback_offer(request_tools, || {
                            self.dispatch_from_reusing(
                                backend,
                                call,
                                provenance,
                                ui,
                                Some(&reuse),
                                crate::agent::run::public_tools::memory::ranked_source_offered(
                                    |_| true,
                                ),
                            )
                        });
                    if beside > 0
                        && let Some(streamed) = streamed.as_mut()
                    {
                        streamed.settled_beside(&out);
                    }
                    (out, started.elapsed().as_secs_f64(), true, action)
                }
            };
            let reused = out
                .data
                .as_ref()
                .is_some_and(|data| data["read_reuse"]["fully_reused"] == true);
            let executed = executed && !reused;
            dispatch_facts = Some((seconds, executed, reused));
            // Only admitted calls that reached execution count; rejected, skipped and blocked forms do not.
            if executed {
                self.metrics.tool_trace.record_invoked(&call.name);
                use crate::tools::surface::outcome::ToolStatus;
                if let Some(action) = action
                    && !matches!(
                        out.execution.status,
                        Some(ToolStatus::Blocked | ToolStatus::Skipped)
                    )
                    && crate::tools::surface::outcome::result_origin(&out).is_none()
                {
                    self.metrics.tool_trace.record_invoked_action(action);
                }
                if call.name == "read"
                    && !out.is_error
                    && let Some(path) = call.arguments["path"].as_str()
                    && let Ok((uri, _)) =
                        crate::tools::integrations::resources::artifact_target(path)
                {
                    self.metrics.artifacts_retrieved += 1;
                    if self.session.control_state()["truncated_artifacts"]
                        .as_array()
                        .is_some_and(|uris| uris.iter().any(|known| known.as_str() == Some(&uri)))
                    {
                        self.metrics.truncated_recoveries += 1;
                    }
                }
                if matches!(call.name.as_str(), "tool_search" | "tool_load") {
                    turn.capability_search.searched();
                }
                self.efficiency_metrics.tool_result(
                    call,
                    !out.execution.changed_paths.is_empty(),
                    self.workflow_started.elapsed(),
                );
            }
            if !out.is_error {
                match crate::agent::run::dispatch::capture_output_image(
                    &self.workspace,
                    call,
                    &mut out,
                ) {
                    Ok(attachment) => image = attachment,
                    Err(e) if call.name == "browser" || call.name == "computer" => {
                        out = ToolOutput {
                            execution: Default::default(),
                            data: None,
                            text: format!("retaining {} screenshot: {e:#}", call.name),
                            is_error: true,
                        }
                    }
                    Err(e)
                        if call.name == "session_search"
                            && call.arguments["view"] == "layers"
                            && call.arguments["format"] == "image" =>
                    {
                        out = ToolOutput::err(format!(
                            "retaining Snapcompact view: {e:#}; use format:text"
                        ));
                    }
                    // The text result stands on its own; only the attachment is lost.
                    Err(e) => out
                        .text
                        .push_str(&format!("\n[Image attachment unavailable: {e:#}]")),
                }
                if !out.is_error {
                    self.hear_tool_audio(backend, &mut out);
                }
            }
            if !result_presented {
                ui.tool_timing(&call.id, &call.name, seconds);
            }
            tool_seconds = seconds;
            if call.name == "task"
                && let Some(data) = &out.data
            {
                self.efficiency_metrics.worker_results(data);
            }
            self.observe_tool_routing(call, &out);
            if !result_presented {
                ui.tool_result_with_id(&call.id, &call.name, &out);
            }
            out
        };
        let (seconds, executed, reused) = dispatch_facts.unwrap_or((0.0, false, false));
        // Only argument names the offered schema declares may enter the trace (see tool_trace.rs).
        // Executed deferred calls use their resolved catalog schema so they are not mislabeled unoffered.
        let (offered, known_keys) = match schemas
            .iter()
            .find(|schema| schema["function"]["name"] == call.name.as_str())
            .or_else(|| deferred_calls.get(&index))
        {
            Some(schema) => {
                let mut keys: Vec<String> = schema
                    .pointer("/function/parameters/properties")
                    .and_then(|properties| properties.as_object())
                    .map(|properties| properties.keys().cloned().collect())
                    .unwrap_or_default();
                keys.extend(
                    crate::tools::accepted_argument_names(&call.name)
                        .into_iter()
                        .map(str::to_owned),
                );
                (true, keys)
            }
            None => (false, Vec::new()),
        };
        self.metrics
            .tool_trace
            .record_call(crate::agent::tool_trace::CallObservation {
                known_keys: &known_keys,
                tool: &call.name,
                offered,
                arguments: &call.arguments,
                seconds,
                is_error: output.is_error,
                error_text: &output.text,
                executed,
                reused,
            });
        if call.name == "bg" && call.arguments["action"] == "wait" && executed {
            let waiting = &mut self.metrics.waiting;
            waiting.tool_waits += 1;
            waiting.tool_wait_ms += (seconds.max(0.0) * 1000.0).round() as u64;
            if output.text.starts_with("not ready: timed out") {
                waiting.tool_wait_timeouts += 1;
            }
        }
        Ok(ExecutedCall {
            call,
            index,
            output,
            image,
            contract_failed,
            recovery_blocked,
            controller_blocked,
            review_admitted: executed || reused,
            tool_seconds,
            todo_before,
            observed_sources,
            target_sources,
        })
    }
    /// The parallel-read group's admission for one call, shared with reads started beside a
    /// pending approval so a held result is only ever produced for a call the group would run.
    fn groupable_read(
        &self,
        engine: &mut crate::agent::run::engine::Engine,
        schemas: &[Value],
        names: &[String],
        deferred_schema: Option<&Value>,
        prerequisites: &crate::agent::run::dependency_dispatch::BatchPrerequisites,
        call: &ToolCall,
    ) -> bool {
        let form_ok = if let Some(schema) = deferred_schema {
            call_form_error(
                call,
                std::slice::from_ref(schema),
                std::slice::from_ref(&call.name),
            )
            .is_none()
        } else {
            call_form_error(call, schemas, names).is_none()
        };
        !crate::agent::safety::hooks::wanted_for_tool(self.tool_hooks(), "pre_tool_use", &call.name)
            && !crate::agent::safety::hooks::wanted_for_tool(
                self.tool_hooks(),
                "post_tool_use",
                &call.name,
            )
            && (self.pending_check.is_none() || call.name != "bash")
            && crate::agent::safety::approval::parallel_read(&self.ext, &call.name, &call.arguments)
            && !crate::agent::safety::approval::denied_by_rule(
                &self.always,
                call,
                self.workspace.root(),
            )
            && form_ok
            && prerequisites
                .rejection(&self.workspace, self.edit_mode(), &self.ext, call)
                .is_none()
            && crate::agent::run::directory_access::pending_directories(
                &self.workspace,
                &self.ext,
                &call.name,
                &call.arguments,
            )
            .is_empty()
            && crate::agent::run::dispatch::image_question(call).is_none()
            && !self.speculative_pending(call)
            && engine.rejection_at(&self.workspace, call).is_none()
    }
}

#[cfg(test)]
mod tests;
