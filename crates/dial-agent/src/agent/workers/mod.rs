//! Child agents and workers: subagents, delegation, live tasks, mailboxes, isolation and development copies.

pub(in crate::agent) mod child;
pub mod child_transcript;
pub(in crate::agent) mod contracts;
pub(in crate::agent) mod delegation;
pub(in crate::agent) mod development_copy;
pub(crate) mod isolation;
pub(in crate::agent) mod live_tasks;
pub(crate) mod mailbox;
mod outputs;
pub(in crate::agent) mod side_questions;
mod state;
pub(in crate::agent) use state::{read_receipts, task_packet, task_slots};
pub mod subagents;
pub(in crate::agent) mod worker_resume;
