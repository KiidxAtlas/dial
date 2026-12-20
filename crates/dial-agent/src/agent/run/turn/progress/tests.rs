use super::*;

#[test]
fn repeated_mutations_without_evidence_cannot_repay_convergence_debt() {
    let mut ledger = ProgressLedger::default();
    for _ in 0..3 {
        assert_eq!(ledger.evidence_round(true, false, 4), Rung::Retry);
        ledger.progressed();
    }
    assert!(matches!(
        ledger.evidence_round(true, false, 4),
        Rung::Stop(_)
    ));
    assert_eq!(ledger.evidence_round(true, true, 4), Rung::Retry);
    assert_eq!(ledger.evidence_round(false, false, 4), Rung::Retry);
    for _ in 0..10 {
        assert_eq!(ledger.evidence_round(true, false, 0), Rung::Retry);
    }
}

#[test]
fn mixed_setbacks_stop_without_a_redirect() {
    let mut ledger = ProgressLedger::default();
    let kinds = [
        Setback::UnusableReply,
        Setback::Truncation,
        Setback::StreamStall,
    ];
    for attempt in 1..STOP_AT {
        assert_eq!(
            ledger.setback(kinds[attempt as usize % kinds.len()]),
            Rung::Retry,
            "attempt {attempt}"
        );
    }
    match ledger.setback(Setback::Overflow) {
        Rung::Stop(message) => {
            assert!(message.contains("16 recovery attempts"), "{message}");
            assert!(message.contains("context overflow ×1"), "{message}");
        }
        rung => panic!("expected a stop, got {rung:?}"),
    }
}

#[test]
fn progress_starts_the_allowance_over() {
    let mut ledger = ProgressLedger::default();
    for _ in 0..STOP_AT - 1 {
        assert_eq!(ledger.setback(Setback::NoAnswer), Rung::Retry);
    }
    ledger.progressed();
    for _ in 1..STOP_AT {
        assert_eq!(ledger.setback(Setback::NoAnswer), Rung::Retry);
    }
    assert!(matches!(ledger.setback(Setback::NoAnswer), Rung::Stop(_)));
}

#[test]
fn failed_batches_and_bookkeeping_cannot_hide_alternating_recovery_debt() {
    use crate::agent::run::engine::RoundProgress;
    let mut ledger = ProgressLedger::default();
    for attempt in 1..=STOP_AT {
        assert_eq!(ledger.tool_round(RoundProgress::Neutral), None);
        let kind = if attempt % 2 == 0 {
            ledger.tool_round(RoundProgress::Stalled).unwrap()
        } else {
            Setback::NoAnswer
        };
        let rung = ledger.setback(kind);
        if attempt == STOP_AT {
            assert!(matches!(rung, Rung::Stop(_)));
        } else {
            assert_eq!(rung, Rung::Retry);
        }
    }
    assert_eq!(ledger.tool_round(RoundProgress::Productive), None);
    let kind = ledger.tool_round(RoundProgress::Stalled).unwrap();
    assert_eq!(ledger.setback(kind), Rung::Retry);
}

#[test]
fn continuation_policy_respects_user_cancellation_and_approvals() {
    assert_eq!(
        continuation_policy(PauseCause::UserCancelled, 3),
        ContinuationPolicy::NeverAutoResume
    );
    assert_eq!(
        continuation_policy(PauseCause::AwaitingApproval, 2),
        ContinuationPolicy::WaitForUser
    );
    assert_eq!(
        continuation_policy(PauseCause::TransientInterruption, 2),
        ContinuationPolicy::AutoRetryWithinBudget
    );
    assert_eq!(
        continuation_policy(PauseCause::TransientInterruption, 0),
        ContinuationPolicy::OfferResume
    );
    assert_eq!(
        continuation_policy(PauseCause::Compaction, 1),
        ContinuationPolicy::OfferResume
    );
    assert_eq!(
        continuation_policy(PauseCause::RecoveryLimit, 1),
        ContinuationPolicy::OfferResume
    );
}
