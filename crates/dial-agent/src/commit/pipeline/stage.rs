//! Conventional-commit generation: one model call, one deterministic repair, one validation.

use std::path::Path;

use serde_json::json;

use super::commit_types::{CommitMessage, DEFAULT_COMMIT_TYPE, types_description};
use super::config::{GenerationConfig, MAX_FILE_BYTES};
use super::diff::{
    is_all_whitespace_diff, parse_prompt_diff, scrub_diff_for_prompt, smart_truncate_diff,
    strip_whitespace_only_files,
};
use super::inference::Inference;
use super::markdown::{fallback_summary, parse_commit_markdown};
use super::normalization::post_process_commit_message;
use super::prompts::render_commit_prompt;
use super::scope::extract_scope_candidates;
use super::validation::validate_commit_message;

/// Repository context supplied to the prompt and to project-scope validation.
#[derive(Debug, Clone, Default)]
pub struct GenerationContext {
    pub user_context: Option<String>,
    pub recent_commits: Option<String>,
    pub common_scopes: Option<String>,
    pub project_context: Option<String>,
    pub project_names: Vec<String>,
}

/// Git inputs captured from one immutable staged-tree view.
#[derive(Debug, Clone, Copy)]
pub struct GenerationInput<'a> {
    pub diff: &'a str,
    pub stat: &'a str,
    pub numstat: &'a str,
    pub context: &'a GenerationContext,
}

/// Generated commit plus any final validation failure left for manual correction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenerationResult {
    pub commit: CommitMessage,
    pub validation_error: Option<String>,
}

/// Generate a commit message for the captured Git inputs. Whitespace-only changes need no model.
pub(crate) fn generate_conventional_commit(
    inference: &Inference<'_>,
    config: &GenerationConfig,
    input: GenerationInput<'_>,
) -> Result<GenerationResult, String> {
    let commit = if is_all_whitespace_diff(input.diff) {
        whitespace_commit(input.diff)
    } else {
        request_commit(inference, config, &input)?
    };
    finish(commit, config, &input)
}

fn whitespace_commit(diff: &str) -> CommitMessage {
    let files = parse_prompt_diff(diff);
    let summary = match files.as_slice() {
        [only] => format!(
            "reformatted {}",
            Path::new(&only.filename)
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("file")
        ),
        _ => format!("reformatted {} files", files.len()),
    };
    CommitMessage {
        commit_type: "style".to_owned(),
        scope: None,
        summary,
        body: Vec::new(),
        footers: Vec::new(),
    }
}

/// Ask the model once. A diff over the budget is shortened by file priority; the stat block still
/// names every file.
fn request_commit(
    inference: &Inference<'_>,
    config: &GenerationConfig,
    input: &GenerationInput<'_>,
) -> Result<CommitMessage, String> {
    let stripped = strip_whitespace_only_files(input.diff);
    let diff = scrub_diff_for_prompt(stripped.as_deref().unwrap_or(input.diff), MAX_FILE_BYTES);
    let context = input.context;
    let prompt = render_commit_prompt(&json!({
        "project_context": context.project_context.as_deref().unwrap_or_default(),
        "stat": input.stat,
        "scope_candidates": extract_scope_candidates(input.numstat, config).scope_candidates,
        "common_scopes": context.common_scopes.as_deref().unwrap_or_default(),
        "recent_commits": context.recent_commits.as_deref().unwrap_or_default(),
        "types_description": types_description(),
        "user_context": context.user_context.as_deref().unwrap_or_default(),
        "diff": smart_truncate_diff(&diff, config.max_diff_length, config),
    }));
    inference.complete("message", &prompt.system, &prompt.user, |reply| {
        parse_commit_markdown(&reply.text, DEFAULT_COMMIT_TYPE)
    })
}

/// Normalize and validate `commit`. An unusable summary is replaced once with one built from its
/// own details; a message that is still invalid is returned with its error.
fn finish(
    mut commit: CommitMessage,
    config: &GenerationConfig,
    input: &GenerationInput<'_>,
) -> Result<GenerationResult, String> {
    let validate = |commit: &CommitMessage| {
        validate_commit_message(commit, config, input.stat, &input.context.project_names)
    };
    if validate(&commit).has_error("project_name_scope") {
        commit.scope = None;
    }
    if let Ok(normalized) = post_process_commit_message(commit.clone(), config)
        && validate(&normalized).ok()
    {
        return Ok(GenerationResult {
            commit: normalized,
            validation_error: None,
        });
    }
    commit.summary = fallback_summary(
        input.stat,
        &commit.body,
        "",
        Some(config.summary_guideline),
        &commit.commit_type,
    );
    let commit = post_process_commit_message(commit, config)?;
    let report = validate(&commit);
    Ok(GenerationResult {
        validation_error: (!report.ok()).then(|| report.error_messages()),
        commit,
    })
}

#[cfg(test)]
mod tests;
