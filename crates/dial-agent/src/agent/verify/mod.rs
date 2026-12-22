//! Verification and repair: checks, evidence receipts, repair and mutation-cycle guards.

mod gates;
pub(in crate::agent) use gates::{
    auto_escalation, caller_obligations, coach_intervention, reply_signals, verified_examples,
    worker_acceptance,
};
mod repair_cycle;
pub(crate) use repair_cycle::repair_evidence;
pub(in crate::agent) use repair_cycle::{failed_runs, repair, repro_first, revert_edit};
mod review;
use review::verification_receipts;
pub(in crate::agent) use review::{counterfactual, coverage, mutation_cycles, result_review};
mod scope;
pub(in crate::agent) use scope::{changeset, eval_checks, inputs, shared_runs, targets};
pub(in crate::agent) mod checks;
pub(in crate::agent) mod evidence;
pub(in crate::agent) mod obligations;
pub(in crate::agent) mod requirements;
pub(in crate::agent) mod verification;
pub(in crate::agent) mod verify_tool;
pub(in crate::agent) mod visual;
