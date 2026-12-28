use super::*;

#[test]
fn overlay_store_transitions_between_hidden_acting_and_tutor_modes() {
    let store = OverlayStore::default();
    assert!(!store.current().is_visible());

    let tutor = OverlayState::tutor_point(
        420,
        260,
        "Click Export PDF".into(),
        Some(OverlayRect {
            x: 380,
            y: 244,
            width: 120,
            height: 32,
        }),
    );
    let saved = store.set_state(tutor.clone());
    assert!(saved.is_visible());
    assert_eq!(saved.mode, OverlayMode::TutorPointing);
    assert_eq!(saved.cursor, Some((420, 260)));
    assert_eq!(store.current(), tutor);

    let hidden = store.set_state(OverlayState::hidden());
    assert!(!hidden.is_visible());
    assert_eq!(store.current().mode, OverlayMode::Hidden);
}

#[test]
fn overlay_state_serializes_matching_system1_schema() {
    let state = OverlayState {
        mode: OverlayMode::PausedForRisk,
        status_text: Some("Confirm: Send Email".into()),
        target_bounds: Some(OverlayRect {
            x: 10,
            y: 20,
            width: 100,
            height: 40,
        }),
        target_label: Some("Send Email".into()),
        cursor: Some((60, 40)),
        clicking: false,
        can_interrupt: true,
        pending_risk_step_id: Some(3),
    };
    let json = serde_json::to_value(&state).expect("serialize overlay state");
    assert_eq!(json["mode"], "paused_for_risk");
    assert_eq!(json["statusText"], "Confirm: Send Email");
    assert_eq!(json["targetBounds"]["width"], 100);
    assert_eq!(json["pendingRiskStepId"], 3);
}
