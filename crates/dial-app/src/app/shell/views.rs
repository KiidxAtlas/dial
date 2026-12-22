//! Rendering, overlays, pickers, prompts, help, theme, and review views grouped off the top
//! level of `app::shell`.

#[cfg(test)]
pub(super) use super::testkit;
pub(super) use super::{PAINT_EVERY, Shell, command};

pub(in crate::app::shell) mod checkpoint_review;
pub(crate) mod context_decision;
pub(in crate::app) mod frame_pacing;
pub(in crate::app) mod help;
pub(in crate::app) mod live_pane;
pub(in crate::app) mod overlays;
pub(in crate::app) mod paint;
pub(in crate::app) mod pickers;
pub(in crate::app) mod prompts;
pub(in crate::app::shell) mod release_notice;
pub(in crate::app) mod theme;
