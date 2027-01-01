//! Sign-in over RPC (protocol 2): provider `login`, `auth_code`, `auth_cancel`, `logout` and
//! `auth_providers`, and MCP server `mcp_login`/`mcp_logout`. The flows and grant storage are the
//! same owners `/login` and `/mcp login` use.
//!
//! A login runs the owner flow on a worker thread and replies to the request when it finishes.
//! While it runs, the flow emits `auth_url` (open this URL, optionally with a device code),
//! `auth_progress`, and `auth_prompt` (the host answers with `auth_code`). Typed answers are never
//! emitted or logged, and events carry no tokens. The reply carries only the owner's status line.
//! An MCP sign-in is named `mcp:<server>` in its events and in `auth_cancel`.

use super::{Sender, coded};
use crate::config::types::Config;
use crate::llm::oauth::{self, Interaction};
use crate::llm::{
    auth_service::{self, Logout, Target},
    catalog::{self, KeyEndpoint, configured_key_endpoints},
};
use crate::tools::net::web;
use anyhow::{Context, Result, anyhow, bail, ensure};
use dial_protocol::ErrorCode;
use serde_json::{Value, json};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

const PROMPT_TIMEOUT: Duration = Duration::from_secs(600);
const POLL: Duration = Duration::from_millis(50);

/// Minimum negotiated protocol for the sign-in methods.
const MIN_PROTOCOL: u32 = 2;

struct Job {
    provider: String,
    cancel: Arc<AtomicBool>,
}

struct Prompt {
    id: String,
    answer: mpsc::Sender<String>,
}

