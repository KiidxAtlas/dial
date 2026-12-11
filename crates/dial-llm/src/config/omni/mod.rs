//! The dedicated local decision service is not a chat provider or a managed checkpoint.
use crate::llm::model_config::ModelSelection;

pub const PROVIDER: &str = "omni";
pub const MODEL: &str = "d1-omni-2b";
pub const DEFAULT_ENDPOINT: &str = "http://127.0.0.1:8080";

/// Re-selecting Omni keeps its explicit local route, never another provider's credentials.
pub fn selection(config: &super::Config) -> ModelSelection {
    let mut selection = ModelSelection::new(PROVIDER, MODEL);
    selection.base_url = config
        .role_selection("decision")
        .filter(|s| s.provider == PROVIDER)
        .and_then(|s| s.base_url.clone());
    selection
}
