//! Sign in with ChatGPT for Dial's own public OAuth registration. Credentials never enter config,
//! model history, or API-key storage. Protected atomic records and a process lock serialize refresh.
use super::auth::SecretToken;
use super::oauth::accounts::Store;
use super::oauth::util::{decode, form, pkce_challenge, random_urlsafe, with_query};
#[cfg(any(test, feature = "test-support"))]
use crate::config::settings_store::locked;
use crate::config::settings_store::{locked_cancellable, write_private};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    io::Read,
    net::{TcpListener, TcpStream},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub const PROVIDER: &str = "chatgpt";
pub const BASE_URL: &str = "https://chatgpt.com/backend-api";
const ISSUER: &str = "https://auth.openai.com";
const CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";
const AUTHORIZE_URL: &str = "https://auth.openai.com/oauth/authorize";
const TOKEN_URL: &str = "https://auth.openai.com/oauth/token";
const SCOPE: &str = "openid profile email offline_access api.connectors.read api.connectors.invoke";
const REDIRECT_URI: &str = "http://localhost:1455/auth/callback";
const CALLBACK_PORT: u16 = 1455;
mod client_version;
/// The Codex compatibility version for model listing, inference, compaction and usage.
pub(in crate::llm) use client_version::current as client_version;
pub(in crate::llm) const ORIGINATOR: &str = "dial";
const JWT_AUTH_CLAIM: &str = "https://api.openai.com/auth";
const MAX_JSON: u64 = 256 * 1024;
// Account catalogs include model instructions and can be much larger than OAuth responses.
const MAX_CATALOG_JSON: u64 = 8 * 1024 * 1024;
const FILE: &str = "chatgpt-accounts.json";
/// Model discovery renews an access token issued longer ago than this (seconds).
const DISCOVERY_RENEW_AGE: u64 = 600;

