//! Core runtime policy, compute controls, process supervision, and verification primitives.

pub mod compute;
pub mod compute_controls;
pub mod processes;
pub mod profiles;
pub mod resources;
pub mod session;
pub mod signals;
pub mod task_policy;
pub mod verify;

// Re-export sibling training modules privately so internal `super::*` paths resolve cleanly.
#[allow(unused_imports, deprecated)]
use super::training::{
    auto, curriculum, distill, download, gate, harvest, improve, mutate, probe, repository, worker,
    workflow,
};
