//! Provider wire-protocol clients grouped off the top level of `dial_llm::llm`.
//! Public module paths remain re-exported from `dial_llm::llm`.

#[cfg(test)]
pub(super) use super::fake;
pub(super) use super::{
    Bounded, Chat, DISPLAY_EXCERPT_BYTES, Endpoint, InferencePhase, Interrupted, Limits,
    MAX_STREAM_BYTES, ModelProgress, Patience, ProviderTool, Reply, StreamEvent, ToolCall,
    TransportError, adapters::vertex, agent_with, auth, cache_warmer, catalog, check_http_status,
    credential_store, errors, excerpt, host_of, http_error, images, is_local_url, json_repair,
    local_hints, media, model_config, oauth, profiles, prompt, provider, read_bounded, redact,
    response_error, retry, send_with_headers, server, stream, stream_error_excerpt, tool_offer,
    tool_repair, transports, usage, usage_report, wire, ws_setup,
};
#[cfg(test)]
pub(super) use super::{assistant_message, cancel, rejects_encrypted_responses_input};
#[cfg(any(test, feature = "test-support"))]
pub(super) use super::{override_first_party, same_origin, test_origin_matches};

pub mod agy;
pub mod anthropic;
pub(in crate::llm) mod anthropic_cache;
pub mod anthropic_oauth;
pub mod apple;
pub(crate) mod azure;
pub mod chatgpt;
pub mod codex_ws;
pub(crate) mod gemini;
pub mod ollama;
pub mod openrouter;
pub mod responses;
