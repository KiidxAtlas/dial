//! Auth, settings, model inventory, permissions, diagnostics, maintenance, and provider-admin RPC
//! handlers grouped off the top level of `dial_app::rpc`.

pub(super) use super::{
    Envelope, ErrorCode, Hello, MAX_REQUEST, PROTOCOL_VERSION, RequestError,
    SUPPORTED_PROTOCOL_VERSIONS, Sender, coded, decode_params, decode_params_or_empty, invalid,
    make_backend, read_stdio, sessions, text_generation, unknown_method,
};

pub(in crate::rpc) mod auth;
pub(in crate::rpc) mod diagnostics;
pub(in crate::rpc) mod maintenance;
pub(in crate::rpc) mod model_settings;
pub(in crate::rpc) mod models;
pub(crate) mod permissions;
pub(in crate::rpc) mod provider_admin;
pub(in crate::rpc) mod settings;
pub(in crate::rpc) mod shared_settings;
