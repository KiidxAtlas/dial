//! Request building, message shaping, media/images, wire estimates, caching, batching, and
//! fallback grouped off the top level of `dial_llm::llm`. Public module paths remain re-exported.

pub(super) use super::{
    Chat, Reply, agent_with, anthropic, auth, catalog, policy, tool_dialect, tool_offer,
};

pub mod batch;
pub mod cache_warmer;
pub mod fallback;
pub mod images;
pub mod media;
pub mod messages;
pub mod prompt;
pub mod usage;
pub mod wire;
