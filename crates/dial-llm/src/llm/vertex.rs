//! Google Vertex AI GenerateContent and Anthropic Messages transports.
use super::profiles::ModelProfile;
use super::transports::{OnText, Route, Wire};
use super::{Chat, Endpoint, Interrupted, Reply, StreamEvent};
use crate::url::percent_encode;
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

const GLOBAL_HOST: &str = "aiplatform.googleapis.com";
/// Multi-region hosts are `aiplatform.{us,eu}.rep.googleapis.com` for locations `us` / `eu`
/// (https://docs.cloud.google.com/gemini-enterprise-agent-platform/resources/locations).
const MULTI_REGIONS: [&str; 2] = ["us", "eu"];
/// Vertex priority pay-as-you-go travels as this header, not a body `serviceTier`.
const SHARED_REQUEST_TYPE: &str = "X-Vertex-AI-LLM-Shared-Request-Type";

/// Environment lookup; injectable so resolution is testable without mutating process state.
type Env<'a> = &'a dyn Fn(&str) -> Option<String>;
fn process_env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
}

/// The location a Vertex AI host serves: `global` for the global host, the region of a
/// `{region}-aiplatform` host, or `us` / `eu` for a multi-region `aiplatform.{loc}.rep` host.
/// `None` for any other host.
pub(super) fn host_location(host: &str) -> Option<&str> {
    if host == GLOBAL_HOST {
        return Some("global");
    }
    if let Some(loc) = host
        .strip_prefix("aiplatform.")
        .and_then(|rest| rest.strip_suffix(".rep.googleapis.com"))
    {
        return MULTI_REGIONS.contains(&loc).then_some(loc);
    }
    host.strip_suffix("-aiplatform.googleapis.com")
        .filter(|loc| !loc.is_empty())
}

/// The Vertex AI host serving `location`.
fn location_host(location: &str) -> String {
    if location == "global" {
        GLOBAL_HOST.into()
    } else if MULTI_REGIONS.contains(&location) {
        format!("aiplatform.{location}.rep.googleapis.com")
    } else {
        format!("{location}-aiplatform.googleapis.com")
    }
}

/// The base URL's host decides the location when it is a Vertex AI host (global, regional or
/// multi-region). Otherwise the first configured location variable, then `us-central1`.
fn location(base_url: &str, env: Env<'_>) -> String {
    if let Some(loc) = super::host_of(base_url).as_deref().and_then(host_location) {
        return loc.to_owned();
    }
    [
        "GOOGLE_VERTEX_LOCATION",
        "GOOGLE_CLOUD_LOCATION",
        "VERTEX_LOCATION",
        "CLOUDSDK_COMPUTE_REGION",
    ]
    .into_iter()
    .find_map(env)
    .unwrap_or_else(|| "us-central1".into())
}
fn project(
    project_id: Option<&str>,
    env: Env<'_>,
    adc: impl FnOnce() -> Result<String>,
) -> Result<String> {
    if let Some(p) = project_id.filter(|p| !p.is_empty()) {
        return Ok(p.into());
    }
    ["GOOGLE_CLOUD_PROJECT", "GCP_PROJECT", "GCLOUD_PROJECT"]
        .into_iter()
        .find_map(env)
        .map_or_else(adc, Ok)
        .context("Vertex requires GOOGLE_CLOUD_PROJECT (or GCP_PROJECT/GCLOUD_PROJECT), an ADC project_id or an OAuth grant project")
}
fn base(base_url: &str, location: &str) -> String {
    if base_url.contains("aiplatform.googleapis.com")
        || super::host_of(base_url)
            .as_deref()
            .and_then(host_location)
            .is_some()
    {
        base_url.trim_end_matches('/').into()
    } else {
        format!("https://{}", location_host(location))
    }
}
fn vertex_url(
    route: &Route<'_>,
    env: Env<'_>,
    adc: impl FnOnce() -> Result<String>,
    publisher: &str,
    suffix: &str,
) -> Result<String> {
    let loc = location(route.base_url, env);
    Ok(format!(
        "{}/v1/projects/{}/locations/{}/publishers/{publisher}/models/{}:{suffix}",
        base(route.base_url, &loc),
        percent_encode(&project(route.project_id, env, adc)?),
        percent_encode(&loc),
        percent_encode(route.model)
    ))
}
/// Google API keys (`AIza…`) and Vertex express-mode bound keys (`AQ.…`) authenticate with
/// `x-goog-api-key` on the project-less publisher path; anything else is an OAuth bearer. Google
/// documents no key format, so this prefix test is a heuristic.
fn express_key<'a>(route: &Route<'a>) -> Option<&'a str> {
    route
        .auth
        .filter(|key| key.starts_with("AIza") || key.starts_with("AQ."))
}
/// Express mode always uses the global endpoint without project or location: "endpoints … use
/// the global endpoint `aiplatform.googleapis.com` and don't include `projects` or `locations`"
/// (https://docs.cloud.google.com/gemini-enterprise-agent-platform/reference/express-mode/api-reference).
fn express_url(route: &Route<'_>) -> String {
    format!(
        "https://{GLOBAL_HOST}/v1/publishers/google/models/{}:streamGenerateContent?alt=sse",
        percent_encode(route.model)
    )
}

