//! Escalation, obligation, intervention, signal, example, and worker-acceptance gates grouped off
//! the top level of `agent::verify`.

pub(super) use super::{inputs, verification};

pub(in crate::agent) mod auto_escalation;
pub(in crate::agent) mod caller_obligations;
pub(in crate::agent) mod coach_intervention;
pub(in crate::agent) mod reply_signals;
pub(in crate::agent) mod verified_examples;
pub(in crate::agent) mod worker_acceptance;