/// Credential file protected independently from other subscription-store data.
pub fn credential_path(dir: &std::path::Path) -> std::path::PathBuf {
    super::credential_store::subscription_path(dir, FILE)
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct ModelCatalog {
    models: Vec<super::catalog::ModelEntry>,
    profiles: BTreeMap<String, super::profiles::ModelProfile>,
}

fn cached_catalog(dir: &Path) -> Result<ModelCatalog> {
    cached_catalog_for(dir, None)
}

fn cached_catalog_for(dir: &Path, selected: Option<&str>) -> Result<ModelCatalog> {
    let state = load(dir)?;
    let Some(id) = selected.map(str::to_owned).or(state.active).filter(|id| {
        state
            .accounts
            .get(id)
            .is_some_and(|account| account.tokens.is_some() && account.client_id == CLIENT_ID)
    }) else {
        return Ok(ModelCatalog::default());
    };
    let Some(bytes) = crate::platform::atomic::read_private(
        &crate::config::paths::chatgpt_model_catalog_file(dir),
    )?
    else {
        return Ok(ModelCatalog::default());
    };
    let mut catalogs: BTreeMap<String, ModelCatalog> =
        serde_json::from_slice(&bytes).map_err(|_| {
            anyhow::anyhow!("ChatGPT model metadata cache is invalid; rescan from /models")
        })?;
    Ok(catalogs.remove(&id).unwrap_or_default())
}

/// Account-scoped metadata only. Never reads Codex credentials or makes an inference-time request.
pub fn model_profile(dir: &Path, model: &str) -> Result<Option<super::profiles::ModelProfile>> {
    Ok(cached_catalog(dir)?.profiles.remove(model))
}

pub fn scoped_model_profile(
    dir: &Path,
    account_id: Option<&str>,
    model: &str,
) -> Result<Option<super::profiles::ModelProfile>> {
    Ok(cached_catalog_for(dir, account_id)?.profiles.remove(model))
}

pub(crate) fn scoped_cached_models(
    dir: &Path,
    account_id: &str,
) -> Result<Vec<super::catalog::ModelEntry>> {
    let mut models = cached_catalog_for(dir, Some(account_id))?.models;
    for entry in &mut models {
        entry.selection.account_id = Some(account_id.to_owned());
    }
    Ok(models)
}

/// Active signed-in ChatGPT account id, offline (no network, no refresh).
pub(crate) fn active_account_id(dir: &Path) -> Option<String> {
    let state = load(dir).ok()?;
    state.active.filter(|id| {
        state
            .accounts
            .get(id)
            .is_some_and(|account| account.tokens.is_some() && account.client_id == CLIENT_ID)
    })
}

/// Saved ChatGPT models for the active signed-in account, offline.
pub(crate) fn saved_active_models(user_dir: &Path) -> Vec<super::catalog::ModelEntry> {
    let Ok(dir) = crate::config::paths::subscription_auth_dir(user_dir) else {
        return Vec::new();
    };
    let Some(id) = active_account_id(&dir) else {
        return Vec::new();
    };
    scoped_cached_models(&dir, &id).unwrap_or_default()
}

pub(crate) fn scoped_model_context_window(
    dir: &Path,
    account_id: Option<&str>,
    model: &str,
) -> Option<u32> {
    cached_catalog_for(dir, account_id)
        .ok()?
        .models
        .into_iter()
        .find(|entry| entry.selection.model == model)?
        .selection
        .context_window
}

fn save_catalog(dir: &Path, id: &str, catalog: &ModelCatalog) -> Result<()> {
    let path = crate::config::paths::chatgpt_model_catalog_file(dir);
    let _lock = locked_cancellable(&path, &AtomicBool::new(false))?;
    let mut catalogs: BTreeMap<String, ModelCatalog> = match crate::platform::atomic::read_private(
        &crate::config::paths::chatgpt_model_catalog_file(dir),
    )? {
        Some(bytes) => serde_json::from_slice(&bytes).map_err(|_| {
            anyhow::anyhow!("ChatGPT model metadata cache is invalid; existing records preserved")
        })?,
        None => BTreeMap::new(),
    };
    catalogs.insert(id.into(), catalog.clone());
    write_private(
        &crate::config::paths::chatgpt_model_catalog_file(dir),
        &serde_json::to_vec(&catalogs)?,
    )
}

/// The stored ChatGPT accounts: the same owner-private shape every OAuth provider uses
/// ([`crate::llm::oauth::accounts::Store`]), so `chatgpt-accounts.json` keeps loading unchanged.
type State = Store<Account>;
#[derive(Serialize, Deserialize)]
struct Account {
    client_id: String,
    subject: String,
    email: String,
    tokens: Option<Tokens>,
}
#[derive(Serialize, Deserialize)]
struct Tokens {
    access_token: String,
    refresh_token: String,
    id_token: String,
    expires_at: u64,
    scopes: Vec<String>,
    #[serde(default)]
    earliest_refresh_at: u64,
}
// Safe UI metadata only. No bearer, refresh, or ID token can be formatted by a caller.
#[derive(Debug, Clone)]
pub struct AccountInfo {
    pub client_id: String,
    pub label: String,
    pub active: bool,
    pub signed_in: bool,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn load(dir: &Path) -> Result<State> {
    match crate::platform::atomic::read_private(&credential_path(dir))? {
        None => Ok(State::default()),
        Some(bytes) => serde_json::from_slice(&bytes).map_err(|_| {
            anyhow::anyhow!("ChatGPT credential storage is invalid; existing records preserved")
        }),
    }
}
fn save(dir: &Path, state: &State) -> Result<()> {
    write_private(&credential_path(dir), &serde_json::to_vec(state)?)
}
pub fn accounts(dir: &Path) -> Result<Vec<AccountInfo>> {
    let state = load(dir)?;
    Ok(state
        .accounts
        .iter()
        .map(|(id, account)| AccountInfo {
            client_id: id.clone(),
            label: {
                let name = if account.email.is_empty() {
                    "ChatGPT account"
                } else {
                    &account.email
                };
                // The plan the stored access token was issued for; renewal keeps it current.
                match account.tokens.as_ref().and_then(plan_of) {
                    Some(plan) => {
                        format!("{name} · {} ({id})", super::usage_report::plan_label(&plan))
                    }
                    None => format!("{name} ({id})"),
                }
            },
            active: state.active.as_ref() == Some(id),
            signed_in: account.tokens.is_some() && account.client_id == CLIENT_ID,
        })
        .collect())
}
pub fn select_account(dir: &Path, id: &str) -> Result<()> {
    let _lock = locked_cancellable(&credential_path(dir), &AtomicBool::new(false))?;
    let mut state = load(dir)?;
    ensure!(
        state
            .accounts
            .get(id)
            .is_some_and(|account| account.tokens.is_some() && account.client_id == CLIENT_ID),
        "sign in to this ChatGPT account first"
    );
    state.active = Some(id.into());
    save(dir, &state)
}
fn ascii_token(token: &str) -> Result<()> {
    ensure!(
        !token.is_empty()
            && token.len() <= 64 * 1024
            && token.bytes().all(|b| b.is_ascii_graphic()),
        "invalid ChatGPT credential"
    );
    Ok(())
}
struct Attempt {
    state: String,
    verifier: SecretToken,
    redirect: String,
}
impl Attempt {
    fn url(&self, hints: Option<&Account>) -> String {
        let challenge = pkce_challenge(self.verifier.as_str());
        let mut fields: Vec<(&str, &str)> = vec![
            ("client_id", CLIENT_ID),
            ("response_type", "code"),
            ("redirect_uri", &self.redirect),
            ("scope", SCOPE),
            ("state", &self.state),
            ("code_challenge_method", "S256"),
            ("code_challenge", &challenge),
            ("id_token_add_organizations", "true"),
            ("codex_cli_simplified_flow", "true"),
            ("originator", ORIGINATOR),
        ];
        // This URL is also shown for manual sign-in. Never put a saved ID token in it;
        // the selected workspace is checked against the exchanged credentials below.
        if let Some(account) = hints.filter(|account| !account.email.is_empty()) {
            fields.push(("login_hint", &account.email));
        }
        with_query(AUTHORIZE_URL, &fields)
    }
    fn callback(&self, target: &str) -> Result<(SecretToken, String)> {
        let fields = callback_fields(target)?;
        ensure!(
            fields.get("state") == Some(&self.state),
            "OAuth callback state did not match"
        );
        if fields.contains_key("error") {
            bail!("ChatGPT sign-in was declined or failed; no account was changed");
        }
        ensure!(
            fields.get("client_id").is_none_or(|id| id == CLIENT_ID),
            "OAuth callback client ID did not match"
        );
        let code = fields
            .get("code")
            .ok_or_else(|| anyhow::anyhow!("ChatGPT callback did not contain a code"))?
            .clone();
        ascii_token(&code)?;
        Ok((SecretToken::new(code), CLIENT_ID.into()))
    }
}
fn callback_fields(target: &str) -> Result<BTreeMap<String, String>> {
    let (path, query) = target
        .split_once('?')
        .ok_or_else(|| anyhow::anyhow!("invalid OAuth callback"))?;
    ensure!(path == "/auth/callback", "invalid OAuth callback path");
    let mut fields = BTreeMap::new();
    for field in query.split('&') {
        let (k, v) = field.split_once('=').unwrap_or((field, ""));
        ensure!(
            fields.insert(decode(k)?, decode(v)?).is_none(),
            "duplicate OAuth callback field"
        );
    }
    Ok(fields)
}
fn cancelled(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::SeqCst) {
        Err(super::Interrupted.into())
    } else {
        Ok(())
    }
}
fn read_target(stream: &mut TcpStream, cancel: &AtomicBool) -> Result<String> {
    stream.set_nonblocking(true)?;
    let deadline = Instant::now() + Duration::from_secs(1);
    let (headers, _) = super::oauth::util::read_callback_head::<2048>(
        64 * 1024,
        "OAuth callback headers exceed limits",
        |chunk, _| loop {
            cancelled(cancel)?;
            ensure!(Instant::now() < deadline, "incomplete OAuth callback");
            match stream.read(chunk) {
                Ok(0) => bail!("incomplete OAuth callback"),
                Ok(n) => return Ok(n),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(_) => bail!("could not read OAuth callback"),
            }
        },
    )?;
    let line = headers.split(|b| *b == b'\n').next().unwrap_or_default();
    ensure!(line.len() <= 16 * 1024, "OAuth callback exceeds limits");
    let text = std::str::from_utf8(line).map_err(|_| anyhow::anyhow!("invalid OAuth callback"))?;
    let mut parts = text.split_whitespace();
    ensure!(parts.next() == Some("GET"), "invalid OAuth callback method");
    Ok(parts
        .next()
        .ok_or_else(|| anyhow::anyhow!("invalid OAuth callback"))?
        .into())
}
fn receive(
    listener: &TcpListener,
    attempt: &Attempt,
    cancel: &AtomicBool,
) -> Result<(SecretToken, String)> {
    let deadline = Instant::now() + Duration::from_secs(180);
    super::oauth::util::wait_callback(
        listener,
        cancel,
        deadline,
        "ChatGPT sign-in timed out; start again from /providers",
        |stream| {
            let target = read_target(stream, cancel);
            let declined = target
                .as_ref()
                .ok()
                .and_then(|target| callback_fields(target).ok())
                .is_some_and(|fields| {
                    fields.get("state") == Some(&attempt.state) && fields.contains_key("error")
                });
            let result = target.and_then(|target| attempt.callback(&target));
            let message = if result.is_ok() {
                "ChatGPT authorization received. Return to Dial while it validates sign-in."
            } else {
                "Invalid or declined ChatGPT authorization. Return to Dial."
            };
            let _ = stream.set_nonblocking(false);
            let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
            super::oauth::util::respond(stream, result.is_ok(), message);
            if result.is_ok() || declined {
                return result.map(Some);
            }
            // Browser preconnections, favicon requests, and callbacks with the wrong state
            // must not consume the pending authorization attempt.
            Ok(None)
        },
    )
}
fn client(cancel: Arc<AtomicBool>) -> ureq::Agent {
    super::agent_with(25, true, Some(cancel), None)
}
fn response_json(mut response: ureq::http::Response<ureq::Body>) -> Result<Value> {
    limited_json(&mut response, MAX_JSON, "authorization")
}
fn limited_json(
    response: &mut ureq::http::Response<ureq::Body>,
    limit: u64,
    label: &str,
) -> Result<Value> {
    let status = response.status().as_u16();
    ensure!(
        (200..300).contains(&status),
        "ChatGPT authorization request failed (HTTP {status}); sign in again from /providers"
    );
    let mut bytes = Vec::new();
    response
        .body_mut()
        .as_reader()
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| anyhow::anyhow!("could not read ChatGPT authorization response"))?;
    ensure!(
        bytes.len() as u64 <= limit,
        "ChatGPT {label} response exceeds limits"
    );
    serde_json::from_slice(&bytes)
        .map_err(|_| anyhow::anyhow!("invalid ChatGPT authorization response"))
}
fn get_json(url: &str, cancel: Arc<AtomicBool>) -> Result<Value> {
    response_json(
        client(cancel)
            .get(url)
            .call()
            .map_err(|_| anyhow::anyhow!("could not reach ChatGPT authorization service"))?,
    )
}
fn token_request(url: &str, fields: &[(&str, &str)], cancel: Arc<AtomicBool>) -> Result<Value> {
    response_json(
        client(cancel)
            .post(url)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .send(form(fields))
            .map_err(|_| anyhow::anyhow!("could not reach ChatGPT token service"))?,
    )
}
#[cfg(test)]
fn verify_id(
    token: &str,
    keys: &Value,
    audience: &str,
    nonce: Option<&str>,
    subject: Option<&str>,
    time: u64,
) -> Result<(String, String)> {
    let parts = token.split('.').collect::<Vec<_>>();
    ensure!(parts.len() == 3, "invalid ChatGPT ID token");
    let decode_part = |part: &str| {
        URL_SAFE_NO_PAD
            .decode(part)
            .map_err(|_| anyhow::anyhow!("invalid ChatGPT ID token"))
    };
    let header: Value = serde_json::from_slice(&decode_part(parts[0])?)
        .map_err(|_| anyhow::anyhow!("invalid ChatGPT ID token header"))?;
    let kid = header["kid"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("ChatGPT ID token has no signing key ID"))?;
    let key = keys["keys"]
        .as_array()
        .and_then(|keys| keys.iter().find(|k| k["kid"] == kid))
        .ok_or_else(|| anyhow::anyhow!("ChatGPT ID token signing key is unknown"))?;
    let signature = decode_part(parts[2])?;
    let signed = format!("{}.{}", parts[0], parts[1]);
    ensure!(
        header.get("crit").is_none(),
        "unsupported critical ChatGPT ID token header"
    );
    let verified = match header["alg"].as_str() {
        Some("RS256") if key["kty"] == "RSA" && key.get("alg").is_none_or(|a| a == "RS256") => {
            let n = decode_part(key["n"].as_str().unwrap_or(""))?;
            let e = decode_part(key["e"].as_str().unwrap_or(""))?;
            ring::signature::RsaPublicKeyComponents { n: &n, e: &e }
                .verify(
                    &ring::signature::RSA_PKCS1_2048_8192_SHA256,
                    signed.as_bytes(),
                    &signature,
                )
                .is_ok()
        }
        Some("ES256")
            if key["kty"] == "EC"
                && key["crv"] == "P-256"
                && key.get("alg").is_none_or(|a| a == "ES256") =>
        {
            let mut public = vec![4];
            public.extend(decode_part(key["x"].as_str().unwrap_or(""))?);
            public.extend(decode_part(key["y"].as_str().unwrap_or(""))?);
            ring::signature::UnparsedPublicKey::new(
                &ring::signature::ECDSA_P256_SHA256_FIXED,
                public,
            )
            .verify(signed.as_bytes(), &signature)
            .is_ok()
        }
        _ => false,
    };
    ensure!(verified, "ChatGPT ID token signature verification failed");
    let claims: Value = serde_json::from_slice(&decode_part(parts[1])?)
        .map_err(|_| anyhow::anyhow!("invalid ChatGPT identity claims"))?;
    ensure!(
        claims["iss"] == ISSUER,
        "ChatGPT ID token issuer did not match"
    );
    let aud = &claims["aud"];
    let matches = aud == audience
        || aud
            .as_array()
            .is_some_and(|a| a.iter().any(|v| v == audience));
    ensure!(matches, "ChatGPT ID token audience did not match");
    if aud.as_array().is_some_and(|a| a.len() > 1) || claims.get("azp").is_some() {
        ensure!(
            claims["azp"] == audience,
            "ChatGPT ID token authorized party did not match"
        );
    }
    ensure!(
        claims["exp"].as_u64().is_some_and(|exp| exp > time),
        "ChatGPT ID token expired"
    );
    ensure!(
        claims
            .get("nbf")
            .is_none_or(|n| n.as_u64().is_some_and(|n| n <= time + 30)),
        "ChatGPT ID token is not yet valid"
    );
    if let Some(nonce) = nonce {
        ensure!(
            claims["nonce"] == nonce,
            "ChatGPT ID token nonce did not match"
        );
    }
    let sub = claims["sub"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow::anyhow!("ChatGPT ID token has no subject"))?;
    if let Some(expected) = subject {
        ensure!(
            sub == expected,
            "ChatGPT sign-in returned a different account; existing credentials preserved"
        );
    }
    Ok((sub.into(), claims["email"].as_str().unwrap_or("").into()))
}
fn codex_claims(access_token: &str) -> Result<Value> {
    let payload = access_token
        .split('.')
        .nth(1)
        .context("ChatGPT access token is not a JWT")?;
    serde_json::from_slice(
        &URL_SAFE_NO_PAD
            .decode(payload)
            .context("invalid ChatGPT access-token claims")?,
    )
    .context("invalid ChatGPT access-token claims")
}
fn codex_profile(access_token: &str, id_token: &str) -> Result<(String, String, String)> {
    let access = codex_claims(access_token)?;
    let identity = if id_token.is_empty() {
        None
    } else {
        codex_claims(id_token).ok()
    };
    let account_id = access[JWT_AUTH_CLAIM]["chatgpt_account_id"]
        .as_str()
        .or_else(|| {
            identity
                .as_ref()?
                .get(JWT_AUTH_CLAIM)?
                .get("chatgpt_account_id")?
                .as_str()
        })
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
        .context("ChatGPT token has no Codex account identity")?;
    let email = access["https://api.openai.com/profile"]["email"]
        .as_str()
        .or_else(|| {
            identity
                .as_ref()?
                .get("https://api.openai.com/profile")?
                .get("email")?
                .as_str()
        })
        .or_else(|| access["email"].as_str())
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    let subject = account_id.clone();
    Ok((account_id, subject, email))
}
fn codex_account_id(access_token: &str) -> Result<String> {
    codex_profile(access_token, "").map(|(account_id, _, _)| account_id)
}
fn tokens(value: &Value, previous: Option<&Tokens>) -> Result<Tokens> {
    ensure!(
        value["token_type"]
            .as_str()
            .is_none_or(|s| s.eq_ignore_ascii_case("Bearer")),
        "ChatGPT token type is not Bearer"
    );
    let field = |name| {
        value[name].as_str().ok_or_else(|| {
            anyhow::anyhow!("ChatGPT token response is missing required credentials")
        })
    };
    let access = field("access_token")?;
    let refresh = value["refresh_token"]
        .as_str()
        .or_else(|| previous.map(|tokens| tokens.refresh_token.as_str()))
        .ok_or_else(|| anyhow::anyhow!("ChatGPT token response is missing required credentials"))?;
    ascii_token(access)?;
    ascii_token(refresh)?;
    let scopes = value["scope"]
        .as_str()
        .map(|scope| {
            scope
                .split_whitespace()
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .or_else(|| previous.map(|tokens| tokens.scopes.clone()))
        .unwrap_or_else(|| SCOPE.split_whitespace().map(str::to_owned).collect());
    ensure!(
        scopes.iter().any(|scope| scope == "openid")
            && scopes.iter().any(|scope| scope == "offline_access"),
        "ChatGPT authorization did not grant identity and refresh access"
    );
    let lifetime = value["expires_in"]
        .as_u64()
        .or_else(|| {
            value["expires_in"]
                .as_f64()
                .filter(|seconds| {
                    seconds.is_finite() && *seconds > 0.0 && *seconds < u64::MAX as f64
                })
                .map(|seconds| seconds.ceil() as u64)
        })
        .filter(|seconds| *seconds > 0)
        .ok_or_else(|| anyhow::anyhow!("invalid ChatGPT access-token lifetime"))?;
    let id = value["id_token"]
        .as_str()
        .or_else(|| previous.map(|t| t.id_token.as_str()))
        .unwrap_or("");
    Ok(Tokens {
        access_token: access.into(),
        refresh_token: refresh.into(),
        id_token: id.into(),
        expires_at: now().saturating_add(lifetime),
        scopes,
        earliest_refresh_at: value["earliest_refresh_at"].as_u64().unwrap_or(0),
    })
}
/// Where the authorization code comes from: the loopback callback on port 1455 (the normal path),
/// else OpenAI's device-code sign-in, which needs no local port and works over SSH or headless.
enum Route<'a> {
    Browser {
        listener: TcpListener,
        redirect: String,
    },
    Device {
        issuer: &'a str,
        /// Why the browser callback cannot be used, shown with the code.
        reason: &'static str,
    },
}
const PORT_BUSY: &str = "Local callback port 1455 is unavailable";
const REMOTE_SESSION: &str =
    "This is an SSH session, so the browser cannot reach its local callback";
/// Device codes stay valid for 15 minutes.
const DEVICE_LIFETIME_SECS: u64 = 15 * 60;
/// The browser callback needs the user's browser on this machine: over SSH it would bind the
/// remote port and wait for a redirect that never arrives, so a remote session uses the device
/// code without binding; a local one does only when port 1455 is taken.
fn sign_in_route(
    remote: bool,
    bind: impl FnOnce() -> std::io::Result<TcpListener>,
) -> Route<'static> {
    if remote {
        return Route::Device {
            issuer: ISSUER,
            reason: REMOTE_SESSION,
        };
    }
    match bind() {
        Ok(listener) => Route::Browser {
            listener,
            redirect: REDIRECT_URI.into(),
        },
        Err(_) => Route::Device {
            issuer: ISSUER,
            reason: PORT_BUSY,
        },
    }
}
/// Browser authorization occurs outside storage locks and activates an account only after validation.
pub fn login(
    dir: &Path,
    selected: Option<&str>,
    login: &super::oauth::Login<'_>,
) -> Result<String> {
    let route = sign_in_route(super::oauth::util::remote_session_from_env(), || {
        super::oauth::util::bind_callback("localhost", CALLBACK_PORT)
    });
    login_at(
        dir,
        selected,
        login.cancel.clone(),
        TOKEN_URL,
        route,
        |url, instructions| {
            login.open(url, instructions);
            Ok(())
        },
    )
}
fn login_at(
    dir: &Path,
    selected: Option<&str>,
    cancel: Arc<AtomicBool>,
    token_url: &str,
    route: Route<'_>,
    open: impl FnOnce(&str, Option<&str>) -> Result<()>,
) -> Result<String> {
    let state = load(dir)?;
    let selected_account = selected
        .map(|id| {
            state
                .accounts
                .get(id)
                .ok_or_else(|| anyhow::anyhow!("ChatGPT account no longer exists"))
        })
        .transpose()?;
    let hints = selected_account.filter(|account| account.client_id == CLIENT_ID);
    let (code, verifier, redirect) = match route {
        Route::Browser { listener, redirect } => {
            let attempt = Attempt {
                state: random_urlsafe(32),
                verifier: SecretToken::new(random_urlsafe(32)),
                redirect,
            };
            cancelled(&cancel)?;
            open(&attempt.url(hints), None)?;
            let (code, _) = receive(&listener, &attempt, &cancel)?;
            (code, attempt.verifier, attempt.redirect)
        }
        Route::Device { issuer, reason } => device_authorization(issuer, reason, &cancel, open)?,
    };
    let value = token_request(
        token_url,
        &[
            ("grant_type", "authorization_code"),
            ("client_id", CLIENT_ID),
            ("code", code.as_str()),
            ("code_verifier", verifier.as_str()),
            ("redirect_uri", &redirect),
        ],
        Arc::clone(&cancel),
    )?;
    let tokens = tokens(&value, None)?;
    let (id, subject, email) = codex_profile(&tokens.access_token, &tokens.id_token)?;
    ensure!(
        hints.is_none_or(|_| selected == Some(id.as_str())),
        "ChatGPT sign-in returned a different workspace; existing credentials preserved"
    );
    cancelled(&cancel)?;
    let _lock = locked_cancellable(&credential_path(dir), &cancel)?;
    let mut current = load(dir)?;
    cancelled(&cancel)?;
    if let Some(existing) = current.accounts.get(&id) {
        ensure!(
            existing.subject == subject,
            "ChatGPT account identity changed; existing credentials preserved"
        );
    }
    current.accounts.insert(
        id.clone(),
        Account {
            client_id: CLIENT_ID.into(),
            subject,
            email,
            tokens: Some(tokens),
        },
    );
    current.active = Some(id);
    save(dir, &current)?;
    Ok("ChatGPT Codex sign-in validated; choose an available model in /models".into())
}
/// A short printable identifier from the device endpoint (it is shown to the user or echoed back).
fn device_field<'v>(value: &'v Value, names: &[&str]) -> Result<&'v str> {
    names
        .iter()
        .find_map(|name| value[*name].as_str())
        .filter(|field| {
            !field.is_empty() && field.len() <= 256 && field.bytes().all(|b| b.is_ascii_graphic())
        })
        .ok_or_else(|| anyhow::anyhow!("ChatGPT device sign-in returned an invalid response"))
}
/// OpenAI's device-code sign-in (as used by Codex): request a user code, show it with the
/// verification page, poll until the user approves, and return the authorization code, the PKCE
/// verifier the service generated and the redirect URI the code was issued for.
fn device_authorization(
    issuer: &str,
    reason: &str,
    cancel: &Arc<AtomicBool>,
    open: impl FnOnce(&str, Option<&str>) -> Result<()>,
) -> Result<(SecretToken, SecretToken, String)> {
    use super::oauth::util::{Body, Poll, poll_device, request};
    let json = [("content-type", "application/json")];
    let response = request(
        "POST",
        &format!("{issuer}/api/accounts/deviceauth/usercode"),
        &json,
        Body::Json(&serde_json::json!({ "client_id": CLIENT_ID })),
        cancel,
    )?;
    ensure!(
        response.ok(),
        "ChatGPT device sign-in is unavailable (HTTP {}); sign in from a local session with port 1455 free",
        response.status
    );
    let started = response.json()?;
    let device_id = device_field(&started, &["device_auth_id"])?.to_owned();
    let user_code = device_field(&started, &["user_code", "usercode"])?.to_owned();
    let interval = started["interval"].as_u64().or_else(|| {
        started["interval"]
            .as_str()
            .and_then(|s| s.trim().parse().ok())
    });
    cancelled(cancel)?;
    open(
        &format!("{issuer}/codex/device"),
        Some(&format!(
            "{reason}, so sign in with a device code instead: open this page and enter code {user_code}"
        )),
    )?;
    let body = serde_json::json!({ "device_auth_id": device_id, "user_code": user_code });
    let grant = poll_device(interval, Some(DEVICE_LIFETIME_SECS), cancel, || {
        let response = request(
            "POST",
            &format!("{issuer}/api/accounts/deviceauth/token"),
            &json,
            Body::Json(&body),
            cancel,
        )?;
        Ok(match response.status {
            // Not yet approved.
            403 | 404 => Poll::Pending,
            429 => Poll::SlowDown,
            _ if response.ok() => match response.json() {
                Ok(value) => Poll::Complete(value),
                Err(_) => Poll::Failed("ChatGPT device sign-in returned invalid JSON".into()),
            },
            status => Poll::Failed(format!("ChatGPT device sign-in failed (HTTP {status})")),
        })
    })?;
    let code = device_field(&grant, &["authorization_code"])?;
    let verifier = device_field(&grant, &["code_verifier"])?;
    if let Some(challenge) = grant["code_challenge"].as_str() {
        ensure!(
            challenge == pkce_challenge(verifier),
            "ChatGPT device sign-in returned a mismatched PKCE verifier"
        );
    }
    Ok((
        SecretToken::new(code.to_owned()),
        SecretToken::new(verifier.to_owned()),
        format!("{issuer}/deviceauth/callback"),
    ))
}
pub fn account_access(dir: &Path, cancel: Arc<AtomicBool>) -> Result<(String, SecretToken)> {
    account_token_at(dir, cancel, TOKEN_URL)
}

