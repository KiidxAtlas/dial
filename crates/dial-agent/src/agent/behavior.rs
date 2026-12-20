//! How the agent works: observed session behavior, tool recovery and observation pacing.
//!
//! Each intervention keeps its own window and delivery point. Advice cannot grant tool
//! permissions or count as evidence for the outcome gate. Observation pacing is advisory-only:
//! it never stops a turn or accepts a delivery candidate.

pub(in crate::agent) mod capability_search;
pub(in crate::agent) mod failure_guidance;
pub(in crate::agent) mod research;
pub(in crate::agent) mod session_review;

impl crate::agent::Agent<'_> {
    /// Shared route predicate, not a budget: outcome and behavior still own their own limits.
    pub(in crate::agent) fn lean_recovery_route(&self) -> bool {
        self.lean_local() || self.local_escalated()
    }
}
