//! Shared invariant-check predicates reused across executor, kernel, storage, and frontend
//! contract test suites (Pillar 15). Zero test-only dependencies so any crate's `#[cfg(test)]`
//! suite can call them directly.

use crate::runtime::Phase;
use crate::runtime::execution::{Effects, ToolStatus};
use crate::runtime::operation::{OperationEvent, OperationEventKind};

/// Cancellation cannot produce a successful completion.
///
/// # Errors
/// Returns an explanation when a cancelled operation reports `Completed` or `Answered`.
pub fn cancellation_cannot_succeed(cancelled: bool, final_phase: Phase) -> Result<(), String> {
    if cancelled && matches!(final_phase, Phase::Completed | Phase::Answered) {
        return Err(format!(
            "cancelled operation reported successful phase {final_phase:?}"
        ));
    }
    Ok(())
}

/// A failed or effect-uncertain operation cannot produce passing evidence.
///
/// # Errors
/// Returns an explanation when a failed/unknown-effect result claims passing evidence.
pub fn failed_cannot_prove(
    status: ToolStatus,
    effects: Effects,
    grants_passing_evidence: bool,
) -> Result<(), String> {
    if grants_passing_evidence && (status.failed() || effects == Effects::Unknown) {
        return Err(format!(
            "operation with status={status:?} effects={effects:?} granted passing evidence"
        ));
    }
    Ok(())
}

/// A mutation cannot occur without appropriate authorization.
///
/// # Errors
/// Returns an explanation when a mutation occurred while unauthorized.
pub fn mutation_requires_authorization(mutated: bool, authorized: bool) -> Result<(), String> {
    if mutated && !authorized {
        return Err("mutation occurred without authorization".into());
    }
    Ok(())
}

/// A stale approval cannot authorize a different operation scope.
///
/// # Errors
/// Returns an explanation when an approval scope does not match the target operation scope.
pub fn stale_approval_rejected(approval_scope: &str, operation_scope: &str) -> Result<(), String> {
    if approval_scope != operation_scope {
        return Err(format!(
            "approval for scope `{approval_scope}` cannot authorize `{operation_scope}`"
        ));
    }
    Ok(())
}

/// An observation cannot silently become an independent proof.
///
/// # Errors
/// Returns an explanation when an observation claims independent proof credit.
pub fn observation_cannot_self_promote(
    is_observation: bool,
    counts_as_proof: bool,
) -> Result<(), String> {
    if is_observation && counts_as_proof {
        return Err("observation silently promoted itself to independent proof".into());
    }
    Ok(())
}

/// Every operation settles at most once, with strictly increasing sequence numbers.
///
/// # Errors
/// Returns an explanation on duplicate settlement or non-monotonic sequence ordering.
pub fn operation_settles_only_once(events: &[OperationEvent]) -> Result<(), String> {
    let mut prev_seq: Option<u64> = None;
    let mut settled_count = 0usize;
    for event in events {
        if let Some(prev) = prev_seq
            && event.sequence <= prev
        {
            return Err(format!(
                "non-monotonic event sequence: {} after {prev}",
                event.sequence
            ));
        }
        prev_seq = Some(event.sequence);
        if matches!(event.kind, OperationEventKind::Settled { .. }) {
            settled_count += 1;
        }
    }
    if settled_count > 1 {
        return Err(format!("operation settled {settled_count} times"));
    }
    Ok(())
}

/// A model cannot grant itself additional capabilities.
///
/// # Errors
/// Returns an explanation when capabilities expand without controller authorization.
pub fn capability_cannot_self_grant<T: PartialEq>(
    before: &T,
    after: &T,
    granted_by_controller: bool,
) -> Result<(), String> {
    if !granted_by_controller && before != after {
        return Err("capabilities changed without controller authorization".into());
    }
    Ok(())
}

/// A superseded result cannot invalidate a newer result.
///
/// # Errors
/// Returns an explanation when an older sequence mutates state owned by a newer sequence.
pub fn superseded_cannot_invalidate_newer(
    incoming_seq: u64,
    current_seq: u64,
    mutates_current: bool,
) -> Result<(), String> {
    if mutates_current && incoming_seq < current_seq {
        return Err(format!(
            "superseded sequence {incoming_seq} mutated current sequence {current_seq}"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
