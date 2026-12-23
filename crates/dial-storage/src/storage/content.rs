//! Media, redaction, side-thread, skill, compaction, and transcript storage modules grouped off
//! the top level of `dial_storage::storage`. Public module paths remain re-exported.

pub(super) use super::foreign;

pub mod media;
pub mod redact;
pub mod side_thread;
pub mod skills;
pub mod snapcompact;
pub mod transcript;
