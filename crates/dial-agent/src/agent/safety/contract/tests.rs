use super::*;
use crate::config::types::{ContractApproval, ContractRule, RepoContractConfig};

fn sample_contract() -> RepoContractConfig {
    RepoContractConfig {
        block_regressions: true,
        rules: vec![
            ContractRule {
                name: "auth-sensitive".into(),
                paths: vec!["auth/**".into(), "src/auth/**".into()],
                approval: Some(ContractApproval::Ask),
                required_checks: vec!["auth-tests".into(), "cargo test auth".into()],
            },
            ContractRule {
                name: "migrations-lock".into(),
                paths: vec!["migrations/**".into(), "*.sql".into()],
                approval: Some(ContractApproval::Deny),
                required_checks: vec!["migrate-check".into()],
            },
            ContractRule {
                name: "docs-auto".into(),
                paths: vec!["docs/**".into()],
                approval: Some(ContractApproval::Allow),
                required_checks: vec![],
            },
        ],
    }
}

#[test]
fn approval_precedence_prefers_deny_over_ask_over_allow() {
    let contract = sample_contract();
    assert_eq!(
        effective_approval(&contract, &["docs/readme.md".into()]),
        Some((ContractApproval::Allow, vec!["docs-auto".into()]))
    );
    assert_eq!(
        effective_approval(
            &contract,
            &["docs/readme.md".into(), "auth/session.rs".into()]
        ),
        Some((ContractApproval::Ask, vec!["auth-sensitive".into()]))
    );
    assert_eq!(
        effective_approval(
            &contract,
            &["auth/session.rs".into(), "migrations/001.sql".into()]
        ),
        Some((ContractApproval::Deny, vec!["migrations-lock".into()]))
    );
}

#[test]
fn required_checks_collects_and_deduplicates_across_matching_rules() {
    let contract = sample_contract();
    let checks = required_checks_for_paths(
        &contract,
        &["src/auth/token.rs".into(), "migrations/002_init.sql".into()],
    );
    assert_eq!(
        checks,
        vec![
            ("auth-tests".into(), vec!["auth-sensitive".into()]),
            ("cargo test auth".into(), vec!["auth-sensitive".into()]),
            ("migrate-check".into(), vec!["migrations-lock".into()]),
        ]
    );
}

#[test]
fn normalizes_windows_separators_and_leading_dot_slash() {
    let contract = sample_contract();
    assert_eq!(
        matching_rule_names(&contract, r".\auth\login.rs"),
        vec!["auth-sensitive".to_string()]
    );
    assert_eq!(
        matching_rule_names(&contract, "db/schema.sql"),
        vec!["migrations-lock".to_string()]
    );
}
