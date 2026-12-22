//! Persistent state: filesystem layout, sessions, long-term memory, skills, checkpoints,
//! the trajectory store and settings files.

pub mod artifact;
mod content;
pub use content::{media, redact, side_thread, skills, snapcompact, transcript};
mod lifecycle;
pub use lifecycle::{
    checkpoint, coordination, experience, image_refs, process_capture, repair_evidence, retention,
    session_pins,
};
pub mod memory;
pub mod memory_backend;
mod records;
pub use records::{annotations, anonymize, archive, batch_jobs, dump, export, foreign, share};
pub mod session;
pub mod sqlite;
pub mod store;
pub mod subagent;
