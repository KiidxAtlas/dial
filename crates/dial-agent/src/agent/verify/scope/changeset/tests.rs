use super::*;
use crate::agent::verify::evidence::Ledger;
use crate::agent::verify::verification::{CheckStatus, FocusedCheck};
use crate::config::types::{ContractApproval, ContractRule, RepoContractConfig};

#[test]
fn groups_files_by_contract_and_intent_and_classifies_proof_states() {
    let contract = RepoContractConfig {
        block_regressions: true,
        rules: vec![ContractRule {
            name: "auth-guard".into(),
            paths: vec!["auth/**".into()],
            approval: Some(ContractApproval::Ask),
            required_checks: vec!["auth-test".into()],
        }],
    };
    let mut ledger = Ledger::default();
    // Baseline: auth-test passed, legacy-lint already failed.
    ledger.observe_with_fix_revision(
        "cargo test auth",
        "check:1",
        CheckStatus::Passed,
        [0, 0, 0],
        true,
        [0, 0, 0],
    );
    ledger.observe_with_fix_revision(
        "cargo clippy legacy",
        "check:2",
        CheckStatus::CodeFailed,
        [0, 0, 0],
        false,
        [0, 0, 0],
    );
    ledger.capture_baseline();
    // After edit (rev [1, 0, 0]): auth-test regressed, legacy-lint pre-existing failure.
    ledger.observe_with_fix_revision(
        "cargo test auth",
        "check:3",
        CheckStatus::CodeFailed,
        [1, 0, 0],
        true,
        [1, 0, 0],
    );
    ledger.observe_with_fix_revision(
        "cargo clippy legacy",
        "check:4",
        CheckStatus::CodeFailed,
        [1, 0, 0],
        false,
        [1, 0, 0],
    );

    let auth_check = FocusedCheck {
        name: "auth-test".into(),
        command: "cargo test auth".into(),
        timeout_secs: 60,
    };
    let unrun_check = FocusedCheck {
        name: "fmt".into(),
        command: "cargo fmt --check".into(),
        timeout_secs: 60,
    };
    let changed = vec![
        "auth/session.rs".into(),
        "tests/login_test.rs".into(),
        "docs/auth.md".into(),
    ];
    let cs = build_turn_changeset(BuildChangesetInput {
        checkpoint_turn: Some(4),
        outcome: "completed",
        changed_files: &changed,
        review_files: &[],
        contract: &contract,
        contract_required: &[(auth_check.clone(), vec!["auth-guard".into()])],
        focused_checks: &[auth_check, unrun_check],
        evidence: &ledger,
        revision: [1, 0, 0],
        shell_checks: &[],
        reused_commands: &[],
        uncheckpointed_shell_commands: 0,
        uncheckpointed_extension_calls: 0,
    });

    assert_eq!(cs.summary.files_changed, 3);
    assert_eq!(cs.summary.regressions, 1);
    assert_eq!(cs.summary.pre_existing_failures, 1);
    assert_eq!(cs.summary.checks_not_run, 1);
    assert_eq!(cs.contract.triggered_rules, vec!["auth-guard".to_string()]);
    assert_eq!(
        cs.contract.missing_required_checks,
        vec!["auth-test".to_string()]
    );
    assert!(cs.groups.iter().any(|g| g.id == "contract:auth-guard"));
    assert!(cs.groups.iter().any(|g| g.id == "intent:tests"));
    assert!(cs.groups.iter().any(|g| g.id == "intent:docs"));
}

/// A check that reached no verdict is neither a pass nor a failure, even after a passing baseline.
#[test]
fn checks_without_a_verdict_are_unknown_and_reused_passes_are_counted() {
    let mut ledger = Ledger::default();
    for command in ["slow", "denied", "cancelled", "offline", "masked", "unit"] {
        let passed = CheckStatus::Passed;
        ledger.observe_with_fix_revision(command, "check:1", passed, [0; 3], true, [0; 3]);
    }
    ledger.capture_baseline();
    for (command, status) in [
        ("slow", CheckStatus::TimedOut),
        ("denied", CheckStatus::PermissionDenied),
        ("cancelled", CheckStatus::Cancelled),
        ("offline", CheckStatus::EnvironmentUnavailable),
        ("masked", CheckStatus::Unverified),
        ("broken", CheckStatus::FailedUnknownCause),
    ] {
        ledger.observe_with_fix_revision(command, "check:2", status, [0; 3], true, [0; 3]);
    }
    let cs = build_turn_changeset(BuildChangesetInput {
        checkpoint_turn: None,
        outcome: "completed",
        changed_files: &[],
        review_files: &[],
        contract: &RepoContractConfig::default(),
        contract_required: &[],
        focused_checks: &[],
        evidence: &ledger,
        revision: [0; 3],
        shell_checks: &[],
        // A reused row never upgrades a check that did not pass.
        reused_commands: &["unit", "slow"],
        uncheckpointed_shell_commands: 0,
        uncheckpointed_extension_calls: 0,
    });
    let s = &cs.summary;
    assert_eq!(
        (s.checks_unknown, s.checks_failed, s.regressions),
        (5, 1, 0)
    );
    assert_eq!((s.checks_passed, s.checks_reused), (1, 1));
}
