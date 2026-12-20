//! Context compaction: summaries, compaction runtime and snapshot compaction.

pub mod compaction;
pub(in crate::agent) mod compaction_ops;
pub use compaction_ops::{ContextHealth, ContextHealthStatus, assess_context_health};
pub mod compaction_runtime;
mod critical;
pub mod snapcompact;