/// One grounded Codex turn on the active ChatGPT account. The caller owns the Responses body, built-in
/// tools included; the stream is read by the same parser as chat turns, so reply content keeps the raw items.
pub fn grounded_search(dir: &Path, body: &Value, timeout: u64) -> Result<super::Reply> {
    let model = body["model"]
        .as_str()
        .context("grounded Codex body needs a model")?;
    let cancel = Arc::new(AtomicBool::new(false));
    let (account, token) = account_access(dir, Arc::clone(&cancel))?;
    let url = format!("{BASE_URL}/codex/responses");
    super::responses::exchange_codex_body(
        super::responses::Endpoint {
            url: &url,
            token: token.as_str(),
            account_id: Some(account.as_str()),
            model,
            headers: &[],
        },
        body,
        timeout,
        cancel,
    )
}

/// Capture the active default once; later global switches never retarget this identity.
pub fn resolve_account(dir: &Path, selected: Option<&str>) -> Result<String> {
    let cancel = AtomicBool::new(false);
    let _lock = locked_cancellable(&credential_path(dir), &cancel)?;
    let state = load(dir)?;
    let id = selected
        .or(state.active.as_deref())
        .context("Continue with ChatGPT in /providers first")?;
    ensure!(!id.is_empty(), "ChatGPT account_id must not be empty");
    let account = state
        .accounts
        .get(id)
        .context("selected ChatGPT account is missing; reconnect it in /providers or select another account in a new chat")?;
    ensure!(
        account.client_id == CLIENT_ID && account.tokens.is_some(),
        "ChatGPT account is signed out or requires migration; sign in from /providers"
    );
    Ok(id.to_owned())
}