/// Bearer request headers and the stable, non-secret credential identity that owns native
/// replay. The rotating token itself never feeds the replay scope.
struct Bearer {
    headers: Vec<(String, String)>,
    account: String,
}
fn bearer(
    route: &Route<'_>,
    env: Env<'_>,
    token: impl FnOnce() -> Result<(String, String)>,
    quota_project: impl FnOnce() -> Option<String>,
) -> Result<Bearer> {
    let mut headers: Vec<(String, String)> = route
        .headers
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    let (token, source) = match route.auth {
        Some(token) => (
            token.to_owned(),
            route
                .account_id
                .map_or_else(|| "configured".to_owned(), |id| format!("oauth:{id}")),
        ),
        None => token()?,
    };
    headers.push(("Authorization".into(), format!("Bearer {token}")));
    if let Some(project) = env("GOOGLE_CLOUD_QUOTA_PROJECT")
        .or_else(|| env("GOOGLE_CLOUD_QUOTA_PROJECT_ID"))
        .or_else(quota_project)
    {
        headers.push(("x-goog-user-project".into(), project));
    }
    Ok(Bearer {
        headers,
        account: format!("vertex:{source}"),
    })
}
fn adc_bearer(route: &Route<'_>, interrupt: &Arc<AtomicBool>) -> Result<Bearer> {
    bearer(
        route,
        &process_env,
        || super::vertex_adc::access_token(interrupt),
        super::vertex_adc::quota_project_id,
    )
}
fn priority_header(headers: &mut Vec<(String, String)>, profile: Option<&ModelProfile>) {
    if profile.and_then(|p| p.request_tiers.service_tier_for(&p.provider)) == Some("priority") {
        headers.push((SHARED_REQUEST_TYPE.into(), "priority".into()));
    }
}
pub(super) fn exchange_gemini(
    route: &Route<'_>,
    req: &Chat,
    timeout: u64,
    on_text: OnText<'_, '_>,
    interrupt: Arc<AtomicBool>,
    profile: Option<&ModelProfile>,
    on_event: &mut dyn FnMut(&StreamEvent) -> bool,
) -> Result<Reply> {
    if interrupt.load(Ordering::SeqCst) {
        return Err(Interrupted.into());
    }
    let (url, mut owned, auth, account) = match express_key(route) {
        Some(key) => {
            let headers = route
                .headers
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect();
            (express_url(route), headers, Some(key), None)
        }
        None => {
            let url = vertex_url(
                route,
                &process_env,
                super::vertex_adc::project_id,
                "google",
                "streamGenerateContent",
            )? + "?alt=sse";
            let Bearer { headers, account } = adc_bearer(route, &interrupt)?;
            (url, headers, None, Some(account))
        }
    };
    priority_header(&mut owned, profile);
    let headers: Vec<(&str, &str)> = owned
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let endpoint = Endpoint {
        url: &url,
        auth,
        model: route.model,
        headers: &headers,
    };
    super::gemini::exchange_owned(
        endpoint,
        account.as_deref(),
        req,
        super::Limits {
            timeout_secs: timeout,
            interrupt,
        },
        on_text,
        profile,
        on_event,
    )
}
/// Streaming requests use `:streamRawPredict` (SSE); `stream:false` requests use `:rawPredict`.
fn anthropic_method(streaming: bool) -> &'static str {
    if streaming {
        "streamRawPredict"
    } else {
        "rawPredict"
    }
}
pub(super) fn exchange_anthropic(
    route: &Route<'_>,
    req: &Chat,
    timeout: u64,
    on_text: OnText<'_, '_>,
    interrupt: Arc<AtomicBool>,
    profile: Option<&ModelProfile>,
    on_event: &mut dyn FnMut(&StreamEvent) -> bool,
) -> Result<Reply> {
    if interrupt.load(Ordering::SeqCst) {
        return Err(Interrupted.into());
    }
    if express_key(route).is_some() {
        bail!(
            "Vertex AI express-mode API keys serve Gemini models only; use Application Default Credentials or an access token for Claude on Vertex"
        );
    }
    // The Messages body's `stream` follows whether a text callback is attached.
    let url = vertex_url(
        route,
        &process_env,
        super::vertex_adc::project_id,
        "anthropic",
        anthropic_method(on_text.is_some()),
    )?;
    // The API version travels in the body (`anthropic_version`), not an extra header.
    let owned = adc_bearer(route, &interrupt)?.headers;
    let headers: Vec<(&str, &str)> = owned
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let endpoint = Endpoint {
        url: &url,
        auth: None,
        model: route.model,
        headers: &headers,
    };
    let shape = &|body: &mut Value| -> Result<()> {
        body.as_object_mut()
            .context("Anthropic request body must be object")?
            .remove("model");
        body["anthropic_version"] = json!("vertex-2023-10-16");
        Ok(())
    };
    super::transports::exchange_wire(
        super::transports::WireRequest {
            wire: Wire::Anthropic,
            endpoint,
            req,
            limits: super::Limits {
                timeout_secs: timeout,
                interrupt,
            },
            profile,
        },
        on_text,
        on_event,
        Some(shape),
    )
}

#[cfg(test)]
mod tests;
