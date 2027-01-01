//! One reply's tool round: run every admitted call in order, then settle the round.
use super::*;
use std::ops::ControlFlow;

mod dispatch;
mod input_preservation;
mod prepare;
mod publish;
mod settle;
mod shell_undo;

/// Runtime services borrowed for dispatch only; execution authority stays with their owners.
struct DispatchContext<'a> {
    engine: &'a mut crate::agent::run::engine::Engine,
    backend: &'a mut Backend,
    schemas: &'a [Value],
    ui: &'a mut dyn Ui,
    streamed: &'a mut Option<crate::agent::run::streaming_dispatch::StreamingDispatch>,
}

/// Immutable request facts, split from the reply's mutable streamed-result queue.
struct RoundRequest<'a> {
    step: u32,
    single_call: bool,
    reply: &'a llm::Reply,
    deferred_calls: &'a std::collections::HashMap<usize, Value>,
    argument_routes: &'a std::collections::HashMap<usize, (Vec<String>, Vec<String>)>,
    argument_errors:
        &'a std::collections::HashMap<usize, crate::agent::run::public_tools::DecodeRefusal>,
    request_tools: &'a [Value],
}

/// Operational batch state, not a second copy of the round's outcome.
#[derive(Default)]
struct BatchState {
    duplicates: Option<Vec<crate::agent::safety::guard::DuplicateAnswer>>,
    parallel: std::collections::BTreeMap<usize, (ToolOutput, f64)>,
    prerequisites: crate::agent::run::dependency_dispatch::BatchPrerequisites,
    launch_sources:
        std::collections::BTreeMap<usize, crate::agent::verify::targets::LaunchSnapshot>,
    boundary: Option<String>,
    single_call_first_ran: bool,
}

/// Facts captured before or during execution, consumed once by settlement.
struct ExecutedCall<'a> {
    call: &'a ToolCall,
    index: usize,
    output: ToolOutput,
    image: Option<Value>,
    contract_failed: bool,
    recovery_blocked: bool,
    controller_blocked: bool,
    review_admitted: bool,
    tool_seconds: f64,
    todo_before: Value,
    observed_sources: std::collections::BTreeMap<String, Option<String>>,
    target_sources: crate::agent::verify::targets::LaunchSnapshot,
}

/// Publication can change presentation, but cannot re-decide execution or recovery.
struct SettledCall<'a> {
    call: &'a ToolCall,
    result_kind: crate::agent::behavior::failure_guidance::ResultKind,
    output: ToolOutput,
    image: Option<Value>,
    tool_seconds: f64,
    status: tools::ToolStatus,
    duplicate: Option<String>,
    is_duplicate: bool,
    search_note: Option<String>,
    repro_advice: Option<&'static str>,
}

