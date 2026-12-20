//! GitHub Copilot transport. Copilot's `/models` listing carries no wire field, so the model id
//! picks the route: Claude ids use Anthropic Messages (`{base}/v1/messages`), the reviewed
//! Responses roster uses `{base}/responses`, and everything else uses chat completions. Every
//! route carries the Copilot identity headers plus the per-request initiator and vision headers.
use super::model_config::ApiProtocol;
use super::profiles::ModelProfile;
use super::transports::{self, Route, Wire};
use super::{Chat, Reply, StreamEvent};
use anyhow::Result;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, atomic::AtomicBool};

/// Copilot CLI identity sent on every API route; `Copilot-Integration-Id` is chosen per request.
const COPILOT_HEADERS: [(&str, &str); 5] = [
    ("User-Agent", "copilot/1.0.82"),
    ("Editor-Version", "copilot/1.0.82"),
    ("Copilot-Harness-Id", "copilot-sdk"),
    ("Openai-Intent", "conversation-agent"),
    ("X-GitHub-Api-Version", "2026-08-01"),
];
/// Chat-surface identity: the default, because some Business organizations block the CLI identity.
pub(crate) const CHAT_INTEGRATION_ID: &str = "copilot-chat";
/// Copilot CLI identity: retried once when an organization denies the chat identity.
pub(crate) const CLI_INTEGRATION_ID: &str = "copilot-developer-cli";
const INTEGRATION_ID_HEADER: &str = "Copilot-Integration-Id";
/// Header names Dial owns on this route; operator copies are replaced, never duplicated.
const MANAGED_HEADERS: [&str; 9] = [
    "user-agent",
    "editor-version",
    "copilot-integration-id",
    "copilot-harness-id",
    "openai-intent",
    "x-github-api-version",
    "x-initiator",
    "x-interaction-type",
    "copilot-vision-request",
];
/// Bound on the learned per-credential identity cache; a lost entry costs one retry.
const WORKING_IDENTITY_LIMIT: usize = 50;

/// Integration id that last cleared the identity gate, per credential and endpoint.
static WORKING_IDENTITY: LazyLock<Mutex<HashMap<String, &'static str>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CopilotWire {
    Anthropic,
    Responses,
    Completions,
}

