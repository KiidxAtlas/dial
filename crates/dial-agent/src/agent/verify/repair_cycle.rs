//! Repair-cycle modules grouped off the top level of `agent::verify`: failed-run tracking,
//! repro-first gating, repair attempts, repair evidence, and edit revert handling.

pub(in crate::agent) mod failed_runs;
pub(in crate::agent) mod repair;
pub(crate) mod repair_evidence;
pub(in crate::agent) mod repro_first;
pub(in crate::agent) mod revert_edit;