impl Agent<'_> {
    pub(super) fn execute_round(
        &mut self,
        turn: &mut TurnState<'_>,
        engine: &mut crate::agent::run::engine::Engine,
        backend: &mut Backend,
        schemas: &mut Vec<Value>,
        ui: &mut dyn Ui,
        mut round: Round,
    ) -> Result<crate::agent::run::engine::Tick<TurnReport>> {
        // Unconsumed speculative reads are dropped when this round ends, on every exit path.
        self.pending_batch_approvals.clear();
        let _speculative_batch = self.workspace.speculation.batch();
        self.ask_before_web = turn.search_budget.as_ref().is_some_and(|b| b.ask_first);
        let dispatched = self.dispatch_calls(turn, engine, backend, schemas, ui, &mut round);
        self.ask_before_web = false;
        // Tickets belong to this exact reply, including when dispatch exits with an error.
        self.pending_batch_approvals.clear();
        if let ControlFlow::Break(tick) = dispatched? {
            return Ok(tick);
        }
        engine.research_round();
        self.settle_round(turn, engine, backend, schemas, ui, round)
    }

    /// Read-only check for whether `native_edit_preflight` could block or advise on `call`.
    /// Used during speculative dependency-wave admission so `turn.prechecked_paths` and
    /// `turn.notices` are never mutated (and advice is never discarded) before
    /// the call actually reaches serial dispatch.
    fn may_need_native_edit_preflight(&self, turn: &TurnState<'_>, call: &ToolCall) -> bool {
        if call.name == "write" {
            let mut expanded = call.clone();
            if crate::agent::window::file_handles::expand(&self.workspace, &mut expanded).is_ok()
                && let (Some(path), Some(content)) = (
                    expanded.arguments["path"].as_str(),
                    expanded.arguments["content"].as_str(),
                )
                && let Ok(path) = self.workspace.resolve(path)
                && turn
                    .edit_churn
                    .rewrite_rejection(&self.workspace.rel(&path), content.len())
                    .is_some()
            {
                return true;
            }
        }
        if call.name == "write"
            && self.config.efficiency.small_case_guard
            && let Some(content) = call.arguments["content"].as_str()
            && turn.edit_churn.large_write_notice_due(
                content.len(),
                turn.reliability.passing_checks + turn.reliability.failing_checks,
            )
        {
            return true;
        }
        let pending = self.unchecked_edit_files(turn, call);
        // A failed lookup goes to the serial preflight, which reports it.
        !pending.is_empty()
            && self
                .codebase
                .as_ref()
                .is_some_and(|cache| cache.has_claims_citing(&pending).unwrap_or(true))
    }

    /// Existing workspace files a native edit names, in any edit form, whose saved claims have not
    /// been settled this turn. Empty when the targets cannot be determined: the edit itself then
    /// reports the problem.
    fn unchecked_edit_files(&self, turn: &TurnState<'_>, call: &ToolCall) -> Vec<String> {
        if self.hermetic
            || !self.guards_active()
            || self.codebase.is_none()
            || !crate::tools::surface::families::is_file_edit(&call.name)
        {
            return Vec::new();
        }
        let mut call = call.clone();
        if crate::agent::window::file_handles::expand(&self.workspace, &mut call).is_err() {
            return Vec::new();
        }
        let targets = if call.name == "ast_edit" {
            call.arguments["path"]
                .as_str()
                .and_then(|path| self.workspace.resolve(path).ok())
                .into_iter()
                .collect()
        } else {
            crate::agent::workflow::recovery_checkpoint::declared_targets(&self.workspace, &call)
        };
        let files: std::collections::BTreeSet<String> = targets
            .iter()
            // A new file has no saved claims to outdate.
            .filter(|path| path.is_file())
            .filter_map(|path| path.strip_prefix(self.workspace.root()).ok())
            .map(|path| path.to_string_lossy().into_owned())
            .filter(|path| !turn.prechecked_paths.contains(path))
            .collect();
        files.into_iter().collect()
    }

    /// Pre-edit context for one native write/edit. The lookup runs on a scoped thread only so the
    /// controller can keep pumping `ui.heartbeat()` while it waits; the call is serial by design,
    /// because the result gates this call's admission and ordering of `prechecked_paths`.
    fn native_edit_preflight(
        &mut self,
        turn: &mut TurnState<'_>,
        call: &ToolCall,
        ui: &mut dyn Ui,
    ) -> Option<ToolOutput> {
        if call.name == "write" {
            if self.config.efficiency.small_case_guard
                && let (Some(path), Some(content)) = (
                    call.arguments["path"].as_str(),
                    call.arguments["content"].as_str(),
                )
                && let Some(note) = turn.edit_churn.first_large_write_notice(
                    path,
                    content.len(),
                    turn.reliability.passing_checks + turn.reliability.failing_checks,
                )
            {
                turn.notices
                    .push_advisory(crate::agent::run::guidance::Priority::Review, note);
            }
            let mut expanded = call.clone();
            if crate::agent::window::file_handles::expand(&self.workspace, &mut expanded).is_ok()
                && let (Some(path), Some(content)) = (
                    expanded.arguments["path"].as_str(),
                    expanded.arguments["content"].as_str(),
                )
                && let Ok(path) = self.workspace.resolve(path)
                && let Some(reason) = turn
                    .edit_churn
                    .rewrite_rejection(&self.workspace.rel(&path), content.len())
            {
                return Some(
                    ToolOutput::err(reason)
                        .with_status(tools::ToolStatus::Blocked)
                        .with_effects(tools::surface::outcome::Effects::None),
                );
            }
        }
        self.saved_claims_preflight(turn, call, ui)
    }

    /// Hold an edit once when saved claims citing its files are outdated and the model has not read
    /// those files this turn. Files already read get the same facts as advice, and a retry in a
    /// later reply proceeds. This is a review prompt, not a safety boundary, so a failed lookup
    /// never blocks: path rules, approval and stale-edit checks still apply.
    fn saved_claims_preflight(
        &mut self,
        turn: &mut TurnState<'_>,
        call: &ToolCall,
        ui: &mut dyn Ui,
    ) -> Option<ToolOutput> {
        let cache = self.codebase.clone()?;
        let mut pending = self.unchecked_edit_files(turn, call);
        // An overlapping edit later in the held reply never gets here: `BatchPrerequisites` skips it.
        pending.retain(|path| {
            let held = turn.assumption_refusals.contains(path);
            if held {
                turn.prechecked_paths.insert(path.clone());
            }
            !held
        });
        if pending.is_empty() {
            return None;
        }
        let started = Instant::now();
        let visited = &self.step_checks.visited_paths;
        let paths = &pending;
        let check = thread::scope(|scope| -> Result<_> {
            let (tx, rx) = mpsc::sync_channel(1);
            scope.spawn(move || {
                let _ = tx.send(cache.outdated_claims_citing(paths).map(|outdated| {
                    let unread: Vec<String> = outdated
                        .keys()
                        .filter(|path| !visited.contains(*path))
                        .cloned()
                        .collect();
                    let context = if unread.is_empty() {
                        String::new()
                    } else {
                        cache
                            .architecture_context(&unread.join(" "), 3000)
                            .unwrap_or_default()
                    };
                    (outdated, unread, context)
                }));
            });
            receive_with_heartbeat(&rx, ui)?
        });
        self.efficiency_metrics
            .backend_operation("native_edit_preflight", started.elapsed());
        let (outdated, unread, context) = match check {
            Ok(found) => found,
            Err(error) => {
                ui.diagnostic(&format!(
                    "Could not check saved notes before this edit; continuing without them: {error}"
                ));
                Default::default()
            }
        };
        for path in pending {
            if unread.contains(&path) {
                turn.assumption_refusals.insert(path);
            } else {
                turn.prechecked_paths.insert(path);
            }
        }
        if outdated.is_empty() {
            return None;
        }
        let claims = outdated
            .iter()
            .map(|(path, claims)| format!("{path}: {}", claims.join(", ")))
            .collect::<Vec<_>>()
            .join("; ");
        let correct = "Do not rely on them. Correct a finding you have checked with `memory` action=codebase, operation=remember.";
        if unread.is_empty() {
            turn.notices.push_advisory(
                crate::agent::run::guidance::Priority::Review,
                format!(
                    "<dial-notice kind=\"outdated_saved_notes\">Saved notes about files you are editing are outdated ({claims}). {correct}</dial-notice>"
                ),
            );
            return None;
        }
        let mut held = ToolOutput::err(format!(
                "Not applied: saved notes about these files are outdated ({claims}). {correct} Read {} and the code that depends on it, then retry; the retry will not be held for this again this turn.\n{context}",
                unread.join(", ")
            ))
            .with_status(tools::ToolStatus::Blocked)
            .with_effects(tools::surface::outcome::Effects::None);
        held.execution.review_hold = true;
        Some(held)
    }

    /// Runs the reply's calls in order and records what they produced in `round.outcome`.
    fn dispatch_calls(
        &mut self,
        turn: &mut TurnState<'_>,
        engine: &mut crate::agent::run::engine::Engine,
        backend: &mut Backend,
        schemas: &mut [Value],
        ui: &mut dyn Ui,
        round: &mut Round,
    ) -> Result<ControlFlow<crate::agent::run::engine::Tick<TurnReport>>> {
        // Reads may start beside the turn's opening file scan; anything else waits for it.
        if !round.reply.tool_calls.iter().all(|call| {
            crate::agent::safety::approval::parallel_read(&self.ext, &call.name, &call.arguments)
        }) {
            self.settle_file_baseline();
        }
        let mut batch = self.prepare_batch(turn, engine, schemas, ui, round)?;
        let mut outcome = ToolOutcome {
            short_circuited: batch.duplicates.is_some(),
            ..Default::default()
        };
        let request = RoundRequest {
            step: round.step,
            single_call: round.single_call,
            reply: &round.reply,
            deferred_calls: &round.deferred_calls,
            argument_routes: &round.argument_routes,
            argument_errors: &round.argument_errors,
            request_tools: &round.request_tools,
        };
        let mut context = DispatchContext {
            engine,
            backend,
            schemas,
            ui,
            streamed: &mut round.streamed,
        };
        let step = request.step;
        let reply = request.reply;
        let mut budget = publish::ResultBudget::new(
            if self.hermetic {
                0
            } else {
                publish::ResultBudget::percent(&self.config.efficiency)
            },
            self.budget_window(),
            self.context_usage().0,
        );
        self.verify_batch.begin(&reply.tool_calls);
        self.snapshot_before_shell(&reply.tool_calls, &mut *context.ui);
        for (index, call) in reply.tool_calls.iter().enumerate() {
            let engine = &mut *context.engine;
            let ui = &mut *context.ui;
            let BatchState {
                parallel,
                prerequisites,
                boundary,
                duplicates,
                ..
            } = &mut batch;
            let read_overlap = call.name != "bash"
                && crate::agent::safety::approval::parallel_read(
                    &self.ext,
                    &call.name,
                    &call.arguments,
                )
                && !crate::agent::safety::hooks::wanted_for_tool(
                    self.tool_hooks(),
                    "pre_tool_use",
                    &call.name,
                )
                && !crate::agent::safety::hooks::wanted_for_tool(
                    self.tool_hooks(),
                    "post_tool_use",
                    &call.name,
                );
            self.drain_background_check(ui, !read_overlap);
            if parallel.is_empty()
                && let Some(reason) = engine.pending_refusal()
            {
                self.push(crate::tools::surface::outcome::skipped(&call.id, reason))?;
                continue;
            }
            if self.interrupt.load(Ordering::SeqCst) {
                self.close_interrupted_batch(&reply.tool_calls, index, parallel)?;
                return Ok(ControlFlow::Break(
                    crate::agent::run::engine::Tick::Finished(TurnReport::interrupted(step + 1)),
                ));
            }
            // A deadline or cost cap reached during generation or an earlier call: unstarted calls
            // are answered without running and `settle_round` stops the turn. Results of a group
            // that already ran are still delivered.
            if parallel.is_empty()
                && let Some(reason) = boundary.clone().or_else(|| self.stop_boundary())
            {
                self.push(crate::tools::surface::outcome::skipped(
                    &call.id,
                    &format!("This call was not executed. {reason}"),
                ))?;
                *boundary = Some(reason);
                continue;
            }
            if let Some(results) = duplicates.as_ref() {
                // The loop guard answered this call from the earlier identical round.
                self.record(step, "repeated_call", json!({"name":call.name}))?;
                let answer = &results[index];
                let output = ToolOutput::ok(answer.text.clone()).with_result_origin(
                    tools::surface::outcome::ResultOrigin::Duplicate {
                        call_id: answer.call_id.clone(),
                    },
                );
                ui.tool_not_run(call, &summarize(call), &output);
                self.push(crate::tools::surface::outcome::message(&call.id, &output))?;
                continue;
            }
            if self.edit_preview_intercepted && parallel.is_empty() {
                self.publish_skipped(ui, call, &skipped_output("This call was not executed: a completed, authorized edit preview failed earlier in this assistant batch. Regenerate the edit before starting further tools; completed effects and prefetched results remain intact."))?;
                continue;
            }
            if outcome.portable_batch_intercepted && parallel.is_empty() {
                self.publish_skipped(ui, call, &skipped_output("This call was not executed: portable guidance intercepted an earlier native-code callback in this assistant batch. Regenerate with the staged guidance before any further tool action."))?;
                continue;
            }
            outcome.steering.extend(
                self.drain_steering(ui)
                    .into_iter()
                    .filter(|text| !text.trim().is_empty()),
            );
            if !outcome.steering.is_empty() && parallel.is_empty() {
                // Close the old call/result pair before appending the new user
                // message. Already-prefetched reads keep their actual results.
                self.push(crate::tools::surface::outcome::skipped(&call.id, "This call was not executed: a newer user instruction superseded this pending action. Replan from the latest user message."))?;
                crate::telemetry::tool(
                    self.config,
                    self.hermetic,
                    self.session.id(),
                    &call.name,
                    0.0,
                    tools::ToolStatus::Skipped,
                );
                continue;
            }
            if self.exploration.requested_rewind() && parallel.is_empty() {
                self.publish_skipped(ui, call, &skipped_output("This call was not executed: rewind was requested earlier in this assistant batch. Completed sibling effects and their actual results are preserved; continue after the owner commits or rejects the anchored report."))?;
                continue;
            }
            if self.pending_context_rollover.is_some() && parallel.is_empty() {
                self.publish_skipped(ui, call, &skipped_output("This call was not executed: a new context window was requested earlier in this assistant batch. Continue after the owner commits or rejects that request; previously completed effects and results are preserved."))?;
                continue;
            }
            if parallel.is_empty()
                && let Some(output) =
                    prerequisites.rejection(&self.workspace, self.edit_mode(), &self.ext, call)
            {
                self.publish_skipped(ui, call, &output)?;
                continue;
            }
            let executed = self.dispatch_one(
                turn,
                &mut context,
                &request,
                index,
                &mut batch,
                &mut outcome,
            )?;
            let settled = self.settle_call(
                turn,
                &mut context,
                &request,
                &mut batch,
                executed,
                &mut outcome,
            )?;
            // Results already produced by this call's group are known; water-fill across them.
            let result_cap = crate::tools::model_output_limit(self.context_window());
            let pending = crate::agent::run::dispatch::result_budget::pending_sizes(
                &reply.tool_calls[index + 1..],
                (index + 1..)
                    .map_while(|later| batch.parallel.get(&later).map(|(output, _)| output)),
                result_cap,
            );
            let sync_boundary = !batch.parallel.contains_key(&(index + 1));
            self.publish_call_result(
                turn,
                &mut context,
                step,
                settled,
                &mut budget,
                &pending,
                sync_boundary,
            )?;
        }
        self.verify_batch.end();
        if outcome.committed {
            self.start_background_check(&mut *context.ui);
        }
        if let Some(stream) = round.streamed.take() {
            stream.record_scheduling(&mut self.efficiency_metrics.scheduling);
        }
        round.outcome = outcome;
        Ok(ControlFlow::Continue(()))
    }

    /// Shows, journals and counts one call that was answered without running.
    fn publish_skipped(
        &mut self,
        ui: &mut dyn Ui,
        call: &ToolCall,
        output: &ToolOutput,
    ) -> Result<()> {
        ui.tool_not_run(call, &summarize(call), output);
        self.push(crate::tools::surface::outcome::message(&call.id, output))?;
        crate::telemetry::tool(
            self.config,
            self.hermetic,
            self.session.id(),
            &call.name,
            0.0,
            tools::ToolStatus::Skipped,
        );
        Ok(())
    }

    /// Answers every call an interrupt left without a result. Reads that already finished in a
    /// parallel group keep their actual output; every other call is recorded as not run, with no
    /// effects, so the next turn does not have to re-inspect state it never touched.
    /// `repair_incomplete_tools` stays the backstop for anything still unanswered.
    fn close_interrupted_batch(
        &mut self,
        calls: &[ToolCall],
        start: usize,
        parallel: &mut std::collections::BTreeMap<usize, (ToolOutput, f64)>,
    ) -> Result<()> {
        for (index, call) in calls.iter().enumerate().skip(start) {
            let message = match parallel.remove(&index) {
                Some((output, _)) => {
                    self.step_checks.effects.effects_unknown |=
                        output.execution.effects == tools::surface::outcome::Effects::Unknown;
                    let limit = crate::agent::workflow::efficiency::preview_limit(
                        &self.config.efficiency,
                        self.context_window(),
                        &call.name,
                        output.is_error,
                        false,
                    );
                    let (body, _) = crate::agent::workflow::efficiency::visible_result(
                        &output.text,
                        limit,
                        None,
                    );
                    let mut message = llm::tool_message(&call.id, &body);
                    crate::tools::surface::outcome::annotate(&mut message, &output);
                    message
                }
                None => crate::tools::surface::outcome::skipped(&call.id, INTERRUPTED_BEFORE_START),
            };
            self.push(message)?;
        }
        self.session.sync_tool_boundary()?;
        self.step_checks.interrupted_batch_settled = self.session.repair_incomplete_tools()? == 0;
        Ok(())
    }
}

fn skipped_output(reason: &str) -> ToolOutput {
    ToolOutput::err(reason).with_result_origin(tools::surface::outcome::ResultOrigin::Skipped)
}

/// The result of a call the user interrupted before it started or before its result was used.
/// Every such call is read-only or never ran, so it changed nothing.
const INTERRUPTED_BEFORE_START: &str = "This call was not run to completion: the user interrupted the turn before its result was delivered. It made no changes.";
