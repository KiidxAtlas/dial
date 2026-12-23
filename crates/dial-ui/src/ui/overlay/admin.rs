//! Admin, provider, settings, compute, header, and improvement overlays grouped off the top level
//! of `dial_ui::ui::overlay`. Public module paths remain re-exported.

pub(super) use super::{
    AuthAction, DrawCtx, OverlayEvent, model_settings, palette, panel_keys, path_browser, widgets,
};

pub mod compute;
pub(in crate::ui::overlay) mod headers;
pub mod image_settings;
pub mod improve;
pub mod providers;
pub mod settings;
