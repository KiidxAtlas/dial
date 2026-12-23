//! Call bookkeeping, dependency/streaming dispatch, tool compat, and runner modules grouped off
//! the top level of `agent::run`. Public/internal module paths remain re-exported from `agent::run`.

pub(super) use super::{directory_access, public_tools};

pub(in crate::agent) mod call_summary;
pub mod calls;
pub(in crate::agent) mod dependency_dispatch;
pub(in crate::agent) mod streaming_dispatch;
pub(in crate::agent) mod tool_compat;
pub(in crate::agent) mod tool_runner;