/// The single sign-in running at a time, and the prompt it is waiting on.
#[derive(Default)]
pub(in crate::rpc) struct AuthState {
    job: Mutex<Option<Job>>,
    prompt: Mutex<Option<Prompt>>,
    next_prompt: AtomicU64,
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl AuthState {
    pub(in crate::rpc) fn cancel_active(&self) {
        if let Some(job) = locked(&self.job).as_ref() {
            job.cancel.store(true, Ordering::SeqCst);
        }
    }

    /// Registers a prompt, announces its id through `emit`, and waits for `answer`. `emit`
    /// receives only the prompt id, never the answer. The wait ends on cancel, on a gone client,
    /// or after [`PROMPT_TIMEOUT`].
    pub(in crate::rpc) fn ask(
        &self,
        emit: impl FnOnce(&str) -> bool,
        cancel: &AtomicBool,
        gone: impl Fn() -> bool,
    ) -> Result<String> {
        let id = format!("p{}", self.next_prompt.fetch_add(1, Ordering::SeqCst) + 1);
        let (answer, receiver) = mpsc::channel();
        *locked(&self.prompt) = Some(Prompt {
            id: id.clone(),
            answer,
        });
        let result = if emit(&id) {
            wait_for_answer(&receiver, cancel, gone)
        } else {
            Err(anyhow!(
                "no client is attached to answer the sign-in prompt"
            ))
        };
        locked(&self.prompt).take();
        result
    }

    /// Delivers the host's answer to the waiting prompt `id`.
    fn answer(&self, id: &str, code: String) -> Result<()> {
        let slot = locked(&self.prompt);
        let Some(prompt) = slot.as_ref().filter(|prompt| prompt.id == id) else {
            bail!("no sign-in prompt is waiting with that prompt_id");
        };
        prompt
            .answer
            .send(code)
            .map_err(|_| anyhow!("the sign-in prompt is no longer waiting"))
    }
}

fn wait_for_answer(
    receiver: &mpsc::Receiver<String>,
    cancel: &AtomicBool,
    gone: impl Fn() -> bool,
) -> Result<String> {
    let deadline = Instant::now() + PROMPT_TIMEOUT;
    loop {
        match receiver.recv_timeout(POLL) {
            Ok(answer) => return Ok(answer),
            Err(RecvTimeoutError::Disconnected) => bail!("sign-in was cancelled"),
            Err(RecvTimeoutError::Timeout) => {}
        }
        if cancel.load(Ordering::SeqCst) || gone() {
            bail!("sign-in was cancelled");
        }
        if Instant::now() >= deadline {
            bail!(
                "sign-in prompt timed out after {} seconds",
                PROMPT_TIMEOUT.as_secs()
            );
        }
    }
}

/// The owner-facing interaction. It forwards flow events to the host without typed secrets.
struct RpcInteraction<E, G> {
    provider: String,
    state: Arc<AuthState>,
    /// Sends one frame to the host; `false` when the frame could not be delivered.
    emit: E,
    /// `true` once the host connection is gone.
    gone: G,
    cancel: Arc<AtomicBool>,
}

impl<E, G> Interaction for RpcInteraction<E, G>
where
    E: Fn(Value) -> bool + Send + Sync,
    G: Fn() -> bool + Send + Sync,
{
    fn auth(&self, url: &str, instructions: Option<&str>) {
        (self.emit)(json!({
            "event":"auth_url",
            "provider": self.provider,
            "url": url,
            "instructions": instructions,
        }));
    }

    fn progress(&self, message: &str) {
        (self.emit)(json!({
            "event":"auth_progress",
            "provider": self.provider,
            "message": message,
        }));
    }

    fn prompt(
        &self,
        message: &str,
        placeholder: Option<&str>,
        allow_empty: bool,
    ) -> Result<String> {
        self.ask(message, placeholder, allow_empty, false)
    }

    fn prompt_secret(
        &self,
        message: &str,
        placeholder: Option<&str>,
        allow_empty: bool,
    ) -> Result<String> {
        self.ask(message, placeholder, allow_empty, true)
    }
}

impl<E, G> RpcInteraction<E, G>
where
    E: Fn(Value) -> bool + Send + Sync,
    G: Fn() -> bool + Send + Sync,
{
    /// `secret`: the answer is a credential; the host masks the field.
    fn ask(
        &self,
        message: &str,
        placeholder: Option<&str>,
        allow_empty: bool,
        secret: bool,
    ) -> Result<String> {
        self.state.ask(
            |prompt_id| {
                (self.emit)(json!({
                    "event":"auth_prompt",
                    "provider": self.provider,
                    "prompt_id": prompt_id,
                    "message": message,
                    "placeholder": placeholder,
                    "allow_empty": allow_empty,
                    "secret": secret,
                }))
            },
            &self.cancel,
            || (self.gone)(),
        )
    }
}

/// Rejects the sign-in methods on ACP and on connections that negotiated protocol 1.
pub(in crate::rpc) fn ensure_v2(out: &Sender) -> Result<()> {
    ensure!(
        out.mapping().is_ok_and(|output| output.acp.is_none()),
        "sign-in methods are not available over ACP"
    );
    ensure!(
        out.protocol() >= MIN_PROTOCOL,
        "sign-in methods need protocol_version {MIN_PROTOCOL}; send hello with that version first"
    );
    Ok(())
}

/// The credential operations used by Desktop setup, also available on ordinary native RPC.
pub(in crate::rpc) fn setup_request(
    state: &Arc<AuthState>,
    out: &Sender,
    user_dir: &Path,
    configured: impl FnOnce() -> Result<Config>,
    method: &str,
    id: &Value,
    params: &Value,
) {
    let reply = || -> Result<Option<Value>> {
        ensure_v2(out)?;
        Ok(Some(match method {
            "auth_providers" => providers(user_dir, configured().ok().as_ref()),
            "login" => {
                start_login(state, out, user_dir, configured, id, params)?;
                return Ok(None);
            }
            "mcp_login" => {
                start_mcp_login(state, out, &configured()?, id, params)?;
                return Ok(None);
            }
            "auth_code" => submit_code(state, params)?,
            "auth_cancel" => cancel_login(state, params)?,
            "logout" => logout(state, user_dir, params)?,
            "remove_api_key" => remove_api_key(state, user_dir, configured, params)?,
            _ => return Err(super::unknown_method()),
        }))
    };
    match reply() {
        Ok(Some(value)) => out.result(id, Ok(value)),
        Err(error) => out.result(id, Err(error)),
        Ok(None) => {} // A flow owns this response now.
    }
}

/// Starts `login`. The request is answered by the worker thread when the flow finishes. Flows
/// that need typed input (`needs_terminal` in `auth_providers`) ask through `auth_prompt`.
/// `configured` loads the saved configuration, and is called only for an `api-key:` ID that is
/// neither in the catalog nor a search service.
pub(in crate::rpc) fn start_login(
    state: &Arc<AuthState>,
    out: &Sender,
    user_dir: &Path,
    configured: impl FnOnce() -> Result<Config>,
    id: &Value,
    params: &Value,
) -> Result<()> {
    let provider = params["provider"].as_str().context("provider required")?;
    if provider.starts_with("api-key:") {
        let user_dir = user_dir.to_owned();
        let p = key_endpoint(provider, configured)?;
        let provider = provider.to_owned();
        return spawn_flow(state, out, id, provider.clone(), move |ui, cancel| {
            let mut key = ui.prompt_secret(&format!("API key for {}", p.label), None, false)?;
            ensure!(!cancel.load(Ordering::SeqCst), "setup cancelled");
            catalog::verify_and_save_credential(&user_dir, &p.id, &p.base_url, &mut key)?;
            Ok(json!({"provider":provider,"message":"API key saved"}))
        });
    }
    let target = rpc_target(provider)?;
    let store = target.bind(user_dir)?;
    spawn_flow(state, out, id, target.id().to_owned(), move |ui, cancel| {
        let message = store.login(None, oauth::Login { ui, cancel })?;
        Ok(json!({"provider":target.id(),"message":message}))
    })
}

/// Starts `mcp_login` for the configured remote server `params.server`, as `/mcp login` does.
/// The grant applies when the server next connects: `apply_settings {reconnect: true}`.
pub(in crate::rpc) fn start_mcp_login(
    state: &Arc<AuthState>,
    out: &Sender,
    config: &Config,
    id: &Value,
    params: &Value,
) -> Result<()> {
    let name = mcp_server(params)?;
    let server = config.mcp.get(name).cloned().ok_or_else(|| {
        coded(
            ErrorCode::NotFound,
            format!("MCP server `{name}` is not configured"),
        )
    })?;
    let user_dir = config.user_dir.clone();
    let name = name.to_owned();
    spawn_flow(state, out, id, format!("mcp:{name}"), move |ui, cancel| {
        crate::tools::integrations::mcp::login(&user_dir, &name, &server, ui, cancel)
            .map(|message| json!({"server": name, "message": message}))
    })
}

/// `mcp_logout`: removes the stored sign-in for `params.server`, cancelling a running one.
pub(in crate::rpc) fn mcp_logout(
    state: &AuthState,
    user_dir: &Path,
    params: &Value,
) -> Result<Value> {
    let name = mcp_server(params)?;
    let job = format!("mcp:{name}");
    if let Some(running) = locked(&state.job)
        .as_ref()
        .filter(|running| running.provider == job)
    {
        running.cancel.store(true, Ordering::SeqCst);
    }
    let removed = crate::tools::integrations::mcp::logout(user_dir, name)?;
    Ok(json!({"server": name, "removed": removed}))
}

fn mcp_server(params: &Value) -> Result<&str> {
    params["server"]
        .as_str()
        .filter(|name| !name.is_empty())
        .ok_or_else(|| coded(ErrorCode::InvalidParams, "server required"))
}

/// Runs one sign-in on a worker thread, answering `id` when it ends. One runs at a time.
fn spawn_flow(
    state: &Arc<AuthState>,
    out: &Sender,
    id: &Value,
    provider: String,
    flow: impl FnOnce(&dyn Interaction, Arc<AtomicBool>) -> Result<Value> + Send + 'static,
) -> Result<()> {
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut job = locked(&state.job);
        ensure!(job.is_none(), "an authentication action is already running");
        *job = Some(Job {
            provider: provider.clone(),
            cancel: cancel.clone(),
        });
    }
    let state = state.clone();
    let out = out.clone();
    let id = id.clone();
    std::thread::spawn(move || {
        let emit_out = out.clone();
        let gone_out = out.clone();
        let ui = RpcInteraction {
            provider,
            state: state.clone(),
            emit: move |frame| emit_out.emit(frame),
            gone: move || gone_out.unavailable(),
            cancel: cancel.clone(),
        };
        let result = flow(&ui, cancel);
        *locked(&state.job) = None;
        out.result(&id, result);
    });
    Ok(())
}

