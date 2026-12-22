//! Composer, input, command-dispatch, attachment, recovery, and submit handlers grouped off the
//! top level of `app::shell`.

#[cfg(test)]
pub(super) use super::testkit;
pub(super) use super::{Shell, context_decision};

pub(in crate::app::shell) mod attachments;
pub(in crate::app) mod command;
pub(in crate::app::shell) mod controls;
pub(in crate::app::shell) mod history_navigation;
pub(in crate::app) mod input;
pub(in crate::app::shell) mod input_recovery;
pub(in crate::app::shell) mod input_recovery_controls;
pub(in crate::app) mod submit;
