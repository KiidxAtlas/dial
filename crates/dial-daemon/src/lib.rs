//! Headless local daemon (`diald` / `dial serve`) coordination primitives.
//!
//! Enforces Dial's strict single-writer JSONL session invariant across concurrent CLI, Desktop,
//! and Mobile clients via [`SessionHub`], shares workspace-keyed warm service pools via
//! [`WarmPoolRegistry`], and manages atomic daemon lockfiles via [`DaemonLockfile`].

pub mod hub;
pub mod lifecycle;
pub mod pools;

#[cfg(test)]
mod tests;

pub use hub::{LeaseError, SessionHub};
pub use lifecycle::{DaemonLockfile, LockCompatibility};
pub use pools::{WarmPoolKey, WarmPoolKind, WarmPoolRegistry};