pub fn scoped_account_access(
    dir: &Path,
    account_id: &str,
    cancel: Arc<AtomicBool>,
) -> Result<(String, SecretToken)> {
    scoped_account_token_at(dir, Some(account_id), cancel, TOKEN_URL)
}
fn account_token_at(
    dir: &Path,
    cancel: Arc<AtomicBool>,
    url: &str,
) -> Result<(String, SecretToken)> {
    scoped_account_token_at(dir, None, cancel, url)
}

/// When a stored access token is exchanged for a new one.
#[derive(Clone, Copy)]
enum Renew {
    /// Only within a minute of expiry (every dispatch).
    Expiring,
    /// Also when it was issued at least this many seconds ago (model discovery).
    OlderThan(u64),
    /// Whenever the provider permits (a plan-gated refusal).
    Now,
}

/// A forced token renewal and the ChatGPT plan the old and new access tokens name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Renewal {
    pub before: Option<String>,
    pub after: Option<String>,
}

impl Renewal {
    /// The account's plan changed (an upgrade or downgrade) since the old token was issued.
    pub fn plan_changed(&self) -> bool {
        self.after.is_some() && self.before != self.after
    }
}

/// The ChatGPT plan (`chatgpt_plan_type`) an access token, else its identity token, was issued for.
fn plan_of(tokens: &Tokens) -> Option<String> {
    [tokens.access_token.as_str(), tokens.id_token.as_str()]
        .into_iter()
        .filter_map(|token| codex_claims(token).ok())
        .find_map(|claims| {
            claims[JWT_AUTH_CLAIM]["chatgpt_plan_type"]
                .as_str()
                .filter(|plan| !plan.is_empty())
                .map(str::to_owned)
        })
}