/// `auth_code`: the host's answer to an `auth_prompt`. The answer is not echoed back.
pub(in crate::rpc) fn submit_code(state: &AuthState, params: &Value) -> Result<Value> {
    let prompt_id = params["prompt_id"].as_str().context("prompt_id required")?;
    let code = params["code"].as_str().context("code must be a string")?;
    state.answer(prompt_id, code.to_owned())?;
    Ok(json!({"received": true}))
}

/// `auth_cancel`: aborts the running sign-in for `provider`.
pub(in crate::rpc) fn cancel_login(state: &AuthState, params: &Value) -> Result<Value> {
    let provider = params["provider"].as_str().context("provider required")?;
    let job = locked(&state.job);
    let Some(job) = job.as_ref().filter(|job| job.provider == provider) else {
        bail!("no sign-in for {provider} is running");
    };
    job.cancel.store(true, Ordering::SeqCst);
    Ok(json!({"provider": provider, "cancelling": true}))
}

/// Resolve only the opaque inventory IDs used by login and removal, never a caller's URL: a
/// catalog endpoint, a search service, else the custom endpoint saved under that ID, whose URL comes from the
/// saved configuration.
fn key_endpoint(
    provider: &str,
    configured: impl FnOnce() -> Result<Config>,
) -> Result<KeyEndpoint> {
    let unknown = || coded(ErrorCode::InvalidParams, "unknown API-key provider");
    let id = provider.strip_prefix("api-key:").ok_or_else(unknown)?;
    if let Some(p) = catalog::key_providers().find(|p| p.id == id) {
        return Ok(KeyEndpoint {
            id: p.id.clone(),
            label: p.label.clone(),
            base_url: p.base_url.clone(),
        });
    }
    if let Some(key) = web::SEARCH_KEYS
        .iter()
        .map(web::SearchKey::endpoint)
        .find(|endpoint| endpoint.id == id)
    {
        return Ok(key);
    }
    configured_key_endpoints(&configured()?)
        .find(|endpoint| endpoint.id == id)
        .ok_or_else(unknown)
}

