//! Self-improvement and runtime task-policy modules.
//!
//! Separated cleanly into:
//! - `runtime`: core task-policy, compute budget, process tracking, and verification primitives.
//! - `training`: ML curriculum, harvesting, evaluation gate, self-play, and LoRA worker orchestration
//!   (mirrored for external extraction in `KiidxAtlas/dial-learn`).

pub mod runtime;
pub mod training;

pub use runtime::{
    compute, compute_controls, processes, profiles, resources, session, signals, task_policy,
    verify,
};
#[allow(deprecated)]
pub use training::{
    auto, curriculum, distill, download, gate, harvest, improve, mutate, probe, repository, worker,
    workflow,
};
