use super::*;

fn ev(seq: u64, kind: OperationEventKind) -> OperationEvent {
    OperationEvent {
        sequence: seq,
        operation_id: 7,
        parent_id: None,
        kind,
    }
}

#[test]
fn waiting_view_emits_structured_reason_and_actions() {
    let view = project_view(&[
        ev(
            1,
            OperationEventKind::Started {
                label: "bash".into(),
            },
        ),
        ev(
            2,
            OperationEventKind::Waiting {
                reason: WaitingReason::ApprovalRequired,
                actions: vec![
                    OperationAction::ApproveOnce,
                    OperationAction::Deny,
                    OperationAction::Cancel,
                ],
            },
        ),
    ]);
    assert_eq!(view.state, OperationState::Waiting);
    assert_eq!(view.reason, Some(WaitingReason::ApprovalRequired));
    assert_eq!(
        view.available_actions,
        vec![
            OperationAction::ApproveOnce,
            OperationAction::Deny,
            OperationAction::Cancel,
        ]
    );
}

#[test]
fn settled_operation_ignores_later_events_and_honors_cancellation() {
    let events = vec![
        ev(
            1,
            OperationEventKind::Started {
                label: "edit".into(),
            },
        ),
        ev(2, OperationEventKind::CancelRequested),
        ev(
            3,
            OperationEventKind::Settled {
                phase: Phase::Completed,
                effects: Effects::Known,
                diagnostic: None,
            },
        ),
        ev(
            4,
            OperationEventKind::Progress {
                phase: "late".into(),
                steps: 9,
            },
        ),
    ];
    let view = project_view(&events);
    assert_eq!(view.state, OperationState::Cancelled);
    assert_eq!(view.available_actions, vec![OperationAction::Inspect]);
    assert_eq!(view, project_view(&events));
}

#[test]
fn retryable_failure_exposes_retry_action_from_typed_diagnostic() {
    let view = project_view(&[
        ev(
            1,
            OperationEventKind::Started {
                label: "fetch".into(),
            },
        ),
        ev(
            2,
            OperationEventKind::Settled {
                phase: Phase::Failed,
                effects: Effects::None,
                diagnostic: Some(DiagnosticCode::RateLimited),
            },
        ),
    ]);
    assert_eq!(view.state, OperationState::Failed);
    assert_eq!(
        view.available_actions,
        vec![OperationAction::Retry, OperationAction::Inspect]
    );
}

#[test]
fn settle_events_enforces_single_settlement_cancellation_and_effect_facts() {
    use crate::runtime::execution::{Diagnostic, Execution};
    use crate::runtime::invariants::{cancellation_cannot_succeed, operation_settles_only_once};

    let cases = [
        (
            "plain ok",
            false,
            Phase::Completed,
            Execution::default(),
            OperationState::Completed,
            false,
        ),
        (
            "cancelled overrides ok",
            true,
            Phase::Completed,
            Execution {
                effects: Effects::Known,
                changed_paths: vec!["a.rs".into()],
                ..Default::default()
            },
            OperationState::Cancelled,
            true,
        ),
        (
            "unknown effects recorded",
            false,
            Phase::Incomplete,
            Execution {
                effects: Effects::Unknown,
                diagnostic: Some(Diagnostic::new(DiagnosticCode::RateLimited, "429")),
                ..Default::default()
            },
            OperationState::Failed,
            true,
        ),
    ];

    for (name, cancelled, phase, execution, expected_state, expect_effect_event) in cases {
        let events = settle_events(42, Some(7), "tool", cancelled, phase, &execution);
        operation_settles_only_once(&events).expect(name);
        let settled_phase = match events.last().expect(name).kind {
            OperationEventKind::Settled { phase, .. } => phase,
            ref other => panic!("{name}: expected settled, got {other:?}"),
        };
        cancellation_cannot_succeed(cancelled, settled_phase).expect(name);
        let has_effect = events
            .iter()
            .any(|event| matches!(event.kind, OperationEventKind::EffectRecorded { .. }));
        assert_eq!(has_effect, expect_effect_event, "{name}");
        assert_eq!(project_view(&events).state, expected_state, "{name}");
    }
}
