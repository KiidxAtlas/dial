//! Headless client state projections shared across TUI, Desktop, and future Mobile frontends.

pub mod command_index;
pub mod settings_tree;
pub mod tabs;

pub use command_index::{CommandIndex, CommandMatch, LiveCommandContext};
pub use settings_tree::{SettingsField, SettingsSection, SettingsTreeBuilder};
pub use tabs::{LeaseRole, SessionMux, SessionTab};
