//! xAI Grok (`xai-oauth`) device sign-in and SuperGrok CLI proxy access.
//!
//! SuperGrok / Grok CLI OAuth tokens are issued by `auth.x.ai` and accepted by the Grok CLI
//! inference proxy (`cli-chat-proxy.grok.com/v1`), not the direct developer API (`api.x.ai/v1`),
//! which expects a Console API key (`XAI_API_KEY`). The proxy also requires the Grok CLI
//! token-auth and client-version headers.
use super::super::model_config::ApiProtocol;
use super::{Access, Credentials, Flow, Login, util};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::sync::{Arc, atomic::AtomicBool};

const CLIENT: &str = "b1a00492-073a-47ea-816f-4c329264a828";
const AUTH_ORIGIN: &str = "https://auth.x.ai";
const SCOPES: &str = "openid profile email offline_access grok-cli:access api:access";

/// Inference base URL for xAI OAuth grants (SuperGrok / Grok CLI proxy).
pub(in crate::llm) const INFERENCE_BASE_URL: &str = "https://cli-chat-proxy.grok.com/v1";
pub(in crate::llm) const TOKEN_AUTH_HEADER: &str = "X-XAI-Token-Auth";
pub(in crate::llm) const TOKEN_AUTH_VALUE: &str = "xai-grok-cli";
const CLIENT_VERSION_HEADER: &str = "x-grok-client-version";
const CLIENT_VERSION: &str = "1.0.70";
const CLIENT_IDENTIFIER_HEADER: &str = "x-grok-client-identifier";
const CLIENT_IDENTIFIER: &str = "grok-shell";
const USER_AGENT: &str = "xai-grok-cli";

pub const FLOW: Flow = Flow {
    id: "xai-oauth",
    name: "xAI Grok",
    base_url: INFERENCE_BASE_URL,
    protocol: ApiProtocol::Responses,
    needs_terminal: false,
    subscription: true,
    login,
    refresh: Some(refresh),
    access,
};

struct Discovery {
    device_endpoint: String,
    token_endpoint: String,
    userinfo_endpoint: String,
}

fn validate_endpoint(url: &str, label: &str, require_xai_host: bool) -> Result<String> {
    let uri: ureq::http::Uri = url
        .parse()
        .with_context(|| format!("invalid xAI {label}"))?;
    let host = uri.host().unwrap_or_default();
    if require_xai_host {
        ensure!(
            uri.scheme_str() == Some("https") && (host == "x.ai" || host.ends_with(".x.ai")),
            "xAI returned an unsafe {label}"
        );
    } else {
        let local = crate::llm::is_local_host(host);
        ensure!(
            uri.scheme_str() == Some("https") || (uri.scheme_str() == Some("http") && local),
            "xAI returned an unsafe {label}"
        );
    }
    Ok(url.to_owned())
}

fn discover_at(
    auth_origin: &str,
    require_xai_host: bool,
    cancel: &Arc<AtomicBool>,
) -> Result<Discovery> {
    let origin = auth_origin.trim_end_matches('/');
    let r = util::request(
        "GET",
        &format!("{origin}/.well-known/openid-configuration"),
        &[],
        util::Body::Empty,
        cancel,
    )?;
    ensure!(r.ok(), "xAI OAuth discovery failed (HTTP {})", r.status);
    let v = r.json()?;
    let token_raw = v["token_endpoint"]
        .as_str()
        .context("xAI discovery omitted token_endpoint")?;
    let token_endpoint = validate_endpoint(token_raw, "token endpoint", require_xai_host)?;
    let device_endpoint = match v["device_authorization_endpoint"].as_str() {
        Some(raw) if !raw.is_empty() => {
            validate_endpoint(raw, "device authorization endpoint", require_xai_host)?
        }
        _ => format!("{origin}/oauth2/device/code"),
    };
    let userinfo_endpoint = match v["userinfo_endpoint"].as_str() {
        Some(raw) if !raw.is_empty() => {
            validate_endpoint(raw, "userinfo endpoint", require_xai_host)?
        }
        _ => format!("{origin}/oauth2/userinfo"),
    };
    Ok(Discovery {
        device_endpoint,
        token_endpoint,
        userinfo_endpoint,
    })
}

fn login(l: &Login<'_>) -> Result<Credentials> {
    let env_token = std::env::var("XAI_OAUTH_TOKEN")
        .ok()
        .filter(|token| !token.is_empty());
    login_at(l, AUTH_ORIGIN, env_token, true)
}