/// Exchange the account's refresh token now, so a plan bought since sign-in reaches the access
/// token: the access token records the plan it was issued for, and an unexpired one is otherwise
/// kept for days. `None` when the provider does not permit a renewal yet (`earliest_refresh_at`).
pub fn renew_access(
    dir: &Path,
    account_id: Option<&str>,
    cancel: Arc<AtomicBool>,
) -> Result<Option<Renewal>> {
    renew_at(dir, account_id, cancel, TOKEN_URL, Renew::Now)
}

/// [`renew_access`] against a fake token endpoint.
#[cfg(any(test, feature = "test-support"))]
pub fn renew_access_at(
    dir: &Path,
    account_id: Option<&str>,
    cancel: Arc<AtomicBool>,
    token_url: &str,
) -> Result<Option<Renewal>> {
    renew_at(dir, account_id, cancel, token_url, Renew::Now)
}

fn scoped_account_token_at(
    dir: &Path,
    selected: Option<&str>,
    cancel: Arc<AtomicBool>,
    url: &str,
) -> Result<(String, SecretToken)> {
    let _lock = locked_cancellable(&credential_path(dir), &cancel)?;
    token_locked(dir, selected, cancel, url, Renew::Expiring).map(|(id, token, _)| (id, token))
}

fn renew_at(
    dir: &Path,
    selected: Option<&str>,
    cancel: Arc<AtomicBool>,
    url: &str,
    renew: Renew,
) -> Result<Option<Renewal>> {
    let _lock = locked_cancellable(&credential_path(dir), &cancel)?;
    token_locked(dir, selected, cancel, url, renew).map(|(_, _, renewal)| renewal)
}

