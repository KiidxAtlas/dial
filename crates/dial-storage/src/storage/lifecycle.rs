//! Session lifecycle, checkpoint, coordination, retention, and evidence storage modules grouped
//! off the top level of `dial_storage::storage`. Public module paths remain re-exported.

pub(super) use super::sqlite;

pub mod checkpoint;
pub mod coordination;
pub mod experience;
pub mod image_refs;
pub mod process_capture;
pub mod repair_evidence;
pub mod retention;
pub mod session_pins;
