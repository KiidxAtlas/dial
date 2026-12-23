//! Terminal driver, capabilities, links, state, clipboard, and effects grouped off the top level
//! of `dial_ui::ui`. Public module paths remain re-exported from `dial_ui::ui`.

pub(super) use super::{images, input, text, theme, transcript};

pub mod clipboard;
pub mod fx;
pub mod term;
pub mod term_links;
pub mod term_state;
pub mod termcaps;