pub(in crate::rpc) fn remove_api_key(
    state: &AuthState,
    user_dir: &Path,
    configured: impl FnOnce() -> Result<Config>,
    params: &Value,
) -> Result<Value> {
    if params["confirm"].as_bool() != Some(true) {
        return Err(coded(
            ErrorCode::InvalidParams,
            "removal requires confirm:true",
        ));
    }
    let provider = params["provider"].as_str().unwrap_or_default();
    let endpoint = key_endpoint(provider, configured)?;
    if locked(&state.job).is_some() {
        return Err(coded(
            ErrorCode::Busy,
            "finish or cancel sign-in before removing a key",
        ));
    }
    catalog::remove_credential(user_dir, &endpoint.base_url)?;
    Ok(json!({"provider": provider}))
}

fn rpc_target(provider: &str) -> Result<Target> {
    Target::canonical(provider)
        .with_context(|| format!("unknown provider {provider:?}; call auth_providers"))
}

/// Cancel matching OAuth jobs; subscription logout requires an idle sign-in worker.
pub(in crate::rpc) fn logout(state: &AuthState, user_dir: &Path, params: &Value) -> Result<Value> {
    let provider = params["provider"].as_str().context("provider required")?;
    let target = rpc_target(provider)?;
    if let Target::OAuth(id) = target {
        if let Some(job) = locked(&state.job).as_ref().filter(|job| job.provider == id) {
            job.cancel.store(true, Ordering::SeqCst);
        }
    } else {
        ensure!(
            locked(&state.job).is_none(),
            "finish or cancel sign-in before signing out"
        );
    }
    let scope = if target == Target::OpenAi {
        Logout::ActiveChatGpt
    } else {
        Logout::AllLocal
    };
    let message = target.bind(user_dir)?.logout(scope)?;
    Ok(json!({"provider":provider,"message":message}))
}

