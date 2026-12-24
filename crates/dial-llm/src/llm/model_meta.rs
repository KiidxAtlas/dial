//! Model identity, profiles, sampling, policy, template options, and downloads grouped off the
//! top level of `dial_llm::llm`. Public module paths remain re-exported from `dial_llm::llm`.

pub(super) use super::{
    Chat, HttpDeadline, HttpError, HttpPolicy, Interrupted, ProxyPolicy, RedirectPolicy,
    TransportError, agent_with_policy, anthropic, catalog, errors, local_format, local_hints,
    local_runtime, local_sampling, openrouter, responses, stream, tool_dialect, tool_repair,
};

pub mod download;
pub mod identity;
pub mod model_config;
pub mod model_sampling;
pub mod policy;
pub mod profiles;
pub(crate) mod template_framing;
pub mod template_options;
