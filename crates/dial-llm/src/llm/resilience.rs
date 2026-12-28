//! Error classification, retries, reliability, reasoning memory, steering, and thinking-loop
//! guards grouped off the top level of `dial_llm::llm`. Public module paths remain re-exported.

#[cfg(test)]
pub(super) use super::model_config;
pub(super) use super::{
    HttpError, Interrupted, Reply, TransportError, agent_with, anthropic, identity, is_local_url,
    profiles, responses, stream,
};

pub mod errors;
pub mod reasoning_memory;
pub mod reliability;
pub(in crate::llm) mod retry;
pub(in crate::llm) mod schema_fit;
pub mod steering;
pub mod thinking_loop;
