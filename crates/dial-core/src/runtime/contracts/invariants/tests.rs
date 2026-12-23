use super::*;
use crate::runtime::operation::OperationEvent;

fn settled(seq: u64) -> OperationEvent {
    OperationEvent {
        sequence: seq,
        operation_id: 1,
        parent_id: None,
        kind: OperationEventKind::Settled {
            phase: Phase::Completed,
            effects: Effects::Known,
            diagnostic: None,
        },
    }
}

#[test]
fn all_invariant_checks_accept_valid_and_reject_violating_states() {
    assert!(cancellation_cannot_succeed(false, Phase::Completed).is_ok());
    assert!(cancellation_cannot_succeed(true, Phase::Interrupted).is_ok());
    assert!(cancellation_cannot_succeed(true, Phase::Completed).is_err());
    assert!(cancellation_cannot_succeed(true, Phase::Answered).is_err());

    assert!(failed_cannot_prove(ToolStatus::Ok, Effects::Known, true).is_ok());
    assert!(failed_cannot_prove(ToolStatus::Error, Effects::None, false).is_ok());
    assert!(failed_cannot_prove(ToolStatus::Error, Effects::None, true).is_err());
    assert!(failed_cannot_prove(ToolStatus::Ok, Effects::Unknown, true).is_err());

    assert!(mutation_requires_authorization(false, false).is_ok());
    assert!(mutation_requires_authorization(true, true).is_ok());
    assert!(mutation_requires_authorization(true, false).is_err());

    assert!(stale_approval_rejected("edit:a.rs", "edit:a.rs").is_ok());
    assert!(stale_approval_rejected("edit:a.rs", "edit:b.rs").is_err());

    assert!(observation_cannot_self_promote(true, false).is_ok());
    assert!(observation_cannot_self_promote(false, true).is_ok());
    assert!(observation_cannot_self_promote(true, true).is_err());

    assert!(operation_settles_only_once(&[settled(1)]).is_ok());
    assert!(operation_settles_only_once(&[settled(1), settled(2)]).is_err());
    assert!(operation_settles_only_once(&[settled(2), settled(2)]).is_err());

    assert!(capability_cannot_self_grant(&1u8, &1u8, false).is_ok());
    assert!(capability_cannot_self_grant(&1u8, &2u8, true).is_ok());
    assert!(capability_cannot_self_grant(&1u8, &2u8, false).is_err());

    assert!(superseded_cannot_invalidate_newer(2, 5, false).is_ok());
    assert!(superseded_cannot_invalidate_newer(5, 5, true).is_ok());
    assert!(superseded_cannot_invalidate_newer(2, 5, true).is_err());
}
