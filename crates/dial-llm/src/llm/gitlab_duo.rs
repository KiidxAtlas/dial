//! GitLab Duo AI Gateway proxy transport. A GitLab token buys a short-lived direct-access
//! token and routing headers, cached per credential; each model then routes to the gateway's
//! Anthropic proxy (Claude), OpenAI Responses proxy (Codex) or OpenAI chat-completions proxy
//! (other GPT models), with Duo's `duo-chat-*` aliases translated to the upstream model id the
//! gateway allow-lists.
use super::model_config::ApiProtocol;
use super::profiles::ModelProfile;
use super::transports::{self, Route, Wire};
use super::{Chat, Reply, StreamEvent};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, atomic::AtomicBool};
use std::time::{Duration, Instant};

const DIRECT_ACCESS_URL: &str = "https://gitlab.com/api/v4/ai/third_party_agents/direct_access";
/// Direct-access tokens are reused for this long; GitLab issues them for longer.
const DIRECT_ACCESS_TTL: Duration = Duration::from_secs(25 * 60);
const DIRECT_ACCESS_CACHE_LIMIT: usize = 32;
const PROXY_SEGMENT: &str = "/ai/v1/proxy";

/// Duo alias → upstream model id.
const MODEL_ALIASES: [(&str, &str); 10] = [
    ("duo-chat-opus-4-6", "claude-opus-4-6"),
    ("duo-chat-sonnet-4-6", "claude-sonnet-4-6"),
    ("duo-chat-opus-4-5", "claude-opus-4-5-20251101"),
    ("duo-chat-sonnet-4-5", "claude-sonnet-4-5-20250929"),
    ("duo-chat-haiku-4-5", "claude-haiku-4-5-20251001"),
    ("duo-chat-gpt-5-1", "gpt-5.1-2025-11-13"),
    ("duo-chat-gpt-5-2", "gpt-5.2-2025-12-11"),
    ("duo-chat-gpt-5-mini", "gpt-5-mini-2025-08-07"),
    ("duo-chat-gpt-5-codex", "gpt-5-codex"),
    ("duo-chat-gpt-5-2-codex", "gpt-5.2-codex"),
];

#[derive(Clone)]
struct DirectAccess {
    token: String,
    headers: Vec<(String, String)>,
    expires: Instant,
}

/// Keyed by a hash of the GitLab credential, so the credential never sits in the map.
static DIRECT_ACCESS: LazyLock<Mutex<HashMap<String, DirectAccess>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DuoWire {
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
    exchange_at(
        DIRECT_ACCESS_URL,
        route,
        req,
        super::Limits {
            timeout_secs,
            interrupt,
        },
        on_text,
        profile,
        on_event,
    )
}

