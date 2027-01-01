//! Parent-turn orchestration: live steering, durable session state and learning policy.
//! Model transport, result recovery and native execution are shared with worker controllers.
//!
//! [`Agent::run_round`] runs the agent loop ([`step`]) over a [`TurnState`], for main turns and workers.
use crate::agent::*;

mod begin;
pub(in crate::agent) mod cost_warn;
mod finalize;
mod policy;
pub(in crate::agent) mod progress;
pub use progress::{ContinuationPolicy, PauseCause, continuation_policy};
mod progress_machine;
mod round;
mod settle;
mod step;
mod transition;

#[cfg(test)]
#[path = "turn/tests/lifecycle_tests.rs"]
mod lifecycle_tests;

/// A reply admitted for tool execution, with the request facts its round still needs.
struct Round {
    step: u32,
    single_call: bool,
    reply: llm::Reply,
    /// Exact history and tools sent, kept for tool-recovery and training capture.
    context_before: Vec<Value>,
    request_tools: Vec<Value>,
    /// Sampling of the sent request, reused if the round rolls over to a new context.
    temperature: f64,
    max_tokens: u32,
    seed: Option<u64>,
    /// Native schemas for individual calls resolved without changing the wire offer.
    deferred_calls: std::collections::HashMap<usize, Value>,
    /// Offered calls refused for arguments another catalog tool declares, by reply position: the
    /// rejected keys and the tools loaded for the next round that accept them.
    argument_routes: std::collections::HashMap<usize, (Vec<String>, Vec<String>)>,
    /// Public route refusals and file-handle expansion failures, keyed by reply position.
    argument_errors:
        std::collections::HashMap<usize, crate::agent::run::public_tools::DecodeRefusal>,
    repeat_streak: Option<crate::agent::safety::guard::RepeatedToolCall>,
    streamed: Option<crate::agent::run::streaming_dispatch::StreamingDispatch>,
    outcome: ToolOutcome,
}

/// What a round's tool calls produced; written by dispatch, consumed by settlement.
#[derive(Default)]
struct ToolOutcome {
    /// An identical repeated call set was answered from earlier results instead of running.
    short_circuited: bool,
    form_kinds: Vec<String>,
    rejected_calls: Vec<Value>,
    execution_failed: bool,
    observed_check_failure: bool,
    /// A call in this batch committed file changes; background checks start once, at batch end.
    committed: bool,
    /// `experimental.outcome_gradient_rounds`: checks observed this round and their failures.
    checked: bool,
    failing_tests: std::collections::BTreeSet<String>,
    unnamed_failures: usize,
    stop: Option<String>,
    succeeded: bool,
    last_tool_failure: Option<String>,
    edit_failed: bool,
    finished: Option<crate::agent::outcome::completion::Finish>,
    steering: Vec<String>,
    portable_batch_intercepted: bool,
}

