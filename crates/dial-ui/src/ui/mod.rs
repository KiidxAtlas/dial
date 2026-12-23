//! Terminal UI: inline (scrollback-native) rendering, themeable components, remappable keys.
//!
//! Layout of responsibilities:
//! - `term`        inline terminal driver: history rows go to the terminal's own scrollback; only the
//!   live bottom region is repainted; overlays use the alternate screen
//! - `theme`       color/style tokens, symbol presets, theme files
//! - `keys`        remappable key bindings
//! - `composer`    the input box with the status line embedded in its border and the `/` menu
//! - `statusline`  status segments, presets and separators
//! - `transcript`  conversation blocks rendered to styled rows; `markdown`, `welcome`
//! - `tasks`       the live todo panel pinned above the composer
//! - `overlay`     settings, model selector, providers
pub mod images;
pub mod markdown;
pub mod overlay;
mod panels;
pub use panels::{
    questions, rail, recovery, session_picker, status, statusline, subagent_hub, subagent_model,
};
mod terminal;
use terminal::clipboard;
pub use terminal::{fx, term, term_links, term_state, termcaps};
#[cfg(test)]
pub(crate) mod testkit;
pub mod theme;
mod views;
pub use views::{
    tasks, text, tool_cards, transcript, tree_picker, welcome, word_complete, work_panel,
    worker_pins,
};
mod widgets;
pub use widgets::{chrome, command_surface, composer, editor, input, keys};
use widgets::{lanes, notice};

/// Styled terminal rows, one `Line` per physical row (already wrapped to the target width).
pub type Rows = Vec<ratatui::text::Line<'static>>;
