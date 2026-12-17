//! Credential shapes shared by transcript redaction (`dial-storage`) and provider-bound masking
//! (`dial-llm`), owned by the standalone `dial-redact` crate.
pub use dial_redact::{Pattern, env_secrets, patterns, process_env_secrets};
