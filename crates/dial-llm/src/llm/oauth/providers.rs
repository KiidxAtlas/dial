//! Additional provider OAuth flows grouped off the top level of `dial_llm::llm::oauth`.
//! Public module paths remain re-exported.

pub(super) use super::*;

pub(in crate::llm::oauth) mod alibaba_coding_plan;
pub(in crate::llm::oauth) mod alibaba_token_plan;
pub(in crate::llm::oauth) mod cloudflare_ai_gateway;
pub mod muse_code;
pub(in crate::llm::oauth) mod perplexity;
pub(in crate::llm::oauth) mod snowflake;
pub mod xiaomi;
