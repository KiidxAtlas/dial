//! Core terminal UI widgets (chrome, composer, editor, input, keys, lanes, notice, command
//! surface) grouped off the top level of `dial_ui::ui`. Public module paths remain re-exported.

pub(super) use super::{
    Rows, status, statusline, term, termcaps, text, theme, tool_cards, transcript, word_complete,
};
#[cfg(test)]
pub(super) use super::{rail, worker_pins};

pub mod chrome;
pub mod command_surface;
pub mod composer;
pub mod editor;
pub mod input;
pub mod keys;
pub mod lanes;
pub mod notice;
