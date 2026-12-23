//! The one agent loop, run by main turns and workers alike. It owns phase order and every decision
//! about a refused, truncated, malformed or empty reply. Each phase owns its request/reply facts,
//! while the canonical turn state and runtime owners remain borrowed for the round.
use super::*;
use crate::agent::run::engine::{Engine, Tick, advance};
use crate::agent::run::reply_triage::{FormFailure, LengthFacts, Truncation, truncation};
use crate::agent::run::turn::progress::Setback;
use crate::agent::run::turn_recovery::StopAction;
use std::ops::ControlFlow;

mod admit;
mod advisor;
mod generate;
mod prepare;
mod recover;
mod reply;

#[cfg(test)]
mod tests;

/// The runtime owners shared by phases; no turn state is copied into this context.
struct StepContext<'step, 'goal> {
    turn: &'step mut TurnState<'goal>,
    backend: &'step mut Backend,
    schemas: &'step mut Vec<Value>,
    ui: &'step mut dyn Ui,
}

type Phase<T> = ControlFlow<crate::agent::run::engine::Tick<TurnReport>, T>;

/// A headroom-checked request. Guidance is still queued until a received reply confirms delivery.
struct PreparedRequest {
    step: u32,
    prep_started: Instant,
    request: Chat,
    selection: crate::adaptive::Selection,
    request_control: Value,
    local_control: Option<Value>,
    request_overhead: crate::agent::window::context_meter::RequestOverhead,
    request_estimate: u64,
    request_context: u64,
    sent_messages: usize,
    lightweight: bool,
    single_call: bool,
    repeat_streak: Option<crate::agent::safety::guard::RepeatedToolCall>,
}

/// Immutable request facts needed for recovery, completion and eventual tool settlement.
struct SentRequest {
    step: u32,
    started: Instant,
    single_call: bool,
    repairing: bool,
    requested_tokens: u32,
    request_estimate: u64,
    request_context: u64,
    sent_messages: usize,
    context_before: Vec<Value>,
    request_tools: Vec<Value>,
    offer: Vec<Value>,
    profile: Option<crate::llm::profiles::ModelProfile>,
    temperature: f64,
    max_tokens: u32,
    seed: Option<u64>,
    warm_request: Option<Chat>,
    repeat_streak: Option<crate::agent::safety::guard::RepeatedToolCall>,
    streamed: Option<crate::agent::run::streaming_dispatch::StreamingDispatch>,
    plain: PlainReply,
}

/// Transport output after cancellation, steering and temporary transport state have settled.
struct Generation {
    result: Result<llm::Reply>,
    rule_deferred: Vec<crate::agent::safety::rules::Hit>,
    sent: SentRequest,
}

/// How a plain reply reads, settled when it is judged and used when it is answered.
#[derive(Default)]
struct PlainReply {
    declared: Option<TurnOutcome>,
    asks_user: bool,
    signals: Option<crate::agent::verify::reply_signals::ReplySignals>,
    /// The text is an earlier checked receipt, not what this request generated.
    reused: bool,
}

/// Why the loop asks for another reply. Nothing from the discarded reply has run.
enum Retry {
    /// Send the same request with this output limit.
    RaiseOutput(u32),
    /// Keep the partial answer and ask for the rest.
    ContinueOutput {
        partial: Option<String>,
        message: String,
    },
    /// Correct a tool call that could not be used as one.
    Form(FormFailure),
    /// Ask for an answer or an action after a reply that held neither.
    NoAnswer {
        reason: &'static str,
        message: String,
    },
}