pub(super) fn exchange(
    route: &Route<'_>,
    req: &Chat,
    timeout_secs: u64,
    on_text: transports::OnText<'_, '_>,
    interrupt: Arc<AtomicBool>,
    profile: Option<&ModelProfile>,
    on_event: &mut dyn FnMut(&StreamEvent) -> bool,
) -> Result<Reply> {
    debug_assert_eq!(route.protocol, ApiProtocol::Copilot);
    let wire = copilot_wire(route.model);
    let url = copilot_url(route.base_url, wire);
    let explicit = explicit_integration_id(route.headers)
        .or_else(|| normalize_integration_id(std::env::var("COPILOT_INTEGRATION_ID").ok()));
    let cache_key = route.auth.map(|token| identity_cache_key(token, &url));
    let cached = cache_key.as_deref().and_then(cached_identity);
    let first = explicit
        .clone()
        .or_else(|| cached.map(str::to_owned))
        .unwrap_or_else(|| CHAT_INTEGRATION_ID.to_owned());
    let dynamic = dynamic_headers(route.headers, &req.messages);
    let mut send = |integration_id: &str| {
        let bearer = route.auth.map(|token| format!("Bearer {token}"));
        let mut headers: Vec<(&str, &str)> = route
            .headers
            .iter()
            .filter(|(name, _)| !is_managed(name))
            .copied()
            .collect();
        headers.extend(COPILOT_HEADERS);
        headers.push((INTEGRATION_ID_HEADER, integration_id));
        headers.extend(dynamic.iter().map(|(k, v)| (*k, v.as_str())));
        // Copilot's Messages proxy takes the same bearer as its OpenAI routes, not `x-api-key`.
        let auth = match (wire, bearer.as_deref()) {
            (CopilotWire::Anthropic, Some(bearer)) => {
                headers.push(("Authorization", bearer));
                None
            }
            _ => route.auth,
        };
        transports::exchange_wire(
            transports::WireRequest {
                wire: match wire {
                    CopilotWire::Anthropic => Wire::Anthropic,
                    CopilotWire::Responses => Wire::Responses,
                    CopilotWire::Completions => Wire::ChatCompletions,
                },
                endpoint: super::Endpoint {
                    url: &url,
                    auth,
                    model: route.model,
                    headers: &headers,
                },
                req,
                limits: super::Limits {
                    timeout_secs,
                    interrupt: Arc::clone(&interrupt),
                },
                profile,
            },
            &mut *on_text,
            &mut *on_event,
            None,
        )
    };
    let result = match send(&first) {
        // An identity denial is an HTTP status, so nothing was streamed: reissue once with the
        // other surface. An explicit identity is never second-guessed.
        Err(error) if explicit.is_none() && identity_denied(&error) => {
            let retry_id = if first == CHAT_INTEGRATION_ID {
                Some(CLI_INTEGRATION_ID)
            } else if cached == Some(CLI_INTEGRATION_ID) {
                Some(CHAT_INTEGRATION_ID)
            } else {
                None
            };
            match retry_id {
                Some(retry_id) => {
                    let retried = send(retry_id);
                    if let Some(key) = &cache_key {
                        remember_identity(key, retried.is_ok().then_some(retry_id));
                    }
                    retried
                }
                None => Err(error),
            }
        }
        other => other,
    };
    result.map_err(|error| {
        if error.downcast_ref::<super::HttpError>().is_some_and(|http| {
            http.status == 400 && http_message(http).contains("the requested model is not supported")
        }) {
            error.context(format!(
                "GitHub Copilot rejected model {:?}. The model may be disabled by your account's model policy or unavailable on your plan. Enable it in GitHub Copilot's model settings (an organization administrator may need to allow it), or choose an enabled model in /models. Dial does not accept model terms or enable billing policies automatically",
                route.model
            ))
        } else {
            error
        }
    })
}

/// Select the request protocol by model id.
fn copilot_wire(model: &str) -> CopilotWire {
    const CLAUDE: [&str; 5] = [
        "claude-haiku-",
        "claude-sonnet-",
        "claude-opus-",
        "claude-fable-",
        "claude-mythos-",
    ];
    const RESPONSES_PREFIXES: [&str; 4] = ["gpt-5", "gpt-6", "oswe", "mai-"];
    // Copilot serves grok-4.6 and its 1M variant only through /responses.
    const RESPONSES_EXACT: [&str; 3] = ["grok-4.5", "grok-4.6", "grok-4.6-1m"];
    if CLAUDE.iter().any(|prefix| model.starts_with(prefix)) {
        CopilotWire::Anthropic
    } else if RESPONSES_EXACT.contains(&model)
        || RESPONSES_PREFIXES
            .iter()
            .any(|prefix| model.starts_with(prefix))
    {
        CopilotWire::Responses
    } else {
        CopilotWire::Completions
    }
}

fn copilot_url(base: &str, wire: CopilotWire) -> String {
    let base = base.trim_end_matches('/');
    let root = base
        .strip_suffix("/chat/completions")
        .or_else(|| base.strip_suffix("/v1/messages"))
        .or_else(|| base.strip_suffix("/responses"))
        .unwrap_or(base);
    match wire {
        CopilotWire::Anthropic => format!("{root}/v1/messages"),
        CopilotWire::Responses => format!("{root}/responses"),
        CopilotWire::Completions => format!("{root}/chat/completions"),
    }
}

fn is_managed(name: &str) -> bool {
    MANAGED_HEADERS
        .iter()
        .any(|managed| name.eq_ignore_ascii_case(managed))
}