/// Everything one parent turn carries from one engine tick to the next.
pub(in crate::agent) struct TurnState<'a> {
    user_goal: &'a str,
    search_budget: Option<crate::agent::behavior::research::SearchBudget>,
    harness: crate::config::Harness,
    adapter: Option<PathBuf>,
    cancel: crate::runtime::cancellation::TurnCancellation,
    turn_started: Instant,
    budget: crate::agent::safety::guard::StepBudget,
    iteration: u32,
    names: Vec<String>,
    // Portable rules.
    rule_root: PathBuf,
    rule_catalog: Arc<crate::agent::safety::rules::Catalog>,
    rule_state: crate::agent::safety::rules::State,
    rule_regenerations: u32,
    // Pre-edit assumption checks and post-edit reviews.
    reviewed_paths: std::collections::BTreeSet<String>,
    /// Files whose saved claims need no further check this turn.
    prechecked_paths: std::collections::BTreeSet<String>,
    /// Files for which an edit was already held once for outdated saved claims.
    assumption_refusals: std::collections::BTreeSet<String>,
    // Request sizing, compaction and output recovery.
    pending: Option<Pending>,
    /// Context overflows since the last reply; bounds overflow recovery per request, not per turn.
    overflow_retries: u32,
    /// At most one archive restoration per turn, even if compaction runs again.
    restored_rejected_responses_state: bool,
    compaction_retry: crate::agent::run::engine::CompactionRetry,
    /// A compaction ran since the last reply. If the next request is still over the compaction
    /// threshold, compacting again cannot help, so it is treated as a failed compaction.
    compacted_without_reply: bool,
    /// Previous hop's provider-reported `cached_prompt_tokens`, for per-hop cache-drop telemetry.
    last_cache_read_tokens: Option<u64>,
    /// The user was told once that a configured cost cap cannot trip on an unpriced model.
    unpriced_cap_noted: bool,
    /// Warn-threshold crossing for this turn's spend; a turn starts with its ledger at zero.
    turn_cost_warn: cost_warn::Crossing,
    /// The model was told once that most of the time or cost budget is used.
    wrap_up_noted: bool,
    /// The model was told once before compaction that most of the active context budget is used.
    context_pressure_noted: bool,
    background_compacting: bool,
    /// `--max-time` marks already announced to the model (see `begin::time_left_notice`).
    time_marks: u8,
    /// The current step is the round's last: it must answer, not start tools.
    final_step: bool,
    max_tokens: u32,
    recovering_output: bool,
    repair: crate::agent::model::constrained_repair::Repair,
    stall_continues: u32,
    /// A stalled tool round can enable the time-based Session Behavior redirect.
    review_stalled_round: bool,
    /// Bounded Session Review restarts: per turn on hosted routes, in a row on local ones.
    review_restarts: u8,
    /// Replies stopped for repeating themselves since the last accepted one.
    loops: crate::agent::behavior::loop_stop::LoopLog,
    review_restart_evidence: Option<(
        crate::agent::behavior::session_review::ReasoningNudge,
        String,
        Option<String>,
    )>,
    rejected_edit_previews: u32,
    reasoning_budget: Option<u32>,
    turn_effort: Option<crate::llm::profiles::ReasoningEffort>,
    /// Auto effort is judged lazily, once a request profile can actually consume it. An
    /// unsupported initial backend must not consume this opportunity before a supported fallback.
    pending_thinking: Option<String>,
    // Guidance, coaching and planning.
    todo_recovery: crate::agent::workflow::todo_recovery::TodoRecovery,
    /// The most recent `edit`/`write` this turn failed, so nothing from it landed.
    last_edit_refused: bool,
    /// Calls whose name or arguments `tool_compat` repaired this step, by reply position, so stats can
    /// count repaired calls. Taken when the call's result is recorded.
    repaired_calls: HashSet<String>,
    notices: crate::agent::run::notice_bus::NoticeBus,
    /// "Call rewind" reminders sent this turn while an investigation checkpoint stayed open.
    exploration_reminders: u32,
    coach_turn: modes::advisor::CoachTurn,
    automatic_coach_pending: bool,
    auto_continues: u32,
    wrap_up_next_step: bool,
    // Tool-contract reliability and stall/pace guards.
    measured: Option<Value>,
    reliability: crate::reliability::Stats,
    policy_signature: String,
    stall: crate::agent::safety::guard::StallGuard,
    pace: crate::agent::safety::guard::PaceGuard,
    edit_churn: crate::agent::safety::guard::EditChurnGuard,
    /// Automatic discovery is attempted once per observed gap, never on every failed round.
    capability_gaps: std::collections::BTreeSet<crate::agent::run::tool_exposure::CapabilityGap>,
    /// One catalog-search reminder before an answer that denies a capability.
    capability_search: crate::agent::behavior::capability_search::CapabilitySearch,
    // Completion acceptance.
    completion_candidate: Option<String>,
    /// Answers rejected by a worker's output schema this turn.
    schema_retries: u32,
    /// Single-file receipt held for one verification round, not evidence of a pass.
    deferred_receipt: Option<DeferredReceipt>,
    /// One retry for a mode acknowledgment instead of a result, even across tool rounds.
    mode_ack_retried: bool,
    // Background enrichment and steering.
    enrichment: crate::agent::run::enrichment::Enrichment,
    enrichment_epoch: u64,
    steering_pending: bool,
}

