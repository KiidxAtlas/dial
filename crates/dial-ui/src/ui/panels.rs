//! Interactive panels, pickers, status lines, recovery, and subagent hub modules grouped off the
//! top level of `dial_ui::ui`. Public module paths remain re-exported from `dial_ui::ui`.

pub(super) use super::{
    Rows, chrome, editor, keys, overlay, term, text, theme, transcript, worker_pins,
};

pub mod questions;
pub mod rail;
pub mod recovery;
pub mod session_picker;
pub mod status;
pub mod statusline;
pub mod subagent_hub;
pub mod subagent_model;
