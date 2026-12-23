//! Self-training: task curriculum, dataset harvesting, the evaluation gate, harness and adapter
//! candidates, and the background improvement cycle.
//!
//! The agent never depends on this crate. The parts it shares with training (compute leases, the
//! Python worker, run measurements, verified records) live in [`dial_agent::learn`] and are
//! re-exported here, so `learn::<module>` names one place for clients.

pub mod auto;
pub mod compute_controls;
pub mod curriculum;
pub mod distill;
pub mod gate;
pub mod harvest;
pub mod improve;
pub mod mutate;
pub mod repository;
pub mod workflow;

use dial_agent::learn::{adapter, measure, records};
pub use dial_agent::learn::{
    compute, control, probe, processes, profiles, resources, session, signals, task_policy, verify,
    worker,
};

pub(crate) use dial_agent::{agent, steering};
pub(crate) use dial_core::platform;
pub(crate) use dial_llm::{config, llm};
pub(crate) use dial_storage::storage;
pub(crate) use dial_tools::tools;
