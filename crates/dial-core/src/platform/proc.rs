//! Process-group, pipe-stall, CPU-usage, interrupt, procinfo, and event-driven wait primitives grouped off
//! the top level of `dial_core::platform`. Public module paths remain re-exported.

pub(super) use super::{imp, io, sys};

pub mod interrupt;
pub mod pipe_stall;
pub mod process;
pub mod process_record;
#[cfg(windows)]
pub mod processes;
pub mod procinfo;
pub mod tree_usage;
pub mod wake;