/// `auth_providers`: sign-in providers with their signed-in state, catalog key providers, web search
/// services with the order `auto` tries them, and (given the saved configuration) the custom
/// endpoints that take a key.
pub(in crate::rpc) fn providers(user_dir: &Path, config: Option<&Config>) -> Value {
    // Unlike the interactive listing, this response does not include account identities.
    let providers: Vec<_> = auth_service::list_providers(user_dir).into_iter().map(|row| {
        json!({"provider":row.provider,"name":row.name,"signed_in":row.signed_in,"needs_terminal":row.needs_terminal})
    }).collect();
    let saved = catalog::stored_credential_urls(user_dir);
    let key_providers: Vec<_> = catalog::key_providers()
        .map(|p| {
            json!({
                "provider": format!("api-key:{}", p.id), "name":p.label,
                "key_saved":saved.contains(&p.base_url), "can_remove":true
            })
        })
        .collect();
    let endpoint_keys: Vec<_> = config
        .into_iter()
        .flat_map(configured_key_endpoints)
        .map(|endpoint| {
            json!({
                "provider": format!("api-key:{}", endpoint.id), "name": endpoint.label,
                "key_saved": saved.contains(&endpoint.base_url), "can_remove": true
            })
        })
        .collect();
    let search_keys: Vec<_> = web::SEARCH_KEYS
        .iter()
        .map(|key| {
            let endpoint = key.endpoint();
            json!({
                "provider": format!("api-key:{}", endpoint.id), "name": key.label,
                "key_saved": saved.contains(&endpoint.base_url), "can_remove": true,
                "service": key.name(), "variable": key.variable(),
                "in_environment": key.in_environment(), "key_url": key.key_url
            })
        })
        .collect();
    json!({
        "providers": providers, "key_providers": key_providers, "endpoint_keys": endpoint_keys,
        "search_keys": search_keys, "search_order": web::auto_search_order(user_dir)
    })
}

/// `auth_accounts`: list, select, or remove stored OAuth and ChatGPT accounts.
pub(in crate::rpc) fn accounts(
    state: &AuthState,
    user_dir: &Path,
    params: &Value,
) -> Result<Value> {
    let provider = params["provider"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            coded(
                ErrorCode::InvalidParams,
                "auth_accounts requires params.provider",
            )
        })?;
    let action = params["action"].as_str().unwrap_or("list");
    let failed = |error: anyhow::Error| coded(ErrorCode::Failed, format!("{error:#}"));
    let target = rpc_target(provider).map_err(failed)?;
    let store = target.bind(user_dir).map_err(failed)?;
    match action {
        "list" => {}
        "select" | "remove" => {
            let key = params["key"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    coded(
                        ErrorCode::InvalidParams,
                        format!("{action} requires params.key"),
                    )
                })?;
            if target == Target::OpenAi && locked(&state.job).is_some() {
                return Err(coded(
                    ErrorCode::Failed,
                    "finish or cancel sign-in before changing ChatGPT accounts",
                ));
            }
            if action == "select" {
                store.select(key).map_err(failed)?;
            } else {
                store.logout(Logout::Account(key)).map_err(failed)?;
            }
        }
        other => {
            return Err(coded(
                ErrorCode::InvalidParams,
                format!("unknown auth_accounts action {other:?}; expected list, select, or remove"),
            ));
        }
    }
    let accounts = store.accounts().map_err(failed)?;
    Ok(json!({ "provider": provider, "accounts": accounts }))
}

#[cfg(test)]
mod tests;
