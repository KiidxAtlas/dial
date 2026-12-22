//! Private provider-specific adapters grouped off the top level of `dial_llm::llm`.
//!
//! Each adapter isolates wire-format, auth, endpoint, and transport quirks for one provider behind
//! the shared client and transport primitives re-exported from `super`.

pub(super) use super::{
    Bounded, Chat, ERROR_EXCERPT_BYTES, Endpoint, HttpError, Interrupted, Limits,
    MAX_RESPONSE_BYTES, MAX_STREAM_BYTES, Patience, Reply, ReplyCredits, StreamEvent, ToolCall,
    agent_for, catalog, check_http_status, connect, errors, gemini, host_of, http_error, identity,
    is_local_url, media, model_config, oauth, profiles, provider, read_bounded, retry,
    send_prepared_on, send_prepared_with_headers, send_with_headers, stream, transports, usage,
};

pub(super) mod aws_credentials;
pub(super) mod bedrock;
pub(super) mod copilot;
pub(super) mod coreweave;
pub(super) mod cursor;
pub(super) mod devin;
pub(super) mod factory_droid;
pub(super) mod gitlab_duo;
pub(super) mod gitlab_duo_agent;
pub(super) mod opencode;
pub(super) mod vertex;
pub(super) mod vertex_adc;
