use super::*;

#[test]
fn policy_log_rows_name_the_deciding_rule_and_the_control_that_changes_it() {
    let row = |reason, scope: Option<&str>| {
        policy_log_row(
            "bash",
            &PolicyExplanation {
                reason,
                rule_scope: scope.map(str::to_owned),
            },
        )
    };
    assert_eq!(
        row(PolicyReason::AllowRule, Some("bash cargo test")),
        "bash: Policy: allowed by a saved permission rule (bash cargo test). To change: remove the rule with /permissions remove <number>."
    );
    assert_eq!(
        row(PolicyReason::AutomaticMode, None),
        "bash: Policy: allowed by automatic approval mode. To change: choose /approval ask or /approval write to be prompted."
    );
    assert!(row(PolicyReason::ReadOnly, None).ends_with("leave read-only mode with /approval."));
}

#[test]
fn policy_history_caps_rows_and_omits_sensitive_scope_text() {
    let mut history = PolicyHistory::default();
    let safe = PolicyExplanation {
        reason: PolicyReason::SafeCall,
        rule_scope: None,
    };
    for tool in 0..=20 {
        history.record(&format!("tool-{tool}"), &safe);
    }
    assert_eq!(history.rows().count(), 20);
    assert!(history.rows().next().unwrap().starts_with("tool-20:"));
    assert!(history.rows().last().unwrap().starts_with("tool-1:"));

    let secret = "placeholder-test-secret-12345";
    history.record(
        "bash",
        &PolicyExplanation {
            reason: PolicyReason::DenyRule,
            rule_scope: Some(format!(
                "bash cargo test\nAuthorization: Bearer {secret}\n{}",
                "🧪".repeat(2048)
            )),
        },
    );
    let row = history.rows().next().unwrap();
    assert!(
        row.contains("denied by an explicit permission rule"),
        "{row}"
    );
    assert!(!row.contains(secret));
    assert!(!row.contains('\n'));
    assert!(row.len() <= 2048 && row.contains("…. To change:"), "{row}");
}
