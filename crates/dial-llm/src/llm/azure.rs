//! Azure OpenAI Responses endpoint adapter.
use super::profiles::ModelProfile;
use super::transports::{OnText, Route, Wire};
use super::{Chat, Interrupted, Reply, StreamEvent};
use crate::url::percent_encode;
use anyhow::{Result, ensure};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

/// The endpoint base: the configured base URL, else `AZURE_OPENAI_BASE_URL`, else the resource
/// named by `AZURE_OPENAI_RESOURCE_NAME` (the Azure OpenAI SDK's own fallbacks).
fn base(configured: &str, env: &dyn Fn(&str) -> Option<String>) -> Result<String> {
    let present =
        |value: Option<String>| value.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty());
    if let Some(base) = present(Some(configured.to_owned())) {
        return Ok(base);
    }
    if let Some(base) = present(env("AZURE_OPENAI_BASE_URL")) {
        return Ok(base);
    }
    let resource = present(env("AZURE_OPENAI_RESOURCE_NAME")).ok_or_else(|| {
        anyhow::anyhow!(
            "Azure endpoint needs a base URL; set it, AZURE_OPENAI_BASE_URL or AZURE_OPENAI_RESOURCE_NAME"
        )
    })?;
    ensure!(
        resource
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-'),
        "AZURE_OPENAI_RESOURCE_NAME must be an Azure resource name"
    );
    Ok(format!("https://{resource}.openai.azure.com/openai/v1"))
}

fn url(base: &str, version: Option<String>) -> Result<String> {
    super::provider::endpoint_url(base, true)?;
    ensure!(
        !base.contains('#'),
        "Azure endpoint must not contain a fragment"
    );
    let base = base.trim_end_matches('/');
    let path = if base.ends_with("/openai/v1") {
        "/responses"
    } else if base.ends_with("/openai") {
        "/v1/responses"
    } else {
        "/openai/v1/responses"
    };
    let version = version
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| "v1".into());
    Ok(format!(
        "{base}{path}?api-version={}",
        percent_encode(&version)
    ))
}

/// The environment-supplied base for an Azure Responses endpoint that has no base URL of its own:
/// `None` for other protocols or a configured URL. Configuration resolves provider endpoints
/// through this so the SDK fallbacks reach validation and routing, not only the transport.
pub(crate) fn fallback_base_url(
    protocol: super::model_config::ApiProtocol,
    configured: &str,
    env: &dyn Fn(&str) -> Option<String>,
) -> Option<Result<String>> {
    (protocol == super::model_config::ApiProtocol::AzureResponses && configured.trim().is_empty())
        .then(|| base("", env))
}

pub(crate) fn env_var(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

/// `AZURE_OPENAI_API_KEY` when the endpoint has no credential of its own and its headers carry
/// none (`api-key` or `Authorization`, for example an Entra ID token).
fn credential_fallback(
    auth: Option<&str>,
    headers: &[(&str, &str)],
    env: &dyn Fn(&str) -> Option<String>,
) -> Option<String> {
    let carries_own = auth.is_some()
        || headers.iter().any(|(name, _)| {
            name.eq_ignore_ascii_case("api-key") || name.eq_ignore_ascii_case("authorization")
        });
    if carries_own {
        return None;
    }
    env("AZURE_OPENAI_API_KEY").filter(|key| !key.trim().is_empty())
}

pub(super) fn exchange(
    route: &Route<'_>,
    req: &Chat,
    timeout_secs: u64,
    on_text: OnText<'_, '_>,
    interrupt: Arc<AtomicBool>,
    profile: Option<&ModelProfile>,
    on_event: &mut dyn FnMut(&StreamEvent) -> bool,
) -> Result<Reply> {
    if interrupt.load(Ordering::SeqCst) {
        return Err(Interrupted.into());
    }
    let url = url(
        &base(route.base_url, &env_var)?,
        env_var("AZURE_OPENAI_API_VERSION"),
    )?;
    let mut headers = route.headers.to_vec();
    let env_key = credential_fallback(route.auth, route.headers, &env_var);
    if let Some(auth) = route.auth.or(env_key.as_deref()) {
        ensure!(!auth.is_empty(), "Azure credential is empty");
        headers.push(("api-key", auth));
    }
    let endpoint = super::Endpoint {
        url: &url,
        auth: None,
        model: route.model,
        headers: &headers,
    };
    super::transports::exchange_wire(
        super::transports::WireRequest {
            wire: Wire::Responses,
            endpoint,
            req,
            limits: super::Limits {
                timeout_secs,
                interrupt,
            },
            profile,
        },
        on_text,
        on_event,
        None,
    )
}

#[cfg(test)]
mod tests;
