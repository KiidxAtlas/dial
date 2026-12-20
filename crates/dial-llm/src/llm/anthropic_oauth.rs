//! Anthropic subscription OAuth for the official Messages API.
use super::auth::SecretToken;
use super::oauth::Login;
use super::oauth::util::{parse_query, pkce_challenge, random_urlsafe, with_query};
use crate::config::settings_store::{locked_cancellable, locked_for, write_private};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    io::Read,
    net::{TcpListener, TcpStream},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const CLIENT_ID: &str = "9d1c250a-e61b-44d9-88ed-5944d1962f5e";
const AUTHORIZE_URL: &str = "https://claude.ai/oauth/authorize";
const TOKEN_URL: &str = "https://api.anthropic.com/v1/oauth/token";
const FILE: &str = "anthropic-subscription.json";
const CALLBACK_PORT: u16 = 54545;
const CALLBACK_PATH: &str = "/callback";
const SCOPES: &str = "org:create_api_key user:profile user:inference user:sessions:claude_code user:mcp_servers user:file_upload";

/// Credential file protected independently from other subscription-store data.
pub fn credential_path(dir: &Path) -> std::path::PathBuf {
    super::credential_store::subscription_path(dir, FILE)
}
const MAX_JSON: u64 = 64 * 1024;

#[derive(Default, Serialize, Deserialize)]
struct State {
    #[serde(default)]
    tokens: Option<Tokens>,
}
#[derive(Clone, Serialize, Deserialize)]
struct Tokens {
    access_token: String,
    refresh_token: String,
    expires_at: u64,
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn cancelled(cancel: &AtomicBool) -> Result<()> {
    ensure!(
        !cancel.load(Ordering::SeqCst),
        "Anthropic sign-in cancelled"
    );
    Ok(())
}
fn load(dir: &Path) -> Result<State> {
    let Some(bytes) = crate::platform::atomic::read_private(&credential_path(dir))? else {
        return Ok(State::default());
    };
    serde_json::from_slice(&bytes).context("Anthropic subscription credentials are invalid")
}
fn save(dir: &Path, state: &State) -> Result<()> {
    write_private(&credential_path(dir), &serde_json::to_vec(state)?)
}
pub fn signed_in(dir: &Path) -> bool {
    signed_in_checked(dir).unwrap_or(false)
}
/// Like [`signed_in`], but a missing credential file is `Ok(false)` while an unreadable or corrupt
/// one is an error, so callers that report status can say why instead of showing "not signed in".
pub fn signed_in_checked(dir: &Path) -> Result<bool> {
    Ok(load(dir)?.tokens.is_some())
}
fn authorization_url(redirect: &str, state: &str, verifier: &str) -> String {
    with_query(
        AUTHORIZE_URL,
        &[
            ("code", "true"),
            ("client_id", CLIENT_ID),
            ("response_type", "code"),
            ("redirect_uri", redirect),
            ("scope", SCOPES),
            ("state", state),
            ("code_challenge", &pkce_challenge(verifier)),
            ("code_challenge_method", "S256"),
        ],
    )
}
fn callback_code(
    stream: &mut TcpStream,
    expected_state: &str,
    cancel: &AtomicBool,
) -> Result<String> {
    let started = std::time::Instant::now();
    let (bytes, _) = super::oauth::util::read_callback_head::<1024>(
        16 * 1024,
        "Anthropic OAuth callback too large",
        |chunk, _| loop {
            match stream.read(chunk) {
                Ok(n) => return Ok(n),
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock
                            | std::io::ErrorKind::TimedOut
                            | std::io::ErrorKind::Interrupted
                    ) =>
                {
                    cancelled(cancel)?;
                    ensure!(
                        started.elapsed() < Duration::from_secs(2),
                        "Anthropic OAuth callback timed out"
                    );
                }
                Err(e) => return Err(e.into()),
            }
        },
    )?;
    let target = super::oauth::util::callback_target(&bytes)?;
    let uri: ureq::http::Uri = target.parse().context("invalid OAuth callback URL")?;
    ensure!(
        uri.path() == CALLBACK_PATH,
        "unexpected OAuth callback path"
    );
    let mut fields = parse_query(uri.query().unwrap_or_default())?;
    ensure!(
        fields.get("state").is_some_and(|s| s == expected_state),
        "Anthropic OAuth state did not match"
    );
    if fields.contains_key("error") {
        anyhow::bail!("Anthropic sign-in was declined");
    }
    fields
        .remove("code")
        .filter(|s| !s.is_empty())
        .context("Anthropic OAuth callback did not contain a code")
}
fn read_callback(listener: &TcpListener, state: &str, cancel: &AtomicBool) -> Result<String> {
    let deadline = std::time::Instant::now() + Duration::from_secs(180);
    super::oauth::util::wait_callback(
        listener,
        cancel,
        deadline,
        "Anthropic sign-in timed out; try again from /providers",
        |stream| {
            // macOS accepted sockets inherit the listener's non-blocking mode, which makes the
            // callback read fail with WouldBlock before the browser request arrives.
            stream.set_nonblocking(false)?;
            stream.set_read_timeout(Some(Duration::from_millis(100)))?;
            let result = callback_code(stream, state, cancel);
            let accepted = result.is_ok();
            let declined = result
                .as_ref()
                .err()
                .is_some_and(|error| error.to_string() == "Anthropic sign-in was declined");
            let body = if accepted {
                "Anthropic authorization received. Return to Dial."
            } else {
                "This is not the active Anthropic authorization callback."
            };
            super::oauth::util::respond(stream, accepted, body);
            if accepted || declined {
                return result.map(Some);
            }
            Ok(None)
        },
    )
}
fn request_token(body: Value, cancel: Arc<AtomicBool>) -> Result<Value> {
    request_token_at(TOKEN_URL, body, cancel)
}
fn request_token_at(url: &str, body: Value, cancel: Arc<AtomicBool>) -> Result<Value> {
    let mut response = super::agent_with(30, true, Some(cancel), None)
        .post(url)
        .header("Content-Type", "application/json")
        .header("anthropic-beta", super::anthropic::CLAUDE_OAUTH_BETA)
        .header(
            "User-Agent",
            "anthropic-sdk-typescript/0.112.1 userOAuthProvider",
        )
        .send_json(&body)
        .map_err(|_| anyhow::anyhow!("Anthropic OAuth token request failed"))?;
    let status = response.status().as_u16();
    let mut bytes = Vec::new();
    response
        .body_mut()
        .as_reader()
        .take(MAX_JSON + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= MAX_JSON,
        "Anthropic OAuth response exceeded the size limit"
    );
    ensure!(
        (200..300).contains(&status),
        "Anthropic OAuth token request returned HTTP {status}"
    );
    serde_json::from_slice(&bytes).context("invalid Anthropic OAuth token response")
}
fn tokens(value: &Value, previous: Option<&Tokens>) -> Result<Tokens> {
    let access = value["access_token"]
        .as_str()
        .filter(|s| !s.is_empty())
        .context("Anthropic OAuth response has no access token")?
        .to_owned();
    let refresh = value["refresh_token"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| previous.map(|p| p.refresh_token.clone()))
        .context("Anthropic OAuth response has no refresh token")?;
    ensure!(
        access.bytes().all(|b| b.is_ascii_graphic())
            && refresh.bytes().all(|b| b.is_ascii_graphic()),
        "invalid Anthropic OAuth token"
    );
    let expires = value["expires_in"].as_u64().unwrap_or(3600);
    Ok(Tokens {
        access_token: access,
        refresh_token: refresh,
        expires_at: now().saturating_add(expires),
    })
}
const PASTE_INSTRUCTIONS: &str = "The local callback port 54545 is unavailable: after signing in, paste the full redirect URL from the browser address bar.";
/// Pasted redirect URL, query string, or `code#state`. A pasted `state` must match the one we sent.
fn paste_code(login: &Login<'_>, state: &str) -> Result<String> {
    let input = login
        .ui
        .prompt_secret("Redirect URL or authorization code", None, false)?;
    let (code, received) = super::oauth::util::parse_pasted_code(&input)?;
    if let Some(received) = received {
        ensure!(received == state, "Anthropic OAuth state did not match");
    }
    Ok(code)
}
pub fn login(dir: &Path, login: &Login<'_>) -> Result<String> {
    let cancel = &login.cancel;
    // The loopback listener is the normal path. When port 54545 is busy the redirect still goes to
    // the same registered address; the user pastes the URL from the address bar instead.
    let listener = super::oauth::util::bind_callback("localhost", CALLBACK_PORT).ok();
    let redirect = format!("http://localhost:{CALLBACK_PORT}{CALLBACK_PATH}");
    let state = random_urlsafe(32);
    let verifier = random_urlsafe(32);
    cancelled(cancel)?;
    let instructions = listener.is_none().then_some(PASTE_INSTRUCTIONS);
    login.open(
        &authorization_url(&redirect, &state, &verifier),
        instructions,
    );
    let code = match &listener {
        Some(listener) => read_callback(listener, &state, cancel)?,
        None => paste_code(login, &state)?,
    };
    cancelled(cancel)?;
    let value = request_token(
        json!({"grant_type":"authorization_code","client_id":CLIENT_ID,"code":code,"redirect_uri":redirect,"code_verifier":verifier,"state":state}),
        cancel.clone(),
    )?;
    let tokens = tokens(&value, None)?;
    let _lock = locked_cancellable(&credential_path(dir), cancel)?;
    cancelled(cancel)?;
    save(
        dir,
        &State {
            tokens: Some(tokens),
        },
    )?;
    Ok("Claude subscription signed in; choose an Anthropic model in /models".into())
}
pub fn access_token(dir: &Path, cancel: Arc<AtomicBool>) -> Result<SecretToken> {
    access_token_at(dir, TOKEN_URL, cancel).context(
        "Claude subscription authentication failed; sign in again in /providers to repair credentials",
    )
}
fn access_token_at(dir: &Path, token_url: &str, cancel: Arc<AtomicBool>) -> Result<SecretToken> {
    let _lock = locked_cancellable(&credential_path(dir), &cancel)?;
    let mut state = load(dir)?;
    let previous = state
        .tokens
        .as_ref()
        .context("sign in with Claude subscription from /providers first")?;
    if previous.expires_at <= now() + 300 {
        let value = request_token_at(
            token_url,
            json!({"grant_type":"refresh_token","client_id":CLIENT_ID,"refresh_token":previous.refresh_token}),
            cancel,
        )?;
        state.tokens = Some(tokens(&value, state.tokens.as_ref())?);
        save(dir, &state)?;
    }
    let token = state.tokens.as_ref().unwrap().access_token.clone();
    Ok(SecretToken::new(token))
}
pub fn sign_out(dir: &Path) -> Result<String> {
    let _lock = locked_for(&credential_path(dir), None, Duration::from_secs(2))?;
    let mut state = load(dir)?;
    state.tokens = None;
    save(dir, &state)?;
    Ok("Claude subscription signed out of Dial".into())
}
#[cfg(test)]
mod tests;