/// `X-Initiator`, `X-Interaction-Type` and, when the conversation holds images,
/// `Copilot-Vision-Request`. A caller `X-Initiator` of `user`/`agent` wins over inference.
fn dynamic_headers(headers: &[(&str, &str)], messages: &[Value]) -> Vec<(&'static str, String)> {
    let initiator = initiator_override(headers).unwrap_or_else(|| infer_initiator(messages));
    let mut out = vec![
        ("X-Initiator", initiator.to_owned()),
        ("X-Interaction-Type", format!("conversation-{initiator}")),
    ];
    if has_vision_input(messages) {
        out.push(("Copilot-Vision-Request", "true".to_owned()));
    }
    out
}

fn initiator_override(headers: &[(&str, &str)]) -> Option<&'static str> {
    headers
        .iter()
        .filter(|(name, _)| name.eq_ignore_ascii_case("x-initiator"))
        .filter_map(
            |(_, value)| match value.trim().to_ascii_lowercase().as_str() {
                "user" => Some("user"),
                "agent" => Some("agent"),
                _ => None,
            },
        )
        .next_back()
}

/// A request continuing after the model (a tool result, an assistant prefill) is agent-initiated;
/// a fresh user turn is user-initiated. Copilot bills premium requests by this header.
fn infer_initiator(messages: &[Value]) -> &'static str {
    let Some(last) = messages.last() else {
        return "user";
    };
    if let Some(attribution) = last["attribution"].as_str() {
        match attribution.trim().to_ascii_lowercase().as_str() {
            "user" => return "user",
            "agent" => return "agent",
            _ => {}
        }
    }
    match last["role"].as_str() {
        None | Some("user")
            if !last["content"]
                .as_array()
                .and_then(|parts| parts.last())
                .is_some_and(|part| part["type"] == "tool_result") =>
        {
            "user"
        }
        _ => "agent",
    }
}

fn has_vision_input(messages: &[Value]) -> bool {
    messages.iter().any(|message| {
        matches!(message["role"].as_str(), Some("user" | "tool"))
            && message["content"].as_array().is_some_and(|parts| {
                parts.iter().any(|part| {
                    matches!(
                        part["type"].as_str(),
                        Some("image_url" | "image" | "input_image")
                    )
                })
            })
    })
}

fn normalize_integration_id(value: Option<impl AsRef<str>>) -> Option<String> {
    let value = value?;
    let trimmed = value.as_ref().trim();
    (!trimmed.is_empty() && !trimmed.contains(['\r', '\n'])).then(|| trimmed.to_owned())
}

fn explicit_integration_id(headers: &[(&str, &str)]) -> Option<String> {
    normalize_integration_id(
        headers
            .iter()
            .rev()
            .find(|(name, _)| name.eq_ignore_ascii_case(INTEGRATION_ID_HEADER))
            .map(|(_, value)| *value),
    )
}

/// HTTP 403, or HTTP 400 `model_not_supported`: the organization refused this client identity.
fn identity_denied(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<super::HttpError>()
        .is_some_and(|http| {
            let message = http_message(http);
            http.status == 403
                || (http.status == 400
                    && (message.contains("model_not_supported")
                        || message.contains("the requested model is not supported")))
        })
}

fn http_message(http: &super::HttpError) -> String {
    http.to_string().to_ascii_lowercase()
}

/// Hashed so the bearer never sits in the map; the endpoint keeps two hosts' policies apart.
fn identity_cache_key(token: &str, url: &str) -> String {
    let mut digest = Sha256::new();
    digest.update(token.as_bytes());
    digest.update([0]);
    digest.update(url.to_ascii_lowercase().as_bytes());
    digest
        .finalize()
        .iter()
        .take(16)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn cached_identity(key: &str) -> Option<&'static str> {
    WORKING_IDENTITY
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(key)
        .copied()
}

/// Records the identity a successful retry proved, or forgets the entry after a failed retry.
fn remember_identity(key: &str, working: Option<&'static str>) {
    let mut cache = WORKING_IDENTITY
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    match working {
        Some(id) => {
            if cache.len() >= WORKING_IDENTITY_LIMIT && !cache.contains_key(key) {
                cache.clear();
            }
            cache.insert(key.to_owned(), id);
        }
        None => {
            cache.remove(key);
        }
    }
}

#[cfg(test)]
mod tests;
