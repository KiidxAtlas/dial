//! Conventional commit message generation.
//!
//! Entry point: [`generate`]. It takes the staged diff, stat, and numstat plus repository
//! context, and returns a validated conventional commit.

/// Test-path rule at the module path `agent::verify::repair_cycle::repro_first` imports.
pub(crate) mod agentic {
    pub(crate) mod validation {
        /// Whether a lowercase path looks like a test file.
        pub(crate) fn is_test_path(file: &str) -> bool {
            let in_test_dir = file
                .split('/')
                .any(|segment| matches!(segment, "test" | "tests" | "__tests__"));
            in_test_dir
                || file.contains("_test.")
                || file.contains(".test.")
                || file.contains(".spec.")
        }
    }
}
pub(crate) mod changelog;
pub mod cli;
mod commit_types;
mod pipeline;
pub use pipeline::{ai_stage, backend, repo_context, run};
use pipeline::{execute, inference, stage};
mod prompts;
mod scope;
mod support;
pub(crate) use support::cache;
pub use support::diff;
use support::{config, markdown, model_selection, normalization};
#[cfg(test)]
mod testkit;
mod text;
mod types;
mod validation;
pub use commit_types::{CommitError, format_conventional_commit};
pub use model_selection::resolve_commit_config;
pub use types::CommitCommandArgs;

use crate::config::types::Config;

pub use config::GenerationConfig;
pub use stage::{GenerationInput, GenerationResult};

/// Generate a conventional commit for the captured Git inputs using the configured model roles.
pub fn generate(
    config: &Config,
    generation: &GenerationConfig,
    input: GenerationInput<'_>,
) -> Result<GenerationResult, String> {
    generate_with_backend(&backend::ProviderBackend, config, generation, input)
}

/// Like [`generate`], with model completions routed through `backend`.
pub(crate) fn generate_with_backend(
    backend: &dyn backend::CommitBackend,
    config: &Config,
    generation: &GenerationConfig,
    input: GenerationInput<'_>,
) -> Result<GenerationResult, String> {
    let inference = inference::Inference::with_backend(backend, config, generation);
    stage::generate_conventional_commit(&inference, generation, input)
}
