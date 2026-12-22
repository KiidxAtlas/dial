//! Filesystem inspection, archive, conflict, delta, outline, and summary helpers grouped off the
//! top level of `dial_tools::tools::fs`. Public module paths remain re-exported.

pub(super) use super::{files, select, walk, write};

pub mod archive;
pub(in crate::tools) mod binary;
pub(in crate::tools) mod conflicts;
pub(in crate::tools) mod data_io;
pub(in crate::tools) mod delta;
pub(in crate::tools) mod fold;
pub(in crate::tools) mod outline;
pub(in crate::tools) mod suggest;
pub(in crate::tools) mod summary;
