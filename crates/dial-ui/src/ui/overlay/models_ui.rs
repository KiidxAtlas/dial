//! Model picker, download, settings, palette, keymap, and path-browser overlays grouped off the
//! top level of `dial_ui::ui::overlay`. Public module paths remain re-exported.

pub(super) use super::{DrawCtx, OverlayEvent, PresetAction, headers, widgets};

pub(in crate::ui::overlay) mod model_download;
pub mod model_settings;
pub mod models;
pub mod palette;
pub mod panel_keys;
pub mod path_browser;
