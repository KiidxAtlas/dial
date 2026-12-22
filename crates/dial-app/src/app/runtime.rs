//! Interactive app runtime loop, bridge, core state, notices, panel, and replay modules grouped
//! off the top level of `dial_app::app`.

pub(super) use super::restore;

pub(in crate::app) mod bridge;
pub(in crate::app) mod bridge_ui;
pub(in crate::app) mod core;
pub(in crate::app) mod drive;
pub(in crate::app) mod notices;
pub(in crate::app) mod panel;
pub(in crate::app) mod replay;
