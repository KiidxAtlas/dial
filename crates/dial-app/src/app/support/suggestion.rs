//! The next prompt Dial offers in an empty input: one deterministic owner for the terminal and RPC.
//!
//! It reads only recorded facts (the last turn's summary, the plan, Git status) and never calls a
//! model. A suggestion is only offered: accepting it fills the draft and the user still sends it.
//! Repository text such as commit subjects is never quoted, so a cloned project cannot write a
//! prompt for the user.

use super::git::{git_output, parse_status};
use serde_json::Value;
use std::path::Path;

/// Longest check name or plan step quoted in a suggestion; longer ones get general wording.
const QUOTE_LIMIT: usize = 80;

/// Git facts a suggestion may need. Unknown facts (`None` at the caller) suppress the suggestions
/// that depend on them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct GitFacts {
    /// Staged or modified tracked files.
    pub(crate) tracked_changes: bool,
    pub(crate) untracked: bool,
    pub(crate) has_commit: bool,
}

impl GitFacts {
    /// Runs Git; call it off the input thread. `None` outside a repository or when Git fails.
    pub(crate) fn probe(root: &Path) -> Option<Self> {
        let status = git_output(
            root,
            &["status", "--porcelain=v1", "--untracked-files=normal"],
        )?;
        Some(Self::from_counts(parse_status(&status), has_commit(root)))
    }

    pub(in crate::app) fn from_counts(
        (staged, modified, untracked): (u32, u32, u32),
        has_commit: bool,
    ) -> Self {
        Self {
            tracked_changes: staged + modified > 0,
            untracked: untracked > 0,
            has_commit,
        }
    }
}

pub(in crate::app) fn has_commit(root: &Path) -> bool {
    git_output(root, &["rev-parse", "--verify", "--quiet", "HEAD"]).is_some()
}

/// What the session itself says about the next step.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) enum Situation {
    /// Nothing useful to offer, or the user owes an answer first.
    #[default]
    Nothing,
    /// No message has been sent in this session.
    Fresh,
    /// The last turn changed files and its checks passed on the final edits.
    Verified,
    /// Recorded facts alone decide the text.
    Ready(String),
}

impl Situation {
    /// `summary` is the saved `turn_summary`, `todo` the plan snapshot; `fresh` means the session
    /// has no messages.
    pub(crate) fn of(summary: &Value, todo: &Value, fresh: bool) -> Self {
        let Some(outcome) = summary["outcome"].as_str() else {
            return if fresh { Self::Fresh } else { Self::Nothing };
        };
        match outcome {
            "interrupted" | "incomplete" => {
                return Self::Ready("Continue where you left off".into());
            }
            "completed" | "answered" => {}
            // A question, blocker or failure waits for the user; a guess would talk over it.
            _ => return Self::Nothing,
        }
        let current = summary["checks_current"] == true;
        let checks = summary["recorded_checks"].as_array();
        if current
            && let Some(failed) = checks
                .into_iter()
                .flatten()
                .find(|check| check["status"] == "failed")
        {
            return Self::Ready(quoted(
                "Fix the failing check",
                failed["name"].as_str(),
                "Fix the failing check",
            ));
        }
        if let Some(step) = next_step(todo) {
            return Self::Ready(quoted(
                "Continue with",
                Some(step),
                "Continue with the next step of the plan",
            ));
        }
        if summary["changed_files"]
            .as_array()
            .is_none_or(Vec::is_empty)
        {
            return Self::Nothing;
        }
        let passed = current
            && checks.is_some_and(|checks| {
                !checks.is_empty() && checks.iter().all(|check| check["status"] == "passed")
            });
        if passed {
            Self::Verified
        } else {
            Self::Ready("Run the tests that cover these changes".into())
        }
    }

    /// Whether [`Situation::prompt`] depends on Git, so callers skip the probe otherwise.
    pub(crate) fn needs_git(&self) -> bool {
        matches!(self, Self::Fresh | Self::Verified)
    }

    pub(crate) fn prompt(&self, git: Option<GitFacts>) -> Option<String> {
        match self {
            Self::Nothing => None,
            Self::Ready(text) => Some(text.clone()),
            Self::Fresh => {
                let git = git?;
                if git.tracked_changes {
                    Some("Review my uncommitted changes".into())
                } else if git.has_commit {
                    Some("Explain what the latest commit changed".into())
                } else {
                    None
                }
            }
            // The user may have committed since the turn ended.
            Self::Verified => git
                .filter(|git| git.tracked_changes || git.untracked)
                .map(|_| "Commit these changes".into()),
        }
    }
}

/// The step in progress, else the first pending one. Optional follow-ups are never offered.
fn next_step(todo: &Value) -> Option<&str> {
    let steps = || {
        todo.as_array()
            .into_iter()
            .flatten()
            .filter(|task| task["kind"] != "follow_up")
    };
    steps()
        .find(|task| task["status"] == "in_progress")
        .or_else(|| steps().find(|task| task["status"] == "pending"))?["content"]
        .as_str()
}

/// `lead: detail`, or `general` when the detail is missing, long, multi-line or looks secret.
fn quoted(lead: &str, detail: Option<&str>, general: &str) -> String {
    detail
        .map(str::trim)
        .filter(|text| !text.is_empty() && text.chars().count() <= QUOTE_LIMIT)
        .filter(|text| !text.chars().any(char::is_control))
        .filter(|text| crate::storage::redact::redact_text(text) == *text)
        .map_or_else(|| general.to_owned(), |text| format!("{lead}: {text}"))
}

#[cfg(test)]
mod tests;
