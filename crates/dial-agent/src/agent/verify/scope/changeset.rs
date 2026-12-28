//! Proof-carrying changesets: structured turn result grouping changed files by intent,
//! attaching check proof (passed, regression, pre-existing failure, stale, not run), and
//! recording repo contract rules that governed the turn.

use crate::agent::safety::contract;
use crate::agent::verify::evidence::{Ledger, Revision};
use crate::agent::verify::verification::{CheckStatus, FocusedCheck};
use crate::config::types::RepoContractConfig;
use crate::storage::checkpoint::ReviewFile;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProofState {
    Passed,
    Regression,
    PreExistingFailure,
    NewFailure,
    Stale,
    NotRun,
    /// Attempted, but no verdict: timed out, cancelled, denied, unavailable or unverifiable.
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangesetFile {
    pub path: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub writers: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overlap: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub later_turns: Vec<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub contract_rules: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangesetGroup {
    pub id: String,
    pub label: String,
    pub intent: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub contract_rules: Vec<String>,
    pub files: Vec<ChangesetFile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangesetCheck {
    pub name: String,
    pub command: String,
    pub status: String,
    pub proof_state: ProofState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline_status: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub required_by_contract: Vec<String>,
    pub ran: bool,
    pub current: bool,
    /// An earlier pass whose inputs were unchanged stood in for running it again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reused: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangesetSummary {
    pub files_changed: usize,
    pub checks_passed: usize,
    pub checks_failed: usize,
    pub regressions: usize,
    pub pre_existing_failures: usize,
    pub checks_stale: usize,
    pub checks_not_run: usize,
    #[serde(default)]
    pub checks_unknown: usize,
    /// How many of `checks_passed` were reused rather than run again.
    #[serde(default)]
    pub checks_reused: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangesetContract {
    pub active: bool,
    pub block_regressions: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub triggered_rules: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing_required_checks: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnChangeset {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkpoint_turn: Option<u64>,
    pub outcome: String,
    pub groups: Vec<ChangesetGroup>,
    pub checks: Vec<ChangesetCheck>,
    pub summary: ChangesetSummary,
    pub contract: ChangesetContract,
    pub uncheckpointed_shell_commands: u64,
    pub uncheckpointed_extension_calls: u64,
}

pub(in crate::agent) struct BuildChangesetInput<'a> {
    pub checkpoint_turn: Option<u64>,
    pub outcome: &'a str,
    pub changed_files: &'a [String],
    pub review_files: &'a [ReviewFile],
    pub contract: &'a RepoContractConfig,
    pub contract_required: &'a [(FocusedCheck, Vec<String>)],
    pub focused_checks: &'a [FocusedCheck],
    pub evidence: &'a Ledger,
    pub revision: Revision,
    pub shell_checks: &'a [(&'a str, bool, bool)],
    /// Commands whose latest result is a reused pass.
    pub reused_commands: &'a [&'a str],
    pub uncheckpointed_shell_commands: u64,
    pub uncheckpointed_extension_calls: u64,
}

fn intent_bucket(
    path: &str,
    writers: &[String],
    contract_rules: &[String],
) -> (String, String, String) {
    if let Some(rule) = contract_rules.first() {
        return (
            format!("contract:{rule}"),
            format!("Contract: {rule}"),
            "contract".to_owned(),
        );
    }
    if let Some(worker) = writers.iter().find(|w| w.as_str() != "main") {
        let label = if worker == "shell" {
            "Shell changes".to_owned()
        } else {
            format!("Worker: {worker}")
        };
        return (format!("writer:{worker}"), label, "worker".to_owned());
    }
    let norm = contract::normalize_rel_path(path);
    let lower = norm.to_ascii_lowercase();
    if lower.starts_with("tests/")
        || lower.contains("/tests/")
        || lower.ends_with("/tests.rs")
        || lower.ends_with("_test.rs")
        || lower.contains(".test.")
        || lower.contains(".spec.")
    {
        return (
            "intent:tests".to_owned(),
            "Tests".to_owned(),
            "tests".to_owned(),
        );
    }
    if lower.starts_with("docs/")
        || lower.ends_with(".md")
        || lower.starts_with("changelog")
        || lower.starts_with("readme")
    {
        return (
            "intent:docs".to_owned(),
            "Documentation".to_owned(),
            "docs".to_owned(),
        );
    }
    if lower.starts_with(".dial/")
        || lower.ends_with(".toml")
        || lower.ends_with(".json")
        || lower.ends_with(".yaml")
        || lower.ends_with(".yml")
        || lower == "makefile"
    {
        return (
            "intent:config".to_owned(),
            "Configuration".to_owned(),
            "config".to_owned(),
        );
    }
    let parts: Vec<&str> = norm.split('/').collect();
    if parts.len() >= 3 && matches!(parts[0], "crates" | "packages" | "apps" | "src") {
        let scope = format!("{}/{}", parts[0], parts[1]);
        return (format!("scope:{scope}"), scope, "code".to_owned());
    }
    if parts.len() >= 2 {
        return (
            format!("scope:{}", parts[0]),
            parts[0].to_owned(),
            "code".to_owned(),
        );
    }
    (
        "intent:workspace".to_owned(),
        "Workspace files".to_owned(),
        "code".to_owned(),
    )
}

fn status_label(status: CheckStatus) -> &'static str {
    match status {
        CheckStatus::Passed => "passed",
        CheckStatus::CodeFailed => "failed",
        CheckStatus::FailedUnknownCause => "failed",
        CheckStatus::EnvironmentUnavailable => "environment_unavailable",
        CheckStatus::PermissionDenied => "permission_denied",
        CheckStatus::Cancelled => "cancelled",
        CheckStatus::TimedOut => "timed_out",
        CheckStatus::Unverified => "unverified",
    }
}

