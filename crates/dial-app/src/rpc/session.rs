//! Session state, history, checkpoints, tree, reports, and side-thread RPC handlers grouped off
//! the top level of `dial_app::rpc`.

pub(super) use super::{
    ErrorCode, MESSAGES_PAGE_DEFAULT, MESSAGES_PAGE_MAX, RequestError, Sender, coded,
    decode_params, decode_params_or_empty, framing, invalid, workflows,
};

pub(in crate::rpc) mod checkpoints;
pub(in crate::rpc) mod live_snapshot;
pub(in crate::rpc) mod reports;
pub(in crate::rpc) mod session_panel;
pub(in crate::rpc) mod sessions;
pub(in crate::rpc) mod side_control;
pub(in crate::rpc) mod tree;