fn exchange_at(
    direct_access_url: &str,
    route: &Route<'_>,
    req: &Chat,
    limits: super::Limits,
    on_text: transports::OnText<'_, '_>,
    profile: Option<&ModelProfile>,
    on_event: &mut dyn FnMut(&StreamEvent) -> bool,
) -> Result<Reply> {
    ensure!(
        route.protocol == ApiProtocol::GitlabDuo,
        "invalid GitLab Duo route"
    );
    let token = route
        .auth
        .context("GitLab Duo requires an OAuth or GITLAB_TOKEN credential")?;
    let super::Limits {
        timeout_secs,
        interrupt,
    } = limits;
    let cache_key = credential_key(token, direct_access_url);
    let access = match cached_access(&cache_key) {
        Some(access) => access,
        None => {
            let access = fetch_direct_access(
                direct_access_url,
                token,
                timeout_secs,
                Arc::clone(&interrupt),
            )?;
            store_access(&cache_key, access.clone());
            access
        }
    };
    let (wire, upstream) = duo_route(route.model);
    let bearer = format!("Bearer {}", access.token);
    let mut headers: Vec<(&str, &str)> = route.headers.to_vec();
    headers.extend(access.headers.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    // The gateway authenticates every proxy with the direct-access bearer, the Anthropic one
    // included, so it is never sent as `x-api-key`.
    let auth = if wire == DuoWire::Anthropic {
        headers.push(("Authorization", bearer.as_str()));
        None
    } else {
        Some(access.token.as_str())
    };
    let url = gateway_url(route.base_url, wire);
    let result = transports::exchange_wire(
        transports::WireRequest {
            wire: match wire {
                DuoWire::Anthropic => Wire::Anthropic,
                DuoWire::Responses => Wire::Responses,
                DuoWire::Completions => Wire::ChatCompletions,
            },
            endpoint: super::Endpoint {
                url: &url,
                auth,
                model: upstream,
                headers: &headers,
            },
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
    );
    // A gateway refusal of the cached token must not repeat for the rest of its TTL.
    if let Err(error) = &result
        && error
            .downcast_ref::<super::HttpError>()
            .is_some_and(|http| http.status == 401)
    {
        forget_access(&cache_key);
    }
    result
}

fn fetch_direct_access(
    url: &str,
    token: &str,
    timeout_secs: u64,
    interrupt: Arc<AtomicBool>,
) -> Result<DirectAccess> {
    let mut response = super::send_with_headers(
        url,
        Some(token),
        &json!({"feature_flags":{"DuoAgentPlatformNext":true}}),
        timeout_secs,
        None,
        Some(interrupt),
        &[],
    )?;
    super::check_http_status(&mut response, Some(token), None)?;
    let bytes = super::read_bounded(response.body_mut().as_reader(), super::MAX_RESPONSE_BYTES)?;
    ensure!(
        !bytes.truncated,
        "GitLab Duo direct-access response exceeded the configured limit"
    );
    let data: Value = serde_json::from_slice(&bytes.data)
        .context("GitLab Duo returned invalid direct-access JSON")?;
    parse_direct_access(&data)
}

fn parse_direct_access(data: &Value) -> Result<DirectAccess> {
    let token = data["token"]
        .as_str()
        .context("GitLab Duo direct-access response omitted token")?;
    ensure!(
        !token.is_empty(),
        "GitLab Duo direct-access response returned an empty token"
    );
    let headers = data["headers"]
        .as_object()
        .context("GitLab Duo direct-access response omitted headers")?
        .iter()
        .filter_map(|(k, v)| v.as_str().map(|value| (k.clone(), value.to_owned())))
        .collect();
    Ok(DirectAccess {
        token: token.to_owned(),
        headers,
        expires: Instant::now() + DIRECT_ACCESS_TTL,
    })
}

fn credential_key(token: &str, direct_access_url: &str) -> String {
    let mut digest = Sha256::new();
    digest.update(token.as_bytes());
    digest.update([0]);
    digest.update(direct_access_url.as_bytes());
    digest
        .finalize()
        .iter()
        .take(16)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn cache() -> std::sync::MutexGuard<'static, HashMap<String, DirectAccess>> {
    DIRECT_ACCESS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn cached_access(key: &str) -> Option<DirectAccess> {
    let mut cache = cache();
    match cache.get(key) {
        Some(access) if access.expires > Instant::now() => Some(access.clone()),
        Some(_) => {
            cache.remove(key);
            None
        }
        None => None,
    }
}

fn store_access(key: &str, access: DirectAccess) {
    let mut cache = cache();
    let now = Instant::now();
    cache.retain(|_, entry| entry.expires > now);
    if cache.len() >= DIRECT_ACCESS_CACHE_LIMIT {
        cache.clear();
    }
    cache.insert(key.to_owned(), access);
}

fn forget_access(key: &str) {
    cache().remove(key);
}

/// Wire and upstream model id for a Duo model.
fn duo_route(model: &str) -> (DuoWire, &str) {
    const ANTHROPIC_PREFIXES: [&str; 6] = [
        "duo-chat-opus-",
        "duo-chat-sonnet-",
        "duo-chat-haiku-",
        "claude-opus-",
        "claude-sonnet-",
        "claude-haiku-",
    ];
    const RESPONSES: [&str; 4] = [
        "duo-chat-gpt-5-codex",
        "duo-chat-gpt-5-2-codex",
        "gpt-5-codex",
        "gpt-5.2-codex",
    ];
    let wire = if ANTHROPIC_PREFIXES
        .iter()
        .any(|prefix| model.starts_with(prefix))
    {
        DuoWire::Anthropic
    } else if RESPONSES.contains(&model) {
        DuoWire::Responses
    } else {
        DuoWire::Completions
    };
    let upstream = MODEL_ALIASES
        .iter()
        .find(|(alias, _)| *alias == model)
        .map_or(model, |(_, upstream)| upstream);
    (wire, upstream)
}

/// The gateway's proxy root from the configured Anthropic proxy base (or a bare gateway host).
fn proxy_root(base: &str) -> String {
    let base = base.trim_end_matches('/');
    let base = base
        .strip_suffix("/v1/messages")
        .or_else(|| base.strip_suffix("/messages"))
        .unwrap_or(base)
        .trim_end_matches('/');
    if let Some(root) = base.strip_suffix("/anthropic")
        && root.ends_with("/proxy")
    {
        return root.to_owned();
    }
    if base.ends_with(PROXY_SEGMENT) {
        base.to_owned()
    } else {
        format!("{base}{PROXY_SEGMENT}")
    }
}

/// Gateway URLs keep the upstream path the proxies allow-list (`/v1/messages`, `/v1/responses`,
/// `/v1/chat/completions`).
fn gateway_url(base: &str, wire: DuoWire) -> String {
    let root = proxy_root(base);
    match wire {
        DuoWire::Anthropic => format!("{root}/anthropic/v1/messages"),
        DuoWire::Responses => format!("{root}/openai/v1/responses"),
        DuoWire::Completions => format!("{root}/openai/v1/chat/completions"),
    }
}

#[cfg(test)]
mod tests;
