//! Commit-message generation pipeline modules grouped off the top level of `dial_agent::commit`.
//! Public module paths remain re-exported from `dial_agent::commit`.

pub(super) use super::{
    GenerationInput, cache, changelog, commit_types, config, diff, format_conventional_commit,
    generate_with_backend, markdown, model_selection, normalization, prompts, scope, types,
    validation,
};

pub mod ai_stage;
pub mod backend;
pub(in crate::commit) mod execute;
pub(in crate::commit) mod inference;
pub mod repo_context;
pub mod run;
pub(in crate::commit) mod stage;
