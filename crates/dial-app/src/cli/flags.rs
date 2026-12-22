//! CLI argument/flag group definitions grouped off the top level of `dial_app::cli`.
//! Public module paths remain re-exported from `dial_app::cli`.

pub(super) use super::fuzzy_match;

pub mod cli_modes;
pub mod mode_flags;
pub mod model_flags;
pub mod model_scope;
pub mod session_flags;
pub mod tool_flags;
