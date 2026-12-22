//! Keyed LLM/provider search API backends grouped off the top level of `search_providers`.

pub(super) use super::*;

pub(in crate::tools::net::web::search_providers) mod anthropic;
pub(in crate::tools::net::web::search_providers) mod codex;
pub(in crate::tools::net::web::search_providers) mod deepseek;
pub(in crate::tools::net::web::search_providers) mod gemini;
pub(in crate::tools::net::web::search_providers) mod kimi;
pub(in crate::tools::net::web::search_providers) mod openai;
pub(in crate::tools::net::web::search_providers) mod xai;
