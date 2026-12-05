//! Deterministic evaluation of `[contract]` repository rules: path-scoped approval overrides
//! (`deny` > `ask` > `allow`) and required verification checks.

use crate::config::types::{ContractApproval, ContractRule, RepoContractConfig};
use crate::llm::ToolCall;
use std::collections::BTreeMap;

/// Normalize a project-relative path for cross-platform glob matching.
pub fn normalize_rel_path(path: &str) -> String {
    let replaced = path.replace('\\', "/");
    replaced.trim_start_matches("./").to_owned()
}

fn compile_rule_globs(patterns: &[String]) -> Option<globset::GlobSet> {
    let mut builder = globset::GlobSetBuilder::new();
    for raw in patterns {
        let anchored = normalize_rel_path(raw.trim());
        if anchored.is_empty() {
            continue;
        }
        let pattern = if anchored.contains('/') {
            anchored
        } else {
            format!("**/{anchored}")
        };
        let glob = globset::GlobBuilder::new(&pattern)
            .literal_separator(true)
            .case_insensitive(cfg!(target_os = "macos"))
            .build()
            .ok()?;
        builder.add(glob);
    }
    builder.build().ok()
}

/// Whether `rule` matches any of the given project-relative `paths`.
pub fn rule_matches_paths(rule: &ContractRule, paths: &[String]) -> bool {
    if paths.is_empty() || rule.paths.is_empty() {
        return false;
    }
    let Some(set) = compile_rule_globs(&rule.paths) else {
        return false;
    };
    paths
        .iter()
        .map(|p| normalize_rel_path(p))
        .any(|p| set.is_match(&p))
}

/// All contract rules matching at least one path in `paths`, in config declaration order.
pub fn matching_rules<'a>(
    contract: &'a RepoContractConfig,
    paths: &[String],
) -> Vec<&'a ContractRule> {
    if !contract.is_active() || paths.is_empty() {
        return Vec::new();
    }
    contract
        .rules
        .iter()
        .filter(|rule| rule_matches_paths(rule, paths))
        .collect()
}

/// Names of contract rules matching a single project-relative path.
pub fn matching_rule_names(contract: &RepoContractConfig, path: &str) -> Vec<String> {
    let paths = [path.to_owned()];
    matching_rules(contract, &paths)
        .into_iter()
        .map(|r| r.name.clone())
        .collect()
}

/// Effective approval policy across all matching contract rules, with precedence
/// `Deny > Ask > Allow`, paired with the names of rules that imposed that decision.
pub fn effective_approval(
    contract: &RepoContractConfig,
    paths: &[String],
) -> Option<(ContractApproval, Vec<String>)> {
    let matched = matching_rules(contract, paths);
    if matched.is_empty() {
        return None;
    }
    for target in [
        ContractApproval::Deny,
        ContractApproval::Ask,
        ContractApproval::Allow,
    ] {
        let names: Vec<String> = matched
            .iter()
            .filter(|r| r.approval == Some(target))
            .map(|r| r.name.clone())
            .collect();
        if !names.is_empty() {
            return Some((target, names));
        }
    }
    None
}

/// Required checks triggered by any file in `paths`, preserving check names and the
/// contract rule names that require each check.
pub fn required_checks_for_paths(
    contract: &RepoContractConfig,
    paths: &[String],
) -> Vec<(String, Vec<String>)> {
    let matched = matching_rules(contract, paths);
    if matched.is_empty() {
        return Vec::new();
    }
    let mut order: Vec<String> = Vec::new();
    let mut by_check: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for rule in matched {
        for check in &rule.required_checks {
            let trimmed = check.trim();
            if trimmed.is_empty() {
                continue;
            }
            let entry = by_check.entry(trimmed.to_owned()).or_insert_with(|| {
                order.push(trimmed.to_owned());
                Vec::new()
            });
            if !entry.contains(&rule.name) {
                entry.push(rule.name.clone());
            }
        }
    }
    order
        .into_iter()
        .filter_map(|check| by_check.remove(&check).map(|rules| (check, rules)))
        .collect()
}

/// True when `call` is a file-mutating tool subject to path-scoped contract approval rules.
pub fn is_mutating_path_call(call: &ToolCall) -> bool {
    match call.name.as_str() {
        "write" | "edit" | "ast_edit" | "revert_edit" => true,
        "notebook" => call.arguments["action"].as_str() != Some("read"),
        _ => false,
    }
}

#[cfg(test)]
mod tests;
