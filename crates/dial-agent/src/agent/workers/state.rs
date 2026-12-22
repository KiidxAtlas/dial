//! Worker state primitives (read receipts, task packets, task slots) grouped off the top level
//! of `agent::workers`.

pub(in crate::agent) mod read_receipts;
pub(in crate::agent) mod task_packet;
pub(in crate::agent) mod task_slots;