/// Caller holds the credential lock.
fn token_locked(
    dir: &Path,
    selected: Option<&str>,
    cancel: Arc<AtomicBool>,
    url: &str,
    renew: Renew,
) -> Result<(String, SecretToken, Option<Renewal>)> {
    cancelled(&cancel)?;
    let mut state = load(dir)?;
    let id = selected
        .map(str::to_owned)
        .or_else(|| state.active.clone())
        .ok_or_else(|| anyhow::anyhow!("Continue with ChatGPT in /providers first"))?;
    // Restrictions are operator-private and authoritative on every dispatch, not a stale UI copy.
    if let Some(bytes) = crate::platform::atomic::read_private(&dir.join("config.toml"))? {
        let global: toml::Table = toml::from_str(std::str::from_utf8(&bytes)?)
            .context("invalid private global account policy")?;
        if let Some(raw) = global.get("chatgpt_accounts") {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Policy {
                allowed: std::collections::BTreeSet<String>,
            }
            let policy: Policy = raw
                .clone()
                .try_into()
                .context("invalid private ChatGPT account policy")?;
            ensure!(
                policy.allowed.iter().all(|id| !id.is_empty()
                    && id.len() <= 256
                    && id.bytes().all(|b| b.is_ascii_graphic())),
                "invalid private ChatGPT account policy"
            );
            ensure!(
                policy.allowed.contains(&id),
                "ChatGPT account is restricted by private global policy"
            );
        }
    }
    let account = state
        .accounts
        .get_mut(&id)
        .ok_or_else(|| anyhow::anyhow!("selected ChatGPT account is missing"))?;
    ensure!(
        account.client_id == CLIENT_ID,
        "ChatGPT subscription credentials need migration; sign in again from /providers"
    );
    let previous = account
        .tokens
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("ChatGPT account is signed out; sign in from /providers"))?;
    ensure!(
        previous.expires_at > now() || previous.earliest_refresh_at <= now(),
        "ChatGPT token expired before renewal is available; sign in again from /providers"
    );
    let due = match renew {
        Renew::Expiring => false,
        Renew::Now => true,
        // ChatGPT access tokens carry `iat`; one without it is left to expire normally.
        Renew::OlderThan(age) => codex_claims(&previous.access_token)
            .ok()
            .and_then(|claims| claims["iat"].as_u64())
            .is_some_and(|issued| now().saturating_sub(issued) >= age),
    };
    let mut renewal = None;
    if (due || previous.expires_at <= now() + 60) && previous.earliest_refresh_at <= now() {
        let response = token_request(
            url,
            &[
                ("grant_type", "refresh_token"),
                ("client_id", CLIENT_ID),
                ("refresh_token", &previous.refresh_token),
            ],
            Arc::clone(&cancel),
        )?;
        let replacement = tokens(&response, Some(previous))?;
        let (refreshed_id, refreshed_subject, _) =
            codex_profile(&replacement.access_token, &replacement.id_token)?;
        ensure!(
            refreshed_id == id && refreshed_subject == account.subject,
            "ChatGPT refresh returned a different workspace; sign in again from /providers"
        );
        renewal = Some(Renewal {
            before: plan_of(previous),
            after: plan_of(&replacement),
        });
        account.tokens = Some(replacement);
        save(dir, &state)?;
    }
    let tokens = state.accounts[&id].tokens.as_ref().unwrap();
    ascii_token(&tokens.access_token)?;
    let account_id = codex_account_id(&tokens.access_token)?;
    ensure!(
        account_id == id,
        "ChatGPT refresh returned a different workspace; sign in again from /providers"
    );
    Ok((
        account_id,
        SecretToken::new(tokens.access_token.clone()),
        renewal,
    ))
}
/// Signs one account out and forgets it: the registration, its tokens and its cached model list.
/// Remote revocation is attempted first; a failure there still removes the local entry.
pub fn sign_out(dir: &Path, id: &str, cancel: Arc<AtomicBool>) -> Result<String> {
    let _lock = locked_cancellable(&credential_path(dir), &cancel)?;
    let mut state = load(dir)?;
    let account = state
        .accounts
        .get(id)
        .ok_or_else(|| anyhow::anyhow!("ChatGPT account registration no longer exists"))?;
    let revoked = if let Some(tokens) = &account.tokens {
        (|| -> Result<()> {
            let discovery = get_json(
                &format!("{ISSUER}/.well-known/openid-configuration"),
                Arc::clone(&cancel),
            )?;
            let url = discovery["revocation_endpoint"]
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("revocation endpoint missing"))?;
            ensure!(
                url.starts_with(&format!("{ISSUER}/")),
                "unexpected ChatGPT revocation endpoint"
            );
            let response = client(cancel)
                .post(url)
                .header("Content-Type", "application/x-www-form-urlencoded")
                .send(form(&[
                    ("token", &tokens.refresh_token),
                    ("token_type_hint", "refresh_token"),
                    ("client_id", &account.client_id),
                ]))
                .map_err(|_| anyhow::anyhow!("ChatGPT revocation could not be confirmed"))?;
            ensure!(
                response.status().as_u16() == 200,
                "ChatGPT revocation could not be confirmed"
            );
            Ok(())
        })()
        .is_ok()
    } else {
        true
    };
    state.accounts.remove(id);
    if state.active.as_deref() == Some(id) {
        state.active = None;
    }
    save(dir, &state)?;
    forget_cached_catalogs(dir, Some(id))?;
    Ok(if revoked { "Signed out of ChatGPT and removed the account from Dial." } else { "Removed the ChatGPT account from Dial. Remote revocation was not confirmed; disconnect Dial in ChatGPT Settings if needed." }.into())
}