struct DeferredReceipt {
    artifact: crate::agent::verify::inputs::Snapshot,
    shell_runs: usize,
}

impl TurnState<'_> {
    /// A reply answered the last request: its one-shot notes reached the model, and per-request
    /// recovery (overflow retries, the no-reply watchdog, compaction effect) starts over. Until
    /// then a discarded request (fallback, overflow, steering, guidance regeneration) resends them.
    /// `history_len` is the session's message count before the reply is recorded.
    fn reply_received(&mut self, history_len: usize) {
        self.notices.reply_received(history_len);
        self.budget.replied();
        self.overflow_retries = 0;
        self.compacted_without_reply = false;
    }

    /// Before the next request: the previous reply was kept when an assistant message reached
    /// history after it arrived. Kept, its notes are done; discarded, they are queued again ahead
    /// of new ones and the advisory note it carried is retracted so it is not filtered as a repeat.
    /// `Some` confirms a kept reply, even when none of the queued notes needed tracking.
    fn settle_delivered(
        &mut self,
        assistants_since: impl FnOnce(usize) -> usize,
    ) -> Option<Vec<Value>> {
        self.notices.settle_delivered(assistants_since)
    }

    /// Refund the step of an unusable reply. Once the free retries are spent the retry is
    /// charged as a real step, which the user is told so a shrinking budget is not a surprise.
    fn refund_unusable(&mut self, ui: &mut dyn Ui) {
        if !self.budget.refund() {
            ui.diagnostic(
                "Free retries for unusable replies are spent; this retry counts as a step.",
            );
        }
    }

    /// A compaction made room: retry the request and allow compaction again later this turn.
    fn compaction_succeeded(&mut self) {
        self.compaction_retry.reset();
        self.compacted_without_reply = true;
        self.context_pressure_noted = false;
    }
}

