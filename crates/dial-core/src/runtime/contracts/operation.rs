//! Ordered local operation lifecycle events and engine-owned frontend projection contract.
//!
//! No distributed event bus: a single local sequence with explicit ownership feeds session state,
//! the evidence ledger, context projection, desktop/terminal views, and metrics/learning.

use crate::runtime::Phase;
use crate::runtime::execution::{DiagnosticCode, Effects, Execution};
pub use dial_protocol::operation::{OperationAction, OperationState, OperationView, WaitingReason};
use serde::{Deserialize, Serialize};

/// Authoritative lifecycle transition kind for one operation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OperationEventKind {
    Started {
        label: String,
    },
    Progress {
        phase: String,
        steps: u32,
    },
    Waiting {
        reason: WaitingReason,
        actions: Vec<OperationAction>,
    },
    EffectRecorded {
        effects: Effects,
        paths: usize,
    },
    Settled {
        phase: Phase,
        effects: Effects,
        diagnostic: Option<DiagnosticCode>,
    },
    CancelRequested,
}

/// One monotonically ordered local event owned by the operation controller.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OperationEvent {
    pub sequence: u64,
    pub operation_id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<u64>,
    pub kind: OperationEventKind,
}

/// Project an ordered event slice into its deterministic [`OperationView`].
///
/// Later events cannot reopen a settled operation; cancellation requests prevent reporting
/// `OperationState::Completed` on settlement.
pub fn project_view(events: &[OperationEvent]) -> OperationView {
    let mut state = OperationState::Running;
    let mut reason = None;
    let mut available_actions = vec![OperationAction::Cancel];
    let mut cancel_requested = false;
    let mut settled = false;

    for event in events {
        if settled {
            continue;
        }
        match &event.kind {
            OperationEventKind::Started { .. } | OperationEventKind::Progress { .. } => {
                state = OperationState::Running;
                reason = None;
                available_actions = vec![OperationAction::Cancel];
            }
            OperationEventKind::Waiting {
                reason: wait_reason,
                actions,
            } => {
                state = OperationState::Waiting;
                reason = Some(*wait_reason);
                available_actions.clone_from(actions);
            }
            OperationEventKind::EffectRecorded { .. } => {}
            OperationEventKind::CancelRequested => {
                cancel_requested = true;
            }
            OperationEventKind::Settled {
                phase, diagnostic, ..
            } => {
                settled = true;
                reason = None;
                if cancel_requested || *diagnostic == Some(DiagnosticCode::Cancelled) {
                    state = OperationState::Cancelled;
                    available_actions = vec![OperationAction::Inspect];
                } else {
                    state = match phase {
                        Phase::Completed | Phase::Answered => OperationState::Completed,
                        Phase::Interrupted => OperationState::Interrupted,
                        Phase::Failed | Phase::Blocked | Phase::NeedsInput | Phase::Incomplete => {
                            OperationState::Failed
                        }
                        Phase::Running => OperationState::Failed,
                    };
                    available_actions = match state {
                        OperationState::Completed => vec![OperationAction::Inspect],
                        _ if diagnostic.is_some_and(DiagnosticCode::is_retryable) => {
                            vec![OperationAction::Retry, OperationAction::Inspect]
                        }
                        _ => vec![OperationAction::Inspect],
                    };
                }
            }
        }
    }

    OperationView {
        state,
        reason,
        available_actions,
    }
}

/// Build the canonical ordered lifecycle sequence for a settled execution.
///
/// Guarantees monotonic sequence numbers, at most one settlement, preserved effect facts, and
/// that cancellation never settles as `Completed` or `Answered`.
pub fn settle_events(
    operation_id: u64,
    parent_id: Option<u64>,
    label: &str,
    cancelled: bool,
    phase: Phase,
    execution: &Execution,
) -> Vec<OperationEvent> {
    let mut seq = 1u64;
    let mut push = |events: &mut Vec<OperationEvent>, kind: OperationEventKind| {
        events.push(OperationEvent {
            sequence: seq,
            operation_id,
            parent_id,
            kind,
        });
        seq += 1;
    };
    let mut events = Vec::with_capacity(4);
    push(
        &mut events,
        OperationEventKind::Started {
            label: label.to_owned(),
        },
    );
    if cancelled {
        push(&mut events, OperationEventKind::CancelRequested);
    }
    if !execution.changed_paths.is_empty() || execution.effects == Effects::Unknown {
        push(
            &mut events,
            OperationEventKind::EffectRecorded {
                effects: execution.effects,
                paths: execution.changed_paths.len(),
            },
        );
    }
    let settled_phase = if cancelled && matches!(phase, Phase::Completed | Phase::Answered) {
        Phase::Interrupted
    } else {
        phase
    };
    push(
        &mut events,
        OperationEventKind::Settled {
            phase: settled_phase,
            effects: execution.effects,
            diagnostic: execution.diagnostic.as_ref().map(|d| d.code),
        },
    );
    events
}

#[cfg(test)]
mod tests;
