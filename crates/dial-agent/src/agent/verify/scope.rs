//! Check scoping modules (changeset, eval checks, inputs, shared runs, targets) grouped off the
//! top level of `agent::verify`.

pub(super) use super::checks;

pub(in crate::agent) mod changeset;
pub(in crate::agent) mod eval_checks;
pub(in crate::agent) mod inputs;
pub(in crate::agent) mod shared_runs;
pub(in crate::agent) mod targets;
