//! `[contract]`: executable repository contracts binding path globs to deterministic
//! approval gates, required verification checks, and regression blocks.
use serde::{Deserialize, Serialize};

/// Approval override for mutations targeting paths matched by a [`ContractRule`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContractApproval {
    /// Require interactive operator approval even in `write` or `auto` mode.
    Ask,
    /// Refuse mutations unconditionally, overriding `allow` rules and approval mode.
    Deny,
    /// Permit mutations without prompting in `ask` or `write` mode (never overrides `deny` or `ask`).
    Allow,
}

/// One path-scoped rule in `[contract]`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ContractRule {
    /// Human-readable rule identifier shown in approval prompts, blockers, and changeset proofs.
    pub name: String,
    /// Project-relative glob patterns (`auth/**`, `migrations/**`, `*.sql`).
    pub paths: Vec<String>,
    /// Optional approval policy for edits/writes touching matched paths.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval: Option<ContractApproval>,
    /// Named checks (from `verification.commands`) or commands that must pass on the current
    /// revision whenever a turn modifies a file matching `paths`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub required_checks: Vec<String>,
}

/// `[contract]`: deterministic, repo-level policy enforced by the harness rather than prompt prose.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RepoContractConfig {
    /// Refuse turn completion if any check that passed at baseline (revision 0) is no longer passing.
    pub block_regressions: bool,
    /// Path-scoped approval and verification rules.
    pub rules: Vec<ContractRule>,
}

impl RepoContractConfig {
    /// True when the repository declares any regression gate or path-scoped rule.
    pub fn is_active(&self) -> bool {
        self.block_regressions || !self.rules.is_empty()
    }
}
