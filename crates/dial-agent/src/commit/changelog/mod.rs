//! Changelog maintenance for staged commits.
//!
//! [`run_changelog_flow`] generates entries for each target with one model call and applies them.

pub(crate) mod detect;
pub(crate) mod generate;
pub(crate) mod parse;

use std::path::Path;

use crate::commit::CommitError;
use crate::commit::backend::CommitBackend;
use crate::config::types::Config;
use detect::detect_targets;
use parse::{apply_to_content, parse_unreleased};

/// Changelog entries proposed for one changelog file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ChangelogTargetProposal {
    pub(crate) path: String,
    /// Category name → entry lines.
    pub(crate) entries: Vec<(String, Vec<String>)>,
}

/// Inputs of the changelog step.
pub(crate) struct ChangelogFlowArgs<'a> {
    pub cwd: &'a Path,
    pub config: &'a Config,
    pub backend: &'a dyn CommitBackend,
    pub staged_files: &'a [String],
    pub dry_run: bool,
}

/// Files the flow wrote, relative to `cwd`, so the caller can stage them into the same commit.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ChangelogOutcome {
    pub changed_files: Vec<String>,
}

/// Result of applying changelog proposals to disk.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ApplyOutcome {
    pub changed: Vec<String>,
    pub warnings: Vec<String>,
}

/// Read the Unreleased section of the changelog at `path` (relative to `cwd`) as `(section, items)` pairs.
/// `None` when the file is missing or has no Unreleased section.
pub(crate) fn read_unreleased(cwd: &Path, path: &str) -> Option<Vec<(String, Vec<String>)>> {
    let content = std::fs::read_to_string(cwd.join(path)).ok()?;
    parse_unreleased(&content).map(|unreleased| unreleased.sections)
}

/// Apply proposals to their changelog files. Unchanged files are not reported. Dry-run writes nothing.
pub(crate) fn apply_changelog_proposals(
    cwd: &Path,
    proposals: &[ChangelogTargetProposal],
    dry_run: bool,
) -> Result<ApplyOutcome, CommitError> {
    let mut outcome = ApplyOutcome::default();
    for proposal in proposals {
        let file = cwd.join(&proposal.path);
        if !file.is_file() {
            outcome
                .warnings
                .push(format!("Changelog not found: {}", proposal.path));
            continue;
        }
        let content = std::fs::read_to_string(&file).map_err(|error| {
            CommitError::Git(format!(
                "Changelog update failed: {}: {error}",
                proposal.path
            ))
        })?;
        let Some(updated) = apply_to_content(&content, &proposal.entries) else {
            outcome
                .warnings
                .push(format!("Unreleased section not found: {}", proposal.path));
            continue;
        };
        if updated == content {
            continue;
        }
        if !dry_run {
            crate::platform::atomic::write_replacing(&file, updated.as_bytes()).map_err(
                |error| {
                    CommitError::Git(format!(
                        "Changelog update failed: {}: {error}",
                        proposal.path
                    ))
                },
            )?;
        }
        outcome.changed.push(proposal.path.clone());
    }
    Ok(outcome)
}

/// Changelog step: generate entries for each target covering the staged files, apply them, and
/// report the files written.
pub(crate) fn run_changelog_flow(
    args: &ChangelogFlowArgs<'_>,
) -> Result<ChangelogOutcome, CommitError> {
    let targets = detect_targets(args.cwd, args.staged_files);
    let mut proposals = Vec::new();
    for target in &targets {
        if let Some(proposal) =
            generate::generate_target(args.cwd, args.config, args.backend, target)?
        {
            proposals.push(proposal);
        }
    }
    let applied = apply_changelog_proposals(args.cwd, &proposals, args.dry_run)?;
    for warning in &applied.warnings {
        eprintln!("Warning: {warning}");
    }
    Ok(ChangelogOutcome {
        changed_files: applied.changed,
    })
}

#[cfg(test)]
mod tests;
