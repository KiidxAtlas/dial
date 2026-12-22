//! Transcript views, tool cards, pickers, tasks, text helpers, welcome, completion, and work
//! panels grouped off the top level of `dial_ui::ui`. Public module paths remain re-exported.

pub(super) use super::{
    Rows, chrome, composer, fx, images, keys, lanes, markdown, notice, overlay, status,
    subagent_model, theme,
};

pub mod tasks;
pub mod text;
pub mod tool_cards;
pub mod transcript;
pub mod tree_picker;
pub mod welcome;
pub mod word_complete;
pub mod work_panel;
pub mod worker_pins;