/// Drops cached model lists for one account, or for every account when `id` is `None`. The file
/// is rewritten rather than deleted so a legacy copy is not migrated back in.
fn forget_cached_catalogs(dir: &Path, id: Option<&str>) -> Result<()> {
    let path = crate::config::paths::chatgpt_model_catalog_file(dir);
    let _lock = locked_cancellable(&path, &AtomicBool::new(false))?;
    let Some(bytes) = crate::platform::atomic::read_private(&path)? else {
        return Ok(());
    };
    let mut catalogs: BTreeMap<String, Value> = match id {
        // An unreadable cache holds nothing worth keeping once every account is forgotten.
        None => BTreeMap::new(),
        Some(_) => serde_json::from_slice(&bytes).map_err(|_| {
            anyhow::anyhow!("ChatGPT model metadata cache is invalid; rescan from /models")
        })?,
    };
    if let Some(id) = id
        && catalogs.remove(id).is_none()
    {
        return Ok(());
    }
    write_private(&path, &serde_json::to_vec(&catalogs)?)
}

/// Forget all local account registrations, tokens and cached model lists without a network request.
pub fn forget_accounts(dir: &Path) -> Result<()> {
    {
        let _lock = locked_cancellable(&credential_path(dir), &AtomicBool::new(false))?;
        save(dir, &State::default())?;
    }
    forget_cached_catalogs(dir, None)
}
fn codex_request(
    account_id: &str,
    token: &SecretToken,
    url: &str,
    timeout: u64,
) -> Result<ureq::http::Response<ureq::Body>> {
    super::agent_with(timeout, true, None, None)
        .get(url)
        .header("Authorization", format!("Bearer {}", token.as_str()))
        .header("chatgpt-account-id", account_id)
        .header("OpenAI-Beta", "responses=experimental")
        .header("originator", ORIGINATOR)
        .header("version", client_version())
        .header("Accept", "application/json")
        .call()
        .map_err(|_| anyhow::anyhow!("OpenAI Codex model discovery unavailable"))
}
/// Metadata-only discovery, scoped to the selected account, with no stale catalog from an API key.
pub fn discover(
    dir: &Path,
) -> (
    super::catalog::ProviderStatus,
    Vec<super::catalog::ModelEntry>,
) {
    let label = "ChatGPT subscription";
    let outcome = (|| -> Result<(String, Vec<super::catalog::ModelEntry>)> {
        // Discovery (startup, F5, /providers) renews a token older than ten minutes, so a plan
        // bought since sign-in lists its models without signing in again. A failed renewal keeps
        // the stored token; the normal access below reports any real sign-in problem.
        let _ = renew_at(
            dir,
            None,
            Arc::new(AtomicBool::new(false)),
            TOKEN_URL,
            Renew::OlderThan(DISCOVERY_RENEW_AGE),
        );
        let (id, token) = account_token_at(dir, Arc::new(AtomicBool::new(false)), TOKEN_URL)?;
        // The backend lists (and serves) newer models only to a recent enough client version.
        let supplemental = codex_model_metadata();
        let version =
            client_version::refresh(dir, supplemental.as_ref(), client_version::REGISTRY_URL);
        let urls = [
            format!("{BASE_URL}/codex/models?client_version={version}"),
            format!("{BASE_URL}/models?client_version={version}"),
        ];
        let mut response = urls
            .iter()
            .find_map(|url| codex_request(&id, &token, url, 5).ok())
            .ok_or_else(|| anyhow::anyhow!("OpenAI Codex model discovery failed"))?;
        let value = limited_json(&mut response, MAX_CATALOG_JSON, "model catalog")?;
        let catalog = listed_catalog(&value, supplemental.as_ref(), &version)?;
        save_catalog(dir, &id, &catalog)?;
        let models = catalog.models;
        let info = accounts(dir)?
            .into_iter()
            .find(|a| a.client_id == id)
            .map(|a| a.label)
            .unwrap_or_default();
        Ok((
            format!("{info}; model catalog only, first completed request verifies access"),
            models,
        ))
    })();
    let (state, detail, models) = match outcome {
        Ok((detail, models)) => ("reachable", detail, models),
        Err(error) => ("auth-required", format!("{error}"), vec![]),
    };
    (
        super::catalog::ProviderStatus {
            id: PROVIDER.into(),
            label: label.into(),
            base_url: Some(BASE_URL.into()),
            state: state.into(),
            detail,
            models: models.len(),
        },
        models,
    )
}
#[cfg(test)]
fn fetch_models(url: &str, token: &str) -> Result<Vec<super::catalog::ModelEntry>> {
    let mut response = super::agent_with(5, true, None, None)
        .get(url)
        .header("Authorization", format!("Bearer {token}"))
        .call()
        .map_err(|_| anyhow::anyhow!("ChatGPT model discovery unavailable"))?;
    parse_models(&limited_json(
        &mut response,
        MAX_CATALOG_JSON,
        "model catalog",
    )?)
}
fn parse_models(value: &Value) -> Result<Vec<super::catalog::ModelEntry>> {
    let rows = value["models"]
        .as_array()
        .or_else(|| value["data"].as_array())
        .ok_or_else(|| anyhow::anyhow!("invalid OpenAI Codex model catalog"))?;
    Ok(rows
        .iter()
        .filter(|row| {
            row["visibility"]
                .as_str()
                .is_none_or(|visibility| visibility == "list")
        })
        .take(512)
        .filter_map(|row| {
            let slug = row["slug"]
                .as_str()
                .or_else(|| row["id"].as_str())
                .filter(|s| !s.is_empty())?;
            Some(super::catalog::ModelEntry {
                selection: super::model_config::ModelSelection {
                    provider: PROVIDER.into(),
                    model: slug.into(),
                    base_url: Some(BASE_URL.into()),
                    // context_window is Codex's standard default, not the extended capacity.
                    // Validate independently so a malformed maximum still permits a valid default.
                    context_window: ["max_context_window", "context_window"]
                        .into_iter()
                        .filter_map(|key| row[key].as_u64().and_then(|n| u32::try_from(n).ok()))
                        .filter(|n| (2048..=super::model_config::MAX_CONTEXT_WINDOW).contains(n))
                        .max(),
                    ..Default::default()
                },
                label: row["display_name"].as_str().unwrap_or(slug).into(),
                source: "ChatGPT plan (access unverified until inference)".into(),
                available: true,
                metadata: super::catalog::ModelMetadata {
                    image_generation: super::catalog::image_generation_api(row),
                    vision: row["input_modalities"]
                        .as_array()
                        .map(|items| items.iter().any(|item| item == "image")),
                    tools: row["supports_parallel_tool_calls"]
                        .as_bool()
                        .filter(|supported| *supported),
                    reasoning: row["supported_reasoning_levels"]
                        .as_array()
                        .map(|items| !items.is_empty()),
                    ..Default::default()
                },
            })
        })
        .collect())
}

