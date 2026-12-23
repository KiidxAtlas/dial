//! Persistent project knowledge: architecture memory, provenance, history, autoresearch and
//! dependency sources.

pub mod autoresearch;
pub mod codebase;
pub mod data;
pub mod database;
pub mod deps;
pub mod evidence;
pub mod history;
mod inspect;
pub use inspect::{live_db, network_inspect, runtime_inspect, timeline, workbench};
pub mod investigate;
pub mod notebook;
pub mod perception;
pub mod provenance;
pub mod reality;
pub mod retrieval;
