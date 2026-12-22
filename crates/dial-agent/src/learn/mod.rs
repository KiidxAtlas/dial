//! What the agent shares with self-training: task policy, compute leases, the Python worker, run
//! measurements and verified records. Training itself lives in the `dial-training` crate.

pub mod runtime;

pub use runtime::{
    adapter, compute, control, measure, probe, processes, profiles, records, resources, session,
    signals, task_policy, verify, worker,
};
