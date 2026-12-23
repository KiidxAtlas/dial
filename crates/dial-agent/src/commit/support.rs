//! Commit-message support helpers (cache, config, diff, markdown, model selection, normalization)
//! grouped off the top level of `dial_agent::commit`. Public module paths remain re-exported.

pub(super) use super::{commit_types, text, validation};

pub(crate) mod cache;
pub(in crate::commit) mod config;
pub mod diff;
pub(in crate::commit) mod markdown;
pub(in crate::commit) mod model_selection;
pub(in crate::commit) mod normalization;
