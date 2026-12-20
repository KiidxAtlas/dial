//! What turn state starts over at each transition. One table, so steering, continuation and a
//! rewritten context cannot drift apart as fields are added: `TurnState::reset` destructures every
//! field, and a new field does not compile until it is classified here.
use super::*;

#[cfg(test)]
mod tests;

/// A point at which part of the turn's state stops describing what comes next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Transition {
    /// A new user instruction replaced or redirected the task.
    Steering,
    /// The harness resumed a stalled turn on its own.
    AutomaticContinue,
    /// The user chose how a stalled turn resumes.
    DirectedContinue,
    /// Compaction or a context rollover rewrote what the model can see.
    ContextRewritten,
    /// Verification or a stop hook rejected the final answer; the same instruction resumes with
    /// that feedback in a new round of the same turn.
    Resumed,
}

impl Transition {
    fn continues(self) -> bool {
        matches!(self, Self::AutomaticContinue | Self::DirectedContinue)
    }
}

impl TurnState<'_> {
    /// Reset the turn-state fields `transition` invalidates. Fields the agent must recompute
    /// (offered tools, portable-rule scope, output budget) are refreshed by
    /// [`Agent::transition_turn`].
    pub(super) fn reset(&mut self, transition: Transition) {
        let steering = transition == Transition::Steering;
        let resumed = transition == Transition::Resumed;
        let continues = transition.continues();
        let rewritten = transition == Transition::ContextRewritten;
        let TurnState {
            // Turn identity and turn-wide bounds: kept across every transition. The portable-rule
            // regeneration bound stays turn-wide so steering cannot reopen it; each resumed round
            // receives its own step budget from `Agent::resume_round`.
            user_goal: _,
            harness: _,
            adapter: _,
            cancel: _,
            turn_started: _,
            budget: _,
            iteration: _,
            rule_root: _,
            rule_catalog: _,
            rule_regenerations: _,
            restored_rejected_responses_state: _,
            unpriced_cap_noted: _,
            turn_cost_warn: _,
            wrap_up_noted: _,
            context_pressure_noted,
            background_compacting: _,
            time_marks: _,
            turn_effort: _,
            pending_thinking: _,
            measured: _,
            policy_signature: _,
            enrichment: _,
            capability_gaps: _,
            // Recomputed by the agent, which owns the inputs.
            names: _,
            rule_state: _,
            max_tokens: _,
            // Facts about the project, not about the context or the instruction.
            reviewed_paths: _,
            prechecked_paths: _,
            revalidated_paths: _,
            // Nothing from a refused edit landed, whatever the context or instruction now holds.
            last_edit_refused: _,
            // Per-call bookkeeping for stats; consumed when each result is recorded.
            repaired_calls: _,
            // Per-reply recovery owned by `reply_received` and the compaction helpers.
            compacted_without_reply: _,
            last_cache_read_tokens,
            // Consumed by the step that set it.
            steering_pending: _,
            final_step: _,
            // Shell results the model can still see: a rewritten context drops them.
            pace,
            // Everything below describes the instruction being worked on.
            pending,
            overflow_retries,
            compaction_retry,
            recovering_output,
            repair,
            stall_continues,
            rejected_edit_previews,
            reasoning_budget,
            todo_recovery,
            solo_todo_noted,
            notices,
            // Turn-wide: steering or a resumed round cannot reopen the reminder budget.
            exploration_reminders: _,
            mode_ack_retried: _,
            review_stalled_round,
            review_restarts: _,
            review_restart_evidence,
            coach_turn,
            automatic_coach_pending,
            auto_continues,
            wrap_up_next_step,
            reliability,
            stall,
            edit_churn,
            completion_candidate,
            artifact_decision_due,
            deferred_receipt,
            capability_search,
            enrichment_epoch,
        } = self;
        // Every transition starts from a known history: no earlier reply is left to settle.
        notices.reset(steering, steering || resumed);
        if steering {
            // A new instruction is a new task: its advice and reviews start over.
            *enrichment_epoch = enrichment_epoch.wrapping_add(1);
            *solo_todo_noted = false;
            *coach_turn = Default::default();
            *review_stalled_round = false;
            *review_restart_evidence = None;
        }
        if steering || resumed {
            // The rejected or replaced answer's completion attempt and recovery rounds end. A
            // resumed round keeps the advice already delivered and the coach's repair history.
            *completion_candidate = None;
            *artifact_decision_due = false;
            *deferred_receipt = None;
            *capability_search = Default::default();
            *pending = None;
            // Shell command identities remain valid until the context or workspace changes.
            pace.observe_round(&[], true);
            *rejected_edit_previews = 0;
            *recovering_output = false;
            *repair = Default::default();
            *stall_continues = 0;
            *overflow_retries = 0;
            *reasoning_budget = None;
            *wrap_up_next_step = false;
            compaction_retry.reset();
            *automatic_coach_pending = false;
            *auto_continues = 0;
        }
        if steering || resumed || continues {
            *todo_recovery = Default::default();
            *stall = Default::default();
            *edit_churn = Default::default();
            reliability.consecutive_contract_failures = 0;
        }
        if rewritten {
            *pace = Default::default();
            *context_pressure_noted = false;
            *last_cache_read_tokens = None;
        }
    }

    /// Compaction or a rollover rewrote the context: the turn and the engine forget what only
    /// the old context held.
    pub(super) fn context_rewritten(&mut self, engine: &mut crate::agent::run::engine::Engine) {
        self.reset(Transition::ContextRewritten);
        engine.evidence_compacted();
    }

    /// Compaction summarized older messages while possibly retaining a verbatim recent tail:
    /// keep read-reuse and investigation entries whose tool results remain visible in full.
    pub(super) fn context_compacted(
        &mut self,
        engine: &mut crate::agent::run::engine::Engine,
        still_full: impl Fn(&str) -> bool,
    ) {
        self.reset(Transition::ContextRewritten);
        engine.evidence_compacted_retaining(still_full);
    }
}

