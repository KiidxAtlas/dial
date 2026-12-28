//! Interactive app support modules (clipboard, discovery, display, git, learning, resources,
//! model selection) grouped off the top level of `dial_app::app`.

pub(in crate::app) mod clipboard;
pub(in crate::app) mod discovery;
pub(in crate::app) mod display;
pub(crate) mod git;
pub(in crate::app) mod learning;
pub(in crate::app) mod resources;
pub(in crate::app) mod selection;
pub(crate) mod suggestion;
