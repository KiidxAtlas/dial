//! Subscription-backed catalogs (Anthropic seeds, OAuth-sourced listings).

use super::bundled;
use super::metadata::{ModelEntry, ModelMetadata};
use super::probe::Probe;
use super::{MAX_MODELS, ProviderStatus, builtin_provider, bundled_models};
use crate::llm::model_config::{ApiProtocol, ModelSelection, ProviderSpec};
use std::collections::BTreeSet;
use std::path::Path;

const ANTHROPIC_SUBSCRIPTION_SEEDS: &[(&str, &str)] = &[
    ("claude-opus-5-5", "Claude Opus 5.5"),
    ("claude-sonnet-5", "Claude Sonnet 5"),
    ("claude-sonnet-5-5", "Claude Sonnet 5.5"),
    ("claude-fable-5", "Claude Fable 5"),
    ("claude-mythos-5", "Claude Mythos 5"),
    ("claude-fable-5-1", "Claude Fable 5.1"),
    ("claude-mythos-5-1", "Claude Mythos 5.1"),
    ("claude-fable-5-2", "Claude Fable 5.2"),
];
pub(super) fn anthropic_subscription_catalog(
    probe: &Probe,
    status: &mut ProviderStatus,
    stale: Option<&[ModelEntry]>,
) -> Option<Vec<ModelEntry>> {
    if probe.id != "anthropic"
        || !probe
            .token
            .as_deref()
            .is_some_and(crate::llm::anthropic::subscription_token)
    {
        return None;
    }
    let mut models = stale
        .unwrap_or_default()
        .iter()
        .filter(|entry| {
            entry
                .selection
                .protocol
                .is_none_or(|p| p == ApiProtocol::Anthropic)
        })
        .take(MAX_MODELS)
        .cloned()
        .collect::<Vec<_>>();
    if models.is_empty() {
        models = ANTHROPIC_SUBSCRIPTION_SEEDS
            .iter()
            .map(|(id, label)| {
                let selection = ModelSelection {
                    provider: "anthropic".into(),
                    model: (*id).into(),
                    base_url: Some(crate::llm::anthropic::BASE_URL.into()),
                    context_window: Some(1_000_000),
                    ..Default::default()
                };
                ModelEntry {
                    // The seeds carry no metadata of their own; their bundled records do.
                    metadata: bundled::complete_capabilities(&selection, ModelMetadata::default()),
                    selection,
                    label: (*label).into(),
                    source: "Claude subscription catalog (inference verifies model access)".into(),
                    available: true,
                }
            })
            .collect();
    }
    for model in &mut models {
        model.selection.provider = "anthropic".into();
        model.selection.base_url = Some(crate::llm::anthropic::BASE_URL.into());
        model.available = true;
        model.source =
            "Claude subscription catalog (cached; inference verifies model access)".into();
    }
    status.state = "cached".into();
    status.detail = format!(
        "Claude OAuth is signed in; live model discovery failed ({}). Cached or bundled models remain selectable; inference verifies model access.",
        status.detail
    );
    status.models = models.len();
    Some(models)
}
/// Signed-in OAuth grants offer their provider's bundled rows. So does a provider whose credential
/// the request path resolves without a grant: its environment token (`COPILOT_GITHUB_TOKEN`,
/// `CURSOR_API_KEY`, `GITLAB_TOKEN`, ...) or a key saved for its base URL, as `resolve_credential`
/// reads for the endpoint `Config::selection_endpoint` builds from the provider's `key_env`.
pub(super) fn oauth_catalog(
    user_dir: &Path,
    probed: &[(String, ProviderSpec)],
    saved: &BTreeSet<String>,
    is_set: impl Fn(&str) -> bool,
) -> Vec<(ProviderStatus, Vec<ModelEntry>)> {
    crate::llm::oauth::flows()
        .filter(|flow| !probed.iter().any(|(id, _)| id == flow.id))
        .filter_map(|flow| {
            let provider = builtin_provider(flow.id)?;
            let signed = crate::llm::oauth::signed_in(user_dir, flow.id);
            // The variable the request path reads: the first of the provider's names that is set.
            // Templated URLs (Snowflake, Cloudflare) need their account configured first.
            let env = provider.key_env(&is_set).filter(|key| is_set(key));
            let keyed = !signed
                && !provider.base_url.contains('<')
                && (env.is_some() || saved.contains(provider.base_url.trim_end_matches('/')));
            // A grant that routes by its own identifiers names that route; the template stays otherwise.
            let base = crate::llm::oauth::grant_route(user_dir, flow.id)
                .unwrap_or_else(|| provider.base_url.clone());
            let models: Vec<ModelEntry> = if signed || keyed {
                bundled_models(flow.id)
                    .into_iter()
                    .map(|model| ModelEntry {
                        selection: ModelSelection {
                            provider: flow.id.into(),
                            model: model.id.clone(),
                            base_url: Some(base.clone()),
                            protocol: Some(provider.protocol),
                            context_window: model.context_window,
                            ..Default::default()
                        },
                        label: model.id.clone(),
                        source: format!("{} bundled catalog", flow.name),
                        available: true,
                        metadata: model.metadata(),
                    })
                    .collect()
            } else {
                Vec::new()
            };
            let status = ProviderStatus {
                id: flow.id.into(),
                label: provider.label.clone(),
                base_url: Some(base),
                state: if signed || keyed {
                    "cached"
                } else {
                    "auth-required"
                }
                .into(),
                detail: match (signed, keyed, env) {
                    (true, ..) => {
                        "Signed in; models from the bundled catalog, verified at first request"
                            .into()
                    }
                    (false, true, Some(variable)) => format!(
                        "Using {variable}; models from the bundled catalog, verified at first request"
                    ),
                    (false, true, None) => {
                        "Using the saved key; models from the bundled catalog, verified at first request"
                            .into()
                    }
                    (false, false, _) => "Sign in to use this subscription".into(),
                },
                models: models.len(),
            };
            Some((status, models))
        })
        .collect()
}
