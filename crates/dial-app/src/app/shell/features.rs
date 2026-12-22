//! Feature-specific shell workflows (search, sessions, tree, voice, teach, notes, improve,
//! autoresearch, file discovery, model verification) grouped off the top level of `app::shell`.

pub(super) use super::Shell;
#[cfg(test)]
pub(super) use super::testkit;

pub(in crate::app::shell) mod autoresearch;
pub(in crate::app::shell) mod file_discovery;
pub(in crate::app) mod improve;
pub(in crate::app) mod model_verification;
pub(in crate::app) mod notes;
pub(in crate::app::shell) mod search;
pub(in crate::app) mod sessions;
pub(in crate::app) mod teach;
pub(in crate::app::shell) mod tree;
pub(in crate::app) mod voice;
