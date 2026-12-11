//! Version control and GitHub CLI tools.

pub(crate) mod cochange;
pub(in crate::tools) mod forge_policy;
pub mod gh;
pub(in crate::tools) mod gh_cache;
pub(in crate::tools) mod gh_common;
pub(in crate::tools) mod gh_issue;
pub(in crate::tools) mod gh_pr;
pub(in crate::tools) mod gh_pr_diff;
pub(in crate::tools) mod gh_run_watch;
pub(in crate::tools) mod gh_search;
pub(in crate::tools) mod gh_view;
pub mod git;
pub mod git_patch;
pub mod github_webhook;
pub mod glab;
pub mod tea;
#[cfg(test)]
mod test_support;