fn codex_model_metadata() -> Option<Value> {
    use crate::platform::fs;
    let home = std::env::var_os("CODEX_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .map(|home| std::path::PathBuf::from(home).join(".codex"))
        })?;
    let path = home.join("models_cache.json");
    let file = fs::open_nofollow_nonblocking(std::fs::OpenOptions::new().read(true), &path).ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file()
        || !fs::owned_by_current_user(&file).ok()?
        || metadata.len() > MAX_CATALOG_JSON
    {
        return None;
    }
    if metadata.modified().ok()?.elapsed().ok()? > Duration::from_secs(7 * 86400) {
        return None;
    }
    let bytes = crate::llm::read_within(file, MAX_CATALOG_JSON)?;
    serde_json::from_slice(&bytes).ok()
}
/// The account's catalog from a listing answered for client version `sent`. A local Codex cache
/// adds models only when a newer client wrote it, since the backend may withhold those from this
/// request. From the same or an older client, the only models it can add are ones the account
/// no longer has; offering them leaves the user selecting a model every request refuses.
fn listed_catalog(value: &Value, codex: Option<&Value>, sent: &str) -> Result<ModelCatalog> {
    build_catalog(
        value,
        codex.filter(|codex| client_version::codex_is_newer(Some(codex), sent)),
    )
}
fn build_catalog(value: &Value, supplemental: Option<&Value>) -> Result<ModelCatalog> {
    use super::profiles::{ModelCapabilities, ModelProfile, ReasoningApi, ReasoningEffort};
    let mut models = parse_models(value)?;
    let mut rows = value["models"]
        .as_array()
        .or_else(|| value["data"].as_array())
        .ok_or_else(|| anyhow::anyhow!("invalid OpenAI Codex model catalog"))?
        .clone();
    if let Some(extra) = supplemental {
        for mut entry in parse_models(extra).unwrap_or_default() {
            if models
                .iter()
                .any(|model| model.selection.model == entry.selection.model)
            {
                continue;
            }
            if rows.iter().any(|row| row["slug"] == entry.selection.model) {
                continue;
            }
            entry.source = "Codex catalog (access unverified until inference)".into();
            if let Some(row) = extra["models"]
                .as_array()
                .and_then(|rows| rows.iter().find(|row| row["slug"] == entry.selection.model))
            {
                rows.push(row.clone());
            }
            models.push(entry);
        }
    }
    let mut profiles = BTreeMap::new();
    for model in &models {
        let Some(row) = rows
            .iter()
            .find(|row| row["slug"] == model.selection.model || row["id"] == model.selection.model)
        else {
            continue;
        };
        let efforts = row["supported_reasoning_levels"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|level| {
                serde_json::from_value::<ReasoningEffort>(level["effort"].clone()).ok()
            })
            .collect::<Vec<_>>();
        let default =
            serde_json::from_value::<ReasoningEffort>(row["default_reasoning_level"].clone())
                .ok()
                .filter(|effort| efforts.contains(effort));
        let profile = ModelProfile {
            provider: PROVIDER.into(),
            model: model.selection.model.clone(),
            reasoning_effort: default,
            capabilities: ModelCapabilities {
                vision: model.metadata.vision,
                image_generation: model.metadata.image_generation,
                reasoning: if efforts.is_empty() {
                    ReasoningApi::None
                } else {
                    ReasoningApi::OpenaiResponses
                },
                reasoning_efforts: efforts,
                ..Default::default()
            },
            ..Default::default()
        };
        profile.validate()?;
        profiles.insert(model.selection.model.clone(), profile);
    }
    Ok(ModelCatalog { models, profiles })
}

#[cfg(any(test, feature = "test-support"))]
pub fn test_catalog(dir: &Path, value: &Value) {
    save_catalog(dir, "oaiapp_test", &build_catalog(value, None).unwrap()).unwrap();
}
#[cfg(any(test, feature = "test-support"))]
pub fn test_account(dir: &Path, expired: bool) {
    let _lock = locked(&credential_path(dir)).unwrap();
    let id = "oaiapp_test";
    let account = Account {
        client_id: CLIENT_ID.into(),
        subject: id.into(),
        email: "test@example.com".into(),
        tokens: Some(Tokens {
            access_token: test_access(id),
            refresh_token: "test-refresh".into(),
            id_token: "test-id".into(),
            expires_at: if expired { 0 } else { now() + 3600 },
            scopes: SCOPE.split_whitespace().map(str::to_owned).collect(),
            earliest_refresh_at: 0,
        }),
    };
    save(
        dir,
        &State {
            active: Some(id.into()),
            accounts: BTreeMap::from([(id.into(), account)]),
        },
    )
    .unwrap();
}
#[cfg(any(test, feature = "test-support"))]
pub fn test_access(account_id: &str) -> String {
    format!(
        "{}.{}.sig",
        URL_SAFE_NO_PAD.encode("{}"),
        URL_SAFE_NO_PAD.encode(
            serde_json::json!({
                "https://api.openai.com/auth":{"chatgpt_account_id":account_id},
                "https://api.openai.com/profile":{"email":"fixture@example.com"}
            })
            .to_string()
        )
    )
}
#[cfg(test)]
fn access_token_at(dir: &Path, cancel: Arc<AtomicBool>, url: &str) -> Result<SecretToken> {
    account_token_at(dir, cancel, url).map(|(_, token)| token)
}
#[cfg(test)]
mod tests;