fn classify_check(
    command: &str,
    evidence: &Ledger,
    revision: Revision,
) -> (String, ProofState, Option<String>, bool, bool) {
    let baseline = evidence.baseline_status(command);
    let baseline_str = baseline.map(|s| status_label(s).to_owned());
    let current_status = evidence.current_status(command, revision);
    let latest = evidence.latest_status(command);
    match current_status {
        "passed" => (
            "passed".to_owned(),
            ProofState::Passed,
            baseline_str,
            true,
            true,
        ),
        "stale" => (
            "stale".to_owned(),
            ProofState::Stale,
            baseline_str,
            latest.is_some(),
            false,
        ),
        "not_observed" | "missing" => (
            "not_run".to_owned(),
            ProofState::NotRun,
            baseline_str,
            false,
            false,
        ),
        other if !matches!(other, "code_failed" | "failed_unknown_cause") => (
            other.to_owned(),
            ProofState::Unknown,
            baseline_str,
            true,
            true,
        ),
        other => {
            let proof = if baseline == Some(CheckStatus::Passed) {
                ProofState::Regression
            } else if evidence.unchanged_unrelated_failure(command)
                || baseline == Some(CheckStatus::CodeFailed)
            {
                ProofState::PreExistingFailure
            } else {
                ProofState::NewFailure
            };
            (other.to_owned(), proof, baseline_str, true, true)
        }
    }
}

