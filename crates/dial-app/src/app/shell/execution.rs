//! Turn execution, lifecycle, busy/wait state, live streaming, and runtime-update handlers
//! grouped off the top level of `app::shell`.

#[cfg(test)]
pub(super) use super::testkit;
pub(super) use super::{attachments, file_discovery, paint};

pub(in crate::app) mod busy;
pub(in crate::app) mod lifecycle;
pub(in crate::app::shell) mod live;
pub(in crate::app) mod run;
pub(in crate::app::shell) mod runtime_updates;
pub(in crate::app) mod turn;
pub(in crate::app) mod turn_report;
pub(in crate::app) mod wait;
pub(in crate::app::shell) mod worker_replies;