impl Agent<'_> {
    /// One user turn's first round with fresh turn state; see [`Agent::run_round`]. Production
    /// turns hold their state across rounds in `turn_inner`; tests drive a single round here.
    #[cfg(test)]
    pub(in crate::agent) fn run_loop(
        &mut self,
        backend: &mut Backend,
        names: &[String],
        schemas: &mut Vec<Value>,
        max_steps: u32,
        user_goal: &str,
        ui: &mut dyn Ui,
    ) -> Result<(TurnReport, u32)> {
        let mut turn = self.begin_turn(backend, names, max_steps, user_goal, ui)?;
        let mut engine = crate::agent::run::engine::Engine::with_guards(self.guards_active());
        if self.modes.launch.unattended {
            engine.set_evidence_stall_limit(self.config.efficiency.evidence_stall_rounds);
        }
        self.run_round(&mut turn, &mut engine, backend, schemas, max_steps, ui)
    }

    /// Resume a turn whose final answer verification or a stop hook rejected, with a step
    /// allowance of its own. The turn keeps its judged effort, portable-rule scope, delivered
    /// advice, reviews and failure history instead of starting over; the caller has already
    /// pushed the feedback that resumes it.
    pub(in crate::agent) fn resume_round(
        &mut self,
        turn: &mut TurnState<'_>,
        engine: &mut crate::agent::run::engine::Engine,
        backend: &mut Backend,
        schemas: &mut Vec<Value>,
        max_steps: u32,
        ui: &mut dyn Ui,
    ) -> Result<(TurnReport, u32)> {
        turn.budget = self.step_budget(max_steps);
        self.transition_turn(
            turn,
            engine,
            transition::Transition::Resumed,
            backend,
            schemas,
        )?;
        self.run_round(turn, engine, backend, schemas, max_steps, ui)
    }

    /// Drive steps until the turn finishes or `max_steps` (the budget already in `turn`) runs
    /// out. Returns the report, whose `steps` count this round's attempts, and the work steps
    /// the round consumed.
    pub(in crate::agent) fn run_round(
        &mut self,
        turn: &mut TurnState<'_>,
        engine: &mut crate::agent::run::engine::Engine,
        backend: &mut Backend,
        schemas: &mut Vec<Value>,
        max_steps: u32,
        ui: &mut dyn Ui,
    ) -> Result<(TurnReport, u32)> {
        // Step indices keep counting across rounds so journal records stay distinct; reports
        // count this round's attempts, which the caller adds to the turn total.
        let first = turn.iteration;
        let result = self.drive_round(turn, engine, backend, schemas, max_steps, ui);
        self.drain_background_check(ui, true);
        let report = result?;
        Ok((
            TurnReport {
                steps: report.steps.saturating_sub(first),
                ..report
            },
            turn.budget.spent(),
        ))
    }

    fn drive_round(
        &mut self,
        turn: &mut TurnState<'_>,
        engine: &mut crate::agent::run::engine::Engine,
        backend: &mut Backend,
        schemas: &mut Vec<Value>,
        max_steps: u32,
        ui: &mut dyn Ui,
    ) -> Result<TurnReport> {
        let driven = self.drive_steps(turn, engine, backend, schemas, ui);
        let driven = match driven {
            Err(error)
                if error
                    .downcast_ref::<crate::agent::run::engine::StalledRefusal>()
                    .is_some() =>
            {
                let reason = match turn.completion_candidate.take() {
                    Some(candidate) => format!("{candidate}\n\n{error}"),
                    None => error.to_string(),
                };
                let mut report = self.stop_turn(ui, reason, turn.iteration)?;
                report.outcome = TurnOutcome::Blocked;
                return Ok(report);
            }
            Err(error)
                if error
                    .downcast_ref::<crate::agent::run::engine::UncertainRefusal>()
                    .is_some() =>
            {
                let reason = engine
                    .pending_refusal()
                    .unwrap_or("An earlier tool ended with uncertain effects.");
                return self.stop_turn(
                    ui,
                    format!("Stopped: {reason} Automatic continuation was refused; completed effects were not rolled back or replayed. Say \"continue\" once the affected state is inspected."),
                    turn.iteration,
                );
            }
            driven => driven?,
        };
        if let Some(report) = driven {
            return Ok(report);
        }

        if self.hermetic {
            bail!("agent exhausted the admitted step budget without a final answer")
        }
        let reason = step_limit_reason(max_steps);
        let written = turn.completion_candidate.take();
        let reason = match written.or_else(|| self.worker_findings()) {
            Some(candidate) => format!("{candidate}\n\n{reason}"),
            None => reason,
        };
        self.stop_turn(ui, reason, turn.iteration)
    }
}

/// Why a round ended at its finite step limit, and how to go on.
fn step_limit_reason(max_steps: u32) -> String {
    format!(
        "Stopped: this turn used its {max_steps}-step limit. The chat and completed work are kept. Say \"continue\" to keep going, or raise harness.max_steps in /settings."
    )
}