pub(in crate::agent) fn build_turn_changeset(input: BuildChangesetInput<'_>) -> TurnChangeset {
    let review_by_path: BTreeMap<&str, &ReviewFile> = input
        .review_files
        .iter()
        .map(|rf| (rf.path.as_str(), rf))
        .collect();
    let mut all_paths: BTreeSet<String> = BTreeSet::new();
    for p in input.changed_files {
        all_paths.insert(p.clone());
    }
    for rf in input.review_files {
        all_paths.insert(rf.path.clone());
    }

    let mut group_order: Vec<String> = Vec::new();
    let mut groups_map: BTreeMap<String, ChangesetGroup> = BTreeMap::new();
    let mut triggered_rules: BTreeSet<String> = BTreeSet::new();

    for path in &all_paths {
        let rf = review_by_path.get(path.as_str()).copied();
        let writers = rf.map(|f| f.writers.clone()).unwrap_or_default();
        let overlap = rf.and_then(|f| f.overlap());
        let later_turns = rf.map(|f| f.later_turns.clone()).unwrap_or_default();
        let rules = contract::matching_rule_names(input.contract, path);
        for r in &rules {
            triggered_rules.insert(r.clone());
        }
        let (group_id, label, intent) = intent_bucket(path, &writers, &rules);
        let group = groups_map.entry(group_id.clone()).or_insert_with(|| {
            group_order.push(group_id.clone());
            ChangesetGroup {
                id: group_id,
                label,
                intent,
                contract_rules: Vec::new(),
                files: Vec::new(),
            }
        });
        for r in &rules {
            if !group.contract_rules.contains(r) {
                group.contract_rules.push(r.clone());
            }
        }
        group.files.push(ChangesetFile {
            path: path.clone(),
            writers,
            overlap,
            later_turns,
            contract_rules: rules,
        });
    }
    let groups: Vec<ChangesetGroup> = group_order
        .into_iter()
        .filter_map(|id| groups_map.remove(&id))
        .collect();

    // Collect checks by command string, keeping display name and contract rule attribution.
    let mut check_order: Vec<String> = Vec::new();
    let mut check_meta: BTreeMap<String, (String, Vec<String>)> = BTreeMap::new();
    let mut register = |name: &str, command: &str, req_rules: &[String]| {
        let entry = check_meta.entry(command.to_owned()).or_insert_with(|| {
            check_order.push(command.to_owned());
            (name.to_owned(), Vec::new())
        });
        for r in req_rules {
            if !entry.1.contains(r) {
                entry.1.push(r.clone());
            }
        }
    };
    for (check, rules) in input.contract_required {
        register(&check.name, &check.command, rules);
    }
    for check in input.focused_checks {
        register(&check.name, &check.command, &[]);
    }
    for cmd in input.evidence.observed_commands() {
        register(&cmd, &cmd, &[]);
    }

    let mut checks: Vec<ChangesetCheck> = Vec::new();
    for command in check_order {
        let Some((name, required_by_contract)) = check_meta.remove(&command) else {
            continue;
        };
        let (status, proof_state, baseline_status, ran, current) =
            classify_check(&command, input.evidence, input.revision);
        let reused =
            proof_state == ProofState::Passed && input.reused_commands.contains(&command.as_str());
        checks.push(ChangesetCheck {
            reused,
            name,
            command,
            status,
            proof_state,
            baseline_status,
            required_by_contract,
            ran,
            current,
        });
    }
    for (cmd, passed, current) in input.shell_checks {
        if checks.iter().any(|c| c.command == *cmd) {
            continue;
        }
        let (status, proof_state) = if !*current {
            ("stale".to_owned(), ProofState::Stale)
        } else if *passed {
            ("passed".to_owned(), ProofState::Passed)
        } else {
            ("failed".to_owned(), ProofState::NewFailure)
        };
        checks.push(ChangesetCheck {
            name: (*cmd).to_owned(),
            command: (*cmd).to_owned(),
            status,
            proof_state,
            baseline_status: None,
            required_by_contract: Vec::new(),
            ran: true,
            current: *current,
            reused: false,
        });
    }

    let mut summary = ChangesetSummary {
        files_changed: all_paths.len(),
        ..ChangesetSummary::default()
    };
    let mut missing_required_checks = Vec::new();
    for c in &checks {
        match c.proof_state {
            ProofState::Passed => {
                summary.checks_passed += 1;
                summary.checks_reused += usize::from(c.reused);
            }
            ProofState::Regression => {
                summary.checks_failed += 1;
                summary.regressions += 1;
            }
            ProofState::PreExistingFailure => {
                summary.checks_failed += 1;
                summary.pre_existing_failures += 1;
            }
            ProofState::NewFailure => summary.checks_failed += 1,
            ProofState::Stale => summary.checks_stale += 1,
            ProofState::NotRun => summary.checks_not_run += 1,
            ProofState::Unknown => summary.checks_unknown += 1,
        }
        if !c.required_by_contract.is_empty() && c.proof_state != ProofState::Passed {
            missing_required_checks.push(c.name.clone());
        }
    }

    TurnChangeset {
        checkpoint_turn: input.checkpoint_turn,
        outcome: input.outcome.to_owned(),
        groups,
        checks,
        summary,
        contract: ChangesetContract {
            active: input.contract.is_active(),
            block_regressions: input.contract.block_regressions,
            triggered_rules: triggered_rules.into_iter().collect(),
            missing_required_checks,
        },
        uncheckpointed_shell_commands: input.uncheckpointed_shell_commands,
        uncheckpointed_extension_calls: input.uncheckpointed_extension_calls,
    }
}

#[cfg(test)]
mod tests;
