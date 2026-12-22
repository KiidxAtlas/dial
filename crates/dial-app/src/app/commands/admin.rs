//! Administrative slash-command groups (advanced, config, maintenance, security, setup) grouped
//! off the top level of `app::commands`.

pub(super) use super::extensions;

pub(in crate::app::commands) mod advanced;
pub(in crate::app::commands) mod config_cmds;
pub(crate) mod maintenance;
pub(in crate::app::commands) mod security;
pub(in crate::app::commands) mod setup;