impl Agent<'_> {
    /// A round's step allowance. Evaluation runs get no free retries: their budget is what
    /// they measure.
    fn step_budget(&self, max_steps: u32) -> crate::agent::safety::guard::StepBudget {
        crate::agent::safety::guard::StepBudget::new(
            max_steps,
            if self.hermetic {
                0
            } else {
                crate::agent::safety::guard::StepBudget::FREE_RETRIES
            },
        )
    }

    /// Turn-scoped setup, once per user turn: portable rules, thinking effort and reliability
    /// policy. Repair and stop-hook rounds reuse it through [`Agent::resume_round`].
    pub(in crate::agent) fn begin_turn<'g>(
        &mut self,
        backend: &mut Backend,
        names: &[String],
        max_steps: u32,
        user_goal: &'g str,
        ui: &mut dyn Ui,
    ) -> Result<TurnState<'g>> {
        let names = names.to_vec();
        let rule_root = self.workspace.root().to_path_buf();
        let rule_catalog = Arc::new(if !self.hermetic && self.config.portable_rules.enabled {
            self.layout
                .as_ref()
                .map(|layout| {
                    crate::agent::safety::rules::Catalog::discover(
                        layout,
                        &rule_root,
                        &self.config.portable_rules,
                    )
                })
                .unwrap_or_default()
        } else {
            crate::agent::safety::rules::Catalog::default()
        });
        self.context_rule_catalog = Some(rule_catalog.clone());
        for warning in &rule_catalog.warnings {
            ui.notice(warning);
        }
        let mut rule_state =
            crate::agent::safety::rules::State::restore(&self.session.control_state());
        let instruction = self.session.control_state()["current_instruction"]
            .as_str()
            .unwrap_or("")
            .to_owned();
        rule_state.begin(&rule_root, &instruction);
        let rule_regenerations: u32 = rule_state.regenerations();
        rule_state.set_regenerations(0);
        rule_state.clear_callback();
        let mut control = self.session.control_state();
        rule_state.save(&mut control);
        self.session.set_control_state(control)?;
        let reviewed_paths = std::collections::BTreeSet::new();
        let prechecked_paths = std::collections::BTreeSet::new();
        let assumption_refusals = std::collections::BTreeSet::new();
        let mut harness = self.config.effective_harness(&self.version.harness)?;
        if let Some(grant) = &self.grant {
            // Report the assignment's limit, not the operator's `[harness]` pin.
            harness.max_steps = grant.job.max_steps;
        }
        let adapter = self.version.adapter.clone();
        let max_tokens = backend.output_budget(harness.max_tokens);
        self.report_retained_fallback(ui);
        let cancel = self.cancellation.turn(self.interrupt.clone());
        self.last_auto_thinking = None;
        let pending_thinking = (self.config.thinking_auto
            && !self.hermetic
            && self.external_thinking_instruction().is_none())
        .then_some(instruction);
        // Reuse the same base-model eligibility and saved record as the prompt and seed.
        let measured = self.take_turn_record();
        let reliability: crate::reliability::Stats =
            serde_json::from_value(self.session.control_state()["reliability"]["stats"].clone())
                .unwrap_or_default();
        let turn_started = self.workflow_started;
        if !self.hermetic {
            let mut control = self.session.control_state();
            control["reliability"]["measured"] = json!(measured);
            self.session.set_control_state(control.clone())?;
            ui.request_policy(&control);
        }
        Ok(TurnState {
            user_goal,
            search_budget: crate::agent::behavior::research::SearchBudget::requested(user_goal),
            harness,
            adapter,
            cancel,
            turn_started,
            budget: self.step_budget(max_steps),
            iteration: 0,
            names,
            rule_root,
            rule_catalog,
            rule_state,
            rule_regenerations,
            reviewed_paths,
            prechecked_paths,
            assumption_refusals,
            pending: None,
            overflow_retries: 0,
            restored_rejected_responses_state: false,
            compacted_without_reply: false,
            last_cache_read_tokens: None,
            compaction_retry: crate::agent::run::engine::CompactionRetry::with_floor(
                self.compaction_retry_carry,
            ),
            unpriced_cap_noted: false,
            turn_cost_warn: cost_warn::Crossing::new(true),
            wrap_up_noted: false,
            context_pressure_noted: false,
            background_compacting: false,
            time_marks: 0,
            final_step: false,
            max_tokens,
            recovering_output: false,
            repair: Default::default(),
            stall_continues: 0,
            review_stalled_round: false,
            review_restarts: 0,
            loops: Default::default(),
            review_restart_evidence: None,
            rejected_edit_previews: 0,
            reasoning_budget: None,
            turn_effort: None,
            pending_thinking,
            todo_recovery: Default::default(),
            last_edit_refused: false,
            repaired_calls: HashSet::new(),
            notices: crate::agent::run::notice_bus::NoticeBus::with_advice(self.guards_active()),
            exploration_reminders: 0,
            coach_turn: Default::default(),
            automatic_coach_pending: false,
            auto_continues: 0,
            wrap_up_next_step: false,
            measured,
            reliability,
            policy_signature: String::new(),
            stall: Default::default(),
            pace: Default::default(),
            edit_churn: Default::default(),
            capability_gaps: Default::default(),
            capability_search: Default::default(),
            completion_candidate: None,
            schema_retries: 0,
            deferred_receipt: None,
            mode_ack_retried: false,
            enrichment: Default::default(),
            enrichment_epoch: 0,
            steering_pending: false,
        })
    }

    /// Resolve once per turn. Cache misses keep the default unless live advice is enabled.
    fn resolve_turn_effort(
        &mut self,
        turn: &mut TurnState<'_>,
        profile: Option<&crate::llm::profiles::ModelProfile>,
    ) {
        if self.hermetic
            || self.external_thinking_instruction().is_some()
            || !profile.is_some_and(|profile| !profile.capabilities.reasoning_efforts.is_empty())
        {
            return;
        }
        let Some(instruction) = turn.pending_thinking.take() else {
            return;
        };
        if self.interrupt.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        self.last_auto_thinking = crate::judgment::cached_turn_thinking(
            &self.auth_config,
            &self.config.user_dir,
            &instruction,
        )
        .or_else(|| {
            self.bounded_advice(&instruction, |config, cancel| {
                crate::judgment::judge_turn_thinking(
                    config,
                    &self.config.user_dir,
                    &instruction,
                    Some(&self.usage_scope),
                    cancel,
                )
            })
        });
        turn.turn_effort = self
            .last_auto_thinking
            .as_deref()
            .and_then(crate::judgment::effort_for_choice);
    }
}

