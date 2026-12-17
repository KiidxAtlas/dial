//! Find and redact credentials in text before it leaves the machine: logs, exported transcripts,
//! prompts sent to a model, bug reports.
//!
//! Only anchored shapes count, so ordinary identifiers such as `token_expiry_seconds` survive:
//!
//! * vendor tokens: GitHub, GitLab, OpenAI, Anthropic, AWS access keys, Google API keys, Slack, npm,
//!   Stripe (keys and webhook secrets), Hugging Face, SendGrid, JWTs;
//! * PEM private key blocks;
//! * `Bearer` tokens (the introducer stays) and the password in `scheme://user:password@host`;
//! * the literal values of secret-named environment variables (`*KEY*`, `*TOKEN*`, `*SECRET*`, ...).
//!
//! There are no generic keyword or entropy rules. Each match becomes `[REDACTED:<name>]`.
//!
//! ```
//! let token = format!("ghp_{}", "a1B2".repeat(9));
//! let line = format!("push with {token} then sleep token_expiry_seconds=3600");
//! let (clean, count) = dial_redact::redact_with_secrets(&line, &[]);
//! assert_eq!(count, 1);
//! assert_eq!(clean, "push with [REDACTED:Credential] then sleep token_expiry_seconds=3600");
//! ```
//!
//! [`patterns`] exposes the shapes themselves for callers that mask or score spans instead of
//! replacing them.
mod patterns;
mod redact;

pub use patterns::{Pattern, env_secrets, patterns, process_env_secrets};
pub use redact::{redact_text, redact_text_counted, redact_value, redact_with_secrets};

/// The README examples, compiled and run as doctests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
pub struct ReadmeDoctests;
