//! Version control and GitHub CLI tools.

pub(crate) mod cochange;
pub(in crate::tools) mod forge_policy;
pub mod gh;
pub(in crate::tools) mod gh_search;
pub(in crate::tools) mod gh_view;
pub mod git;
pub mod git_patch;
mod github;
pub(in crate::tools) use github::{gh_cache, gh_common, gh_issue, gh_pr, gh_pr_diff, gh_run_watch};
pub mod github_webhook;
pub mod glab;
pub mod tea;
#[cfg(test)]
mod test_support;