impl Agent<'_> {
    /// Runs this turn until it reports or its step budget is used up.
    pub(super) fn drive_steps(
        &mut self,
        turn: &mut TurnState<'_>,
        engine: &mut Engine,
        backend: &mut Backend,
        schemas: &mut Vec<Value>,
        ui: &mut dyn Ui,
    ) -> Result<Option<TurnReport>> {
        engine.drive(|engine| self.turn_step(turn, engine, backend, schemas, ui))
    }

    /// One request, its reply, and the tools that reply asked for.
    fn turn_step(
        &mut self,
        turn: &mut TurnState<'_>,
        engine: &mut Engine,
        backend: &mut Backend,
        schemas: &mut Vec<Value>,
        ui: &mut dyn Ui,
    ) -> Result<Tick<TurnReport>> {
        // Apply any pending model switch at the request boundary.
        self.apply_pending_model_switch()?;
        let mut context = StepContext {
            turn,
            backend,
            schemas,
            ui,
        };
        let result = self.step_phases(&mut context, engine);
        // Preparation and post-stream persistence can fail before the normal generation cleanup.
        // Never let one tick's profile or failover hint leak into a subsequent request.
        context.backend.next_request_profile(None);
        context.backend.next_request_failover(None);
        result
    }

    fn step_phases(
        &mut self,
        context: &mut StepContext<'_, '_>,
        engine: &mut Engine,
    ) -> Result<Tick<TurnReport>> {
        let step = advance!(self.begin_step(
            context.turn,
            engine,
            context.backend,
            context.schemas,
            context.ui,
        ));
        let request = advance!(self.prepare_step_request(context, engine, step));
        let generation = advance!(self.generate_step(context, engine, request));
        let (mut reply, mut sent) = advance!(self.recover_generation(context, engine, generation));
        advance!(self.receive_reply(context, engine, &mut reply, &sent));

        // The provider refused the request. Sending it again would repeat the refusal.
        if let Some(reason) = reply.refusal_message() {
            return self.stop_step(context, reason, &sent);
        }

        let facts = LengthFacts {
            requested_tokens: sent.requested_tokens,
            window: self.context_window(),
            prompt_tokens: self.last_prompt_tokens,
            model_max_output: context.backend.stated_output_limit(),
        };
        if let Some(truncation) = truncation(engine, &reply, &facts) {
            let setback = truncation.is_setback(engine).then_some(Setback::Truncation);
            let retry = match truncation {
                Truncation::Raise(limit) => Retry::RaiseOutput(limit),
                Truncation::Continue { partial, message } => {
                    Retry::ContinueOutput { partial, message }
                }
                Truncation::Stop(reason) => return self.stop_step(context, reason, &sent),
            };
            return self.retry_step(context, engine, setback, retry, reply, sent);
        }
        engine.length_recovered(&reply);
        advance!(self.accept_untruncated(context, engine, &reply, &sent));

        // Form failures never reach the tool-result guards, so they are bounded here, whatever the
        // step limit and however a provider alternates between failure formats.
        let callable = offered_names(&crate::llm::tool_offer::callable(&sent.request_tools));
        let failure = FormFailure::of(&reply, &callable);
        let unusable = failure.is_some() || reply::malformed_grouped(&reply, &sent);
        if let Err(reason) = engine.recovery.form(unusable) {
            return self.stop_step(context, reason, &sent);
        }
        advance!(self.repair_reply(context, engine, &reply, &mut sent, unusable));
        if let Some(failure) = failure {
            let setback = Some(Setback::UnusableReply);
            return self.retry_step(context, engine, setback, Retry::Form(failure), reply, sent);
        }

        match advance!(self.judge_reply(context, engine, &mut reply, &mut sent)) {
            StopAction::Accept => {}
            StopAction::Continue { reason, message } => {
                let setback = Some(Setback::NoAnswer);
                let retry = Retry::NoAnswer { reason, message };
                return self.retry_step(context, engine, setback, retry, reply, sent);
            }
            StopAction::Incomplete(reason) => return self.stop_step(context, reason, &sent),
        }

        if reply.tool_calls.is_empty() {
            return self.answer_plain(context, reply, sent);
        }
        let round = advance!(self.admit_tool_round(context, engine, reply, sent));
        self.execute_round(
            context.turn,
            engine,
            context.backend,
            context.schemas,
            context.ui,
            round,
        )
    }

    /// Charges the setback before its recovery has any effect, then asks for another reply.
    fn retry_step(
        &mut self,
        context: &mut StepContext<'_, '_>,
        engine: &mut Engine,
        setback: Option<Setback>,
        retry: Retry,
        reply: llm::Reply,
        sent: SentRequest,
    ) -> Result<Tick<TurnReport>> {
        if let Some(kind) = setback
            && let Some(report) = self.setback(context.turn, engine, kind, sent.step, context.ui)?
        {
            return Ok(Tick::Finished(report));
        }
        self.retry_reply(context, retry, reply, sent)?;
        Ok(Tick::Again)
    }

    /// Ends with incomplete work; completed effects are kept.
    fn stop_step(
        &mut self,
        context: &mut StepContext<'_, '_>,
        reason: String,
        sent: &SentRequest,
    ) -> Result<Tick<TurnReport>> {
        self.stop_turn(context.ui, reason, sent.step + 1)
            .map(Tick::Finished)
    }

    /// Discard a generation that portable guidance must precede and request it again with the
    /// guidance delivered: a fired rule is remembered, file-scoped rules are activated for
    /// `paths`. Bounded by `portable_rules.max_regenerations`; at the limit the turn stops
    /// gracefully, and nothing from the discarded generation ran.
    pub(super) fn regenerate_for_guidance(
        &mut self,
        turn: &mut TurnState<'_>,
        engine: &mut crate::agent::run::engine::Engine,
        step: u32,
        guidance: (
            Option<crate::agent::safety::rules::Hit>,
            Option<std::collections::BTreeSet<String>>,
        ),
        discarded: Option<&str>,
        ui: &mut dyn Ui,
    ) -> Result<crate::agent::run::engine::Tick<TurnReport>> {
        if turn.rule_regenerations >= self.config.portable_rules.max_regenerations {
            return self
                .stop_turn(
                    ui,
                    format!(
                        "Stopped: portable guidance required {} regenerations this turn, its limit; no tools from the discarded generation were executed. Completed work is kept; say \"continue\" to resume, or raise portable_rules.max_regenerations.",
                        turn.rule_regenerations
                    ),
                    step + 1,
                )
                .map(crate::agent::run::engine::Tick::Finished);
        }
        if let Some(report) = self.setback(
            turn,
            engine,
            super::progress::Setback::GuidanceRegeneration,
            step,
            ui,
        )? {
            return Ok(crate::agent::run::engine::Tick::Finished(report));
        }
        turn.rule_regenerations += 1;
        turn.rule_state.set_regenerations(turn.rule_regenerations);
        let (hit, paths) = guidance;
        if let Some(hit) = hit {
            turn.rule_state
                .remember(&hit, "main")
                .map_err(anyhow::Error::msg)?;
            self.announce_rule(&hit, crate::agent::safety::rules::Trigger::Interrupt, ui);
        }
        if let Some(paths) = paths {
            turn.rule_state
                .activate(paths)
                .map_err(anyhow::Error::msg)?;
        }
        if let Some(discarded) = discarded {
            ui.inference_discarded(discarded);
        }
        let mut control = self.session.control_state();
        turn.rule_state.save(&mut control);
        self.session.set_control_state(control)?;
        self.record(
            step,
            "portable_rule_regeneration",
            json!({"count":turn.rule_regenerations}),
        )?;
        turn.budget.give_back();
        Ok(crate::agent::run::engine::Tick::Again)
    }

    /// Journals the stream-rule matches that let an accepted main-agent reply proceed, then asks
    /// judged `question` rules about it. Every rule that fires is announced and its reminder
    /// reaches the next request.
    fn admit_rule_triggers(
        &mut self,
        turn: &mut TurnState<'_>,
        reply: &llm::Reply,
        deferred: Vec<crate::agent::safety::rules::Hit>,
        ui: &mut dyn Ui,
    ) -> Result<()> {
        let mut judged = Vec::new();
        let mut decisions = 0;
        let mut cached = 0;
        let mut unavailable = 0;
        if self.judges_rules() && !self.interrupt.load(Ordering::SeqCst) {
            for candidate in turn.rule_catalog.judged_candidates(
                &turn.rule_root,
                &turn.rule_state,
                "main",
                reply,
            ) {
                match crate::judgment::judge_rule(
                    &self.auth_config,
                    &self.config.user_dir,
                    &candidate.question,
                    &candidate.content,
                    Some(&self.usage_scope),
                    self.interrupt.clone(),
                ) {
                    Ok(judgment) => {
                        if judgment.cached {
                            cached += 1;
                        } else {
                            decisions += 1;
                        }
                        if judgment.choice == crate::judgment::RULE_CHOICES[0] {
                            judged.push(candidate.hit);
                        }
                    }
                    Err(error) => {
                        unavailable += 1;
                        ui.diagnostic(&format!(
                            "Stream rule {} was not judged: {error:#}",
                            candidate.hit.source()
                        ));
                    }
                }
            }
        }
        if decisions + cached + unavailable > 0
            && crate::llm::decision::selected(&self.auth_config)
            && !self.interrupt.load(Ordering::SeqCst)
        {
            let counts = [
                (decisions, "live"),
                (cached, "cached"),
                (unavailable, "unavailable"),
            ]
            .into_iter()
            .filter(|(n, _)| *n > 0)
            .map(|(n, label)| format!("{n} {label}"))
            .collect::<Vec<_>>();
            ui.omni_activity(&format!("Rule checks: {}", counts.join(" · ")));
        }
        self.admit_rule_triggers_judged(turn, deferred, judged, ui)
    }

    fn admit_rule_triggers_judged(
        &mut self,
        turn: &mut TurnState<'_>,
        deferred: Vec<crate::agent::safety::rules::Hit>,
        judged: Vec<crate::agent::safety::rules::Hit>,
        ui: &mut dyn Ui,
    ) -> Result<()> {
        use crate::agent::safety::rules::Trigger;
        if deferred.is_empty() && judged.is_empty() {
            return Ok(());
        }
        let fired = deferred
            .iter()
            .map(|hit| (hit, Trigger::Deferred))
            .chain(judged.iter().map(|hit| (hit, Trigger::Judged)));
        for (hit, trigger) in fired {
            turn.rule_state
                .remember(hit, "main")
                .map_err(anyhow::Error::msg)?;
            self.announce_rule(hit, trigger, ui);
        }
        let mut control = self.session.control_state();
        turn.rule_state.save(&mut control);
        self.session.set_control_state(control)?;
        Ok(())
    }

    /// Whether judged `question` rules are asked: `portable_rules.judge`, where `auto` requires
    /// an explicitly assigned `decision` role.
    fn judges_rules(&self) -> bool {
        use crate::config::types::RuleJudge;
        !self.hermetic
            && match self.config.portable_rules.judge {
                RuleJudge::Off => false,
                RuleJudge::On => true,
                RuleJudge::Auto => self.auth_config.role_selection("decision").is_some(),
            }
    }

    /// Shows that a stream rule fired.
    fn announce_rule(
        &self,
        hit: &crate::agent::safety::rules::Hit,
        trigger: crate::agent::safety::rules::Trigger,
        ui: &mut dyn Ui,
    ) {
        ui.notice(&hit.notice(trigger));
    }

    /// The malformed tool-call form (and optional validation detail) that justifies the turn's
    /// one constrained retry, when `eligible`, the session is not hermetic and the live route
    /// enforces structured output.
    fn constrained_repair_kind(
        &self,
        turn: &TurnState<'_>,
        eligible: bool,
        reply: &crate::llm::Reply,
        offer: &[Value],
        profile: Option<&crate::llm::profiles::ModelProfile>,
        backend: &Backend,
    ) -> Option<(&'static str, Option<String>)> {
        let model = self.auth_config.selection();
        turn.repair.trigger_detail(
            eligible
                && !self.hermetic
                // Asking what the endpoint enforces can probe a local server; skip it when off.
                && self.config.assistance.constrained_repair
                && crate::agent::model::constrained_repair::enabled(
                    &self.config.assistance,
                    self.hermetic,
                    &model.provider,
                    &model.model,
                    profile,
                    backend.endpoint_structured_output(),
                ),
            reply,
            offer,
            &offered_names(offer),
        )
    }

    /// Discards the malformed generation and requests the constrained retry for `kind`. The
    /// retry is an unusable reply for the progress ledger, which may end the turn instead.
    fn request_constrained_repair(
        &mut self,
        turn: &mut TurnState<'_>,
        engine: &mut crate::agent::run::engine::Engine,
        step: u32,
        trigger: (&'static str, Option<String>),
        pending: Pending,
        ui: &mut dyn Ui,
    ) -> Result<crate::agent::run::engine::Tick<TurnReport>> {
        let (kind, reason) = trigger;
        if let Some(report) = self.setback(
            turn,
            engine,
            super::progress::Setback::UnusableReply,
            step,
            ui,
        )? {
            return Ok(crate::agent::run::engine::Tick::Finished(report));
        }
        let model = self.auth_config.selection();
        self.record(step, "constrained_repair", json!({"phase":"requested","trigger":kind,"provider":model.provider,"model":model.model}))?;
        self.request_phase
            .recover("the previous tool call was malformed");
        let failed = turn.pending.get_or_insert(pending);
        failed.kinds.push(kind.into());
        turn.repair.request(reason);
        turn.refund_unusable(ui);
        Ok(crate::agent::run::engine::Tick::Again)
    }
}

/// Tool names in offer order; the turn's names and schemas are built one-to-one.
fn offered_names(schemas: &[Value]) -> Vec<String> {
    schemas
        .iter()
        .filter_map(|schema| schema.pointer("/function/name").and_then(Value::as_str))
        .map(str::to_owned)
        .collect()
}
