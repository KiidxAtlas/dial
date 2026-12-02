use super::*;

#[test]
fn planned_recovery_stays_bounded() {
    let mut recovery = Recovery::default();
    recovery.intercept_planned("time limit").unwrap();
    assert!(
        recovery
            .intercept_planned("again")
            .unwrap_err()
            .contains("one recovery attempt")
    );
}

#[test]
fn require_plan_is_opt_in() {
    assert!(!ReasoningGuardConfig::default().require_plan);
}