fn login_at(
    l: &Login<'_>,
    auth_origin: &str,
    env_token: Option<String>,
    require_xai_host: bool,
) -> Result<Credentials> {
    if let Some(token) = env_token {
        let mut c = Credentials {
            access: token,
            expires_at_ms: util::NEVER_EXPIRES,
            ..Credentials::default()
        };
        let userinfo = format!("{}/oauth2/userinfo", auth_origin.trim_end_matches('/'));
        identify_at(&mut c, &userinfo, &l.cancel);
        return Ok(c);
    }
    let discovery = discover_at(auth_origin, require_xai_host, &l.cancel)?;
    let r = util::request(
        "POST",
        &discovery.device_endpoint,
        &[("accept", "application/json")],
        util::Body::Form(&[("client_id", CLIENT), ("scope", SCOPES)]),
        &l.cancel,
    )?;
    ensure!(
        r.ok(),
        "xAI device authorization failed (HTTP {})",
        r.status
    );
    let v = r.json()?;
    let d = v["device_code"]
        .as_str()
        .context("xAI response omitted device_code")?
        .to_owned();
    let url = v["verification_uri_complete"]
        .as_str()
        .or_else(|| v["verification_uri"].as_str())
        .context("xAI response omitted verification URI")?;
    l.open(
        url,
        Some(&format!(
            "Enter code {}",
            v["user_code"].as_str().unwrap_or("")
        )),
    );
    let t: Value = util::poll_device(
        v["interval"].as_u64(),
        v["expires_in"].as_u64(),
        &l.cancel,
        || {
            let r = util::request(
                "POST",
                &discovery.token_endpoint,
                &[("accept", "application/json")],
                util::Body::Form(&[
                    ("client_id", CLIENT),
                    ("device_code", &d),
                    ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                ]),
                &l.cancel,
            )?;
            Ok(util::classify_device_response(&r))
        },
    )?;
    let mut c = creds(&t);
    identify_at(&mut c, &discovery.userinfo_endpoint, &l.cancel);
    Ok(c)
}

fn creds(v: &Value) -> Credentials {
    let access = v["access_token"].as_str().unwrap_or_default().to_owned();
    let claims = util::jwt_claims(&access).unwrap_or(Value::Null);
    Credentials {
        access: access.clone(),
        refresh: v["refresh_token"].as_str().unwrap_or_default().into(),
        expires_at_ms: util::jwt_expiry_ms(&access, 60_000)
            .unwrap_or_else(|| util::expires_in_ms(v["expires_in"].as_u64(), 60_000, 3600)),
        email: claims["email"].as_str().map(str::to_owned),
        account_id: claims["sub"].as_str().map(str::to_owned),
        ..Credentials::default()
    }
}

fn identify_at(c: &mut Credentials, userinfo_url: &str, cancel: &Arc<AtomicBool>) {
    if let Ok(r) = util::request(
        "GET",
        userinfo_url,
        &[("authorization", &format!("Bearer {}", c.access))],
        util::Body::Empty,
        cancel,
    ) && r.ok()
        && let Ok(v) = r.json()
    {
        c.email = v["email"]
            .as_str()
            .map(str::to_owned)
            .or_else(|| c.email.clone());
        c.account_id = v["sub"]
            .as_str()
            .map(str::to_owned)
            .or_else(|| c.account_id.clone());
    }
}

fn refresh(c: &Credentials, cancel: &Arc<AtomicBool>) -> Result<Credentials> {
    refresh_at(c, AUTH_ORIGIN, true, cancel)
}

fn refresh_at(
    c: &Credentials,
    auth_origin: &str,
    require_xai_host: bool,
    cancel: &Arc<AtomicBool>,
) -> Result<Credentials> {
    ensure!(
        !c.refresh.is_empty(),
        "xAI sign-in has no refresh token; sign in again from /providers"
    );
    let discovery = discover_at(auth_origin, require_xai_host, cancel)?;
    let r = util::request(
        "POST",
        &discovery.token_endpoint,
        &[("accept", "application/json")],
        util::Body::Form(&[
            ("client_id", CLIENT),
            ("grant_type", "refresh_token"),
            ("refresh_token", &c.refresh),
        ]),
        cancel,
    )?;
    ensure!(r.ok(), "xAI token refresh failed (HTTP {})", r.status);
    let mut n = creds(&r.json()?);
    if n.refresh.is_empty() {
        n.refresh = c.refresh.clone();
    }
    identify_at(&mut n, &discovery.userinfo_endpoint, cancel);
    if n.email.is_none() {
        n.email = c.email.clone();
    }
    if n.account_id.is_none() {
        n.account_id = c.account_id.clone();
    }
    Ok(n)
}

/// Request credentials for `xai-oauth`: route through the Grok CLI proxy with its required auth
/// and client-identity headers so even configs saved with the legacy `api.x.ai` URL work.
fn access(credentials: &Credentials) -> Result<Access> {
    let mut access = super::bearer(credentials)?;
    access.base_url = Some(INFERENCE_BASE_URL.to_owned());
    access.headers.extend([
        (TOKEN_AUTH_HEADER.to_owned(), TOKEN_AUTH_VALUE.to_owned()),
        (CLIENT_VERSION_HEADER.to_owned(), CLIENT_VERSION.to_owned()),
        (
            CLIENT_IDENTIFIER_HEADER.to_owned(),
            CLIENT_IDENTIFIER.to_owned(),
        ),
        ("User-Agent".to_owned(), USER_AGENT.to_owned()),
    ]);
    Ok(access)
}

#[cfg(test)]
mod tests;