/// Refresh round-owned fields without changing the meaning of verification evidence.
pub(in crate::agent) fn settle_reliability(
    state: &mut Value,
    stats: &crate::reliability::Stats,
    measured: &Option<Value>,
    single_call: bool,
    checks: &StepChecks,
) {
    // Results and bounded receipt history are owned by run_checks, not round settlement.
    // Update only round-owned fields so repair reentries cannot erase execution evidence.
    if !state.is_object() {
        *state = json!({});
    }
    state["stats"] = json!(stats);
    state["measured"] = json!(measured);
    state["interface"] = json!(if single_call {
        "compact single call"
    } else {
        "standard"
    });
    state["verification"] = json!(if checks.failed {
        "failed"
    } else if checks.clean() {
        "focused checks passed; review task behavior"
    } else if checks.mutations > 0 {
        "edits need verification"
    } else {
        "no edits this turn"
    });
    state["edit_loop"] = checks.status();
}

/// A fallback or cooldown return is a new provider backend. It must join the turn's usage ledger
/// before its first request, or its requests, tokens and prices bypass accounting.
pub(in crate::agent) fn join_turn_usage(usage: &crate::llm::usage::Scope, backend: &mut Backend) {
    backend.set_usage_scope(Some(usage.clone()));
}

/// A received reply rejected by this owner remains physical usage. The discard is recorded under
/// the purpose that requested it, because a repair tag is restored before the rejection is known.
fn record_rejected_reply(
    usage: &crate::llm::usage::Scope,
    backend: &mut Backend,
    repairing: bool,
) -> Result<()> {
    let purpose = if repairing {
        crate::llm::usage::Purpose::Repair
    } else {
        crate::llm::usage::Purpose::Agent
    };
    let previous = backend.set_usage_scope(Some(usage.for_purpose(purpose)));
    let result = backend.record_discarded_response();
    backend.set_usage_scope(previous);
    result
}

#[cfg(test)]
#[path = "turn/tests/usage_join_tests.rs"]
mod usage_join_tests;

#[cfg(test)]
#[path = "turn/tests/completion_tests.rs"]
mod completion_tests;

#[cfg(test)]
#[path = "turn/tests/reliability_tests.rs"]
mod reliability_tests;

#[cfg(test)]
#[path = "turn/tests/roster_tests.rs"]
mod roster_tests;

#[cfg(test)]
#[path = "turn/tests/thinking_tests.rs"]
mod thinking_tests;

#[cfg(test)]
#[path = "turn/tests/rule_tests.rs"]
mod rule_tests;
