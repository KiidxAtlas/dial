//! Turn execution: the step loop, dispatch of model tool calls, call bookkeeping and steering.

mod context_ops;
pub use context_ops::outcome_gradient;
pub(in crate::agent) use context_ops::{enrichment, guidance, intent, search_frontier};
pub(in crate::agent) mod dispatch;
mod dispatching;
pub use dispatching::calls;
pub(in crate::agent) use dispatching::{
    call_summary, dependency_dispatch, streaming_dispatch, tool_compat,
};
pub(in crate::agent) mod engine;
mod lifecycle;
pub(in crate::agent) use lifecycle::{
    coordination, directory_access, edit_runtime, job_ledger, monitoring, notice_bus, waiting,
    work_wake,
};
pub mod public_tools;
pub(in crate::agent) mod settlement;
pub(in crate::agent) mod tool_exposure;
pub(in crate::agent) mod turn;
pub use turn::{ContinuationPolicy, PauseCause, continuation_policy};
pub(in crate::agent) mod turn_loop;
mod turning;
pub use turning::scheduling_replay;
pub(in crate::agent) use turning::{reply_triage, steering, turn_draft, turn_recovery};
