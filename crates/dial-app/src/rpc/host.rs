//! Host/client integration, filesystem, git-panel, images, extensions, and job RPC handlers
//! grouped off the top level of `dial_app::rpc`.

#[cfg(test)]
pub(super) use super::{Admin, RequestError};
pub(super) use super::{Sender, check_keys, coded, invalid, sessions, settings, unknown_method};

pub(in crate::rpc) mod client_fs;
pub(in crate::rpc) mod extensions;
pub(in crate::rpc) mod git_panel;
pub(in crate::rpc) mod host_tools;
pub(in crate::rpc) mod host_uris;
pub(in crate::rpc) mod images;
pub(in crate::rpc) mod integrations;
pub(in crate::rpc) mod jobs;
pub(in crate::rpc) mod read_jobs;
