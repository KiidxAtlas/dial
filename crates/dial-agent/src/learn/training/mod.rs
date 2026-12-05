//! ML curriculum harvesting, evaluation gating, self-play improvement, and LoRA worker drivers
//! (being extracted into external `KiidxAtlas/dial-learn`).

pub mod auto;
pub mod curriculum;
pub mod distill;
#[deprecated(
    since = "0.3.4",
    note = "use llm::download; this compatibility path remains available"
)]
pub mod download;
pub mod gate;
pub mod harvest;
pub mod improve;
pub mod mutate;
pub mod probe;
pub mod repository;
pub mod worker;
pub mod workflow;

// Re-export sibling runtime modules privately so internal `super::*` paths resolve cleanly.
#[allow(unused_imports)]
use super::runtime::{
    compute, compute_controls, processes, profiles, resources, session, signals, task_policy,
    verify,
};