impl Agent<'_> {
    /// Apply `transition` to the turn and its engine, then refresh what the agent derives from
    /// them: the portable-rule scope and output budget after steering, and the offered tools.
    pub(super) fn transition_turn(
        &mut self,
        turn: &mut TurnState<'_>,
        engine: &mut crate::agent::run::engine::Engine,
        transition: Transition,
        backend: &Backend,
        schemas: &mut Vec<Value>,
    ) -> Result<()> {
        use crate::agent::run::engine::RecoveryTransition;
        if transition == Transition::ContextRewritten {
            self.reset_ephemeral_orientation();
            turn.context_rewritten(engine);
            return Ok(());
        }
        turn.reset(transition);
        match transition {
            Transition::Steering => {
                self.step_checks.repair_brief = None;
                let instruction = self.session.control_state()["current_instruction"]
                    .as_str()
                    .unwrap_or("")
                    .to_owned();
                turn.rule_state.begin(&turn.rule_root, &instruction);
                let mut control = self.session.control_state();
                turn.rule_state.save(&mut control);
                self.session.set_control_state(control)?;
                engine.transition(RecoveryTransition::Steering);
                turn.max_tokens = backend.output_budget(turn.harness.max_tokens);
            }
            Transition::AutomaticContinue => {
                engine.transition(RecoveryTransition::AutomaticContinue);
            }
            Transition::DirectedContinue => {
                // A continuation choice alone is not fresh evidence or a replacement task.
                engine.transition(RecoveryTransition::DirectedContinue);
            }
            Transition::Resumed => {}
            // Returned above: a rewritten context keeps the offered tools.
            Transition::ContextRewritten => return Ok(()),
        }
        turn.names = self.offered();
        *schemas = self.schemas(&turn.names)?;
        Ok(())
    }
}
