//! Auth, credential storage, secret redaction, and provider catalog modules grouped off the top
//! level of `dial_llm::llm`. Public module paths remain re-exported from `dial_llm::llm`.

pub(super) use super::{
    Chat, Interrupted, Reply, agent_with, agy, apple, chatgpt, gemini, local_format, model_config,
    oauth, ollama,
};
#[cfg(test)]
pub(super) use super::{ToolCall, anthropic, anthropic_oauth};

pub mod auth;
pub mod catalog;
pub mod credential_store;
pub mod secrets;
