//! Private transport, framing, streaming, cancellation, and key-cooldown helpers grouped off the
//! top level of `dial_llm::llm`.
//!
//! Each module isolates a wire/runtime transport primitive behind the shared error, usage, and
//! provider interfaces re-exported from `super`.

#[cfg(test)]
pub(super) use super::fake;
pub(super) use super::{
    Chat, Endpoint, InferencePhase, Interrupted, Limits, MAX_STREAM_BYTES, ModelProgress, Patience,
    ReasoningDetails, Reply, StreamEvent, adapters::bedrock, adapters::copilot, adapters::cursor,
    adapters::devin, adapters::factory_droid, adapters::gitlab_duo, adapters::gitlab_duo_agent,
    adapters::vertex, agy, azure, errors, excerpt, gemini, is_local_host, model_config,
    parse_tool_calls, profiles, provider, response_error, responses, usage,
};
#[cfg(test)]
pub(super) use super::{ProviderStop, parse_reply};

pub(super) mod cancel;
pub(super) mod connect;
pub(super) mod key_pool;
pub(super) mod stream;
pub(super) mod transports;
pub(super) mod ws_proxy;
pub(super) mod ws_setup;
