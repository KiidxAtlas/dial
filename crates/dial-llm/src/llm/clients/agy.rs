//! Antigravity CLI (`agy`) driven over the Agent Client Protocol (`agy acp`).
//!
//! Google's Antigravity terms allow third-party UIs to run the unmodified `agy` harness through
//! its supported interfaces (ACP), but not to use Antigravity credentials or models directly.
//! So this provider never sees a Google credential and never sends Dial's tool schemas: `agy`
//! signs in itself, runs its own agent loop and tools in the workspace, and Dial is the client
//! UI. Dial sends each user turn, streams `agy`'s reply and thinking, shows its tools as ordinary
//! (display-only) tool rows, and routes any permission requests `agy` still emits to Dial's `ask`
//! question tool.
//! On supported CLI versions, eligible interactive requests can use `agy`'s native Auto mode.

mod client;
mod render;
#[cfg(test)]
mod tests;

use super::transports::{Exchange, OnText, Route};
use super::{Chat, Interrupted, Reply, StreamEvent, ToolCall};
use crate::config::types::LiveApproval;
use anyhow::{Context, Result, anyhow, bail};
use client::{Client, Message};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// Provider id in the catalog and model picker.
pub const PROVIDER: &str = "antigravity-cli";
/// Informational base URL; requests go to the local `agy` process, never to this host.
pub const BASE_URL: &str = "https://antigravity.google";
/// Keeps whichever model `agy` is configured to use.
pub const DEFAULT_MODEL: &str = "default";
/// Context size `agy` reports for its sessions (`usage_update.size`).
pub const CONTEXT_WINDOW: u32 = 1_048_576;
/// Overrides the `agy` binary location.
const PATH_ENV: &str = "DIAL_AGY_PATH";
/// Dial's human-question tool; permission requests are asked through it.
const ASK_TOOL: &str = "ask";
/// Tool-call ids Dial sees for `agy` permission questions.
const PERMISSION_CALL: &str = "agy-permission-";
/// Question id inside the `ask` call.
const PERMISSION_QUESTION: &str = "permission";
/// `agy` may run long tools without updates; give up only after this much total silence.
const SILENCE: Duration = Duration::from_secs(30 * 60);
/// How long a cancelled or abandoned turn may take to settle before a new prompt.
const SETTLE: Duration = Duration::from_secs(20);
/// Earlier conversation forwarded when `agy` joins a chat that already has history.
const MAX_HISTORY_CHARS: usize = 24_000;
/// Transcript size for one-shot side requests (titles, summaries).
const MAX_ONE_SHOT_CHARS: usize = 400_000;

/// The `agy` binary: `DIAL_AGY_PATH`, then `PATH`, then the installer's `~/.local/bin`.
pub fn binary() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os(PATH_ENV).filter(|value| !value.is_empty()) {
        return Some(PathBuf::from(path));
    }
    let name = if cfg!(windows) { "agy.exe" } else { "agy" };
    std::env::var_os("PATH")
        .into_iter()
        .flat_map(|paths| std::env::split_paths(&paths).collect::<Vec<_>>())
        .chain(std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local").join("bin")))
        .map(|dir| dir.join(name))
        .find(|path| path.is_file())
}

/// One Dial conversation bound to one `agy` session.
struct Conversation {
    client: Arc<Client>,
    session: String,
    model: Option<String>,
    mode: Option<client::SessionMode>,
    updates: Receiver<Message>,
    /// A prompt still running in `agy` (cancelled, or waiting on a permission answer).
    in_flight: Option<u64>,
    parked: Option<Parked>,
}

/// A permission request waiting for the user's answer through `ask`.
struct Parked {
    call_id: String,
    request_id: Value,
    options: Vec<render::PermissionOption>,
    turn: Turn,
}

struct PermissionPolicy<'a> {
    can_ask: bool,
    approval: Option<&'a LiveApproval>,
}

/// What one prompt has produced so far; it continues across permission round trips.
#[derive(Default)]
struct Turn {
    text: String,
    reasoning: String,
    tools: Vec<super::ProviderTool>,
}

static CONVERSATIONS: LazyLock<Mutex<HashMap<String, Conversation>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub(in crate::llm) fn exchange(route: &Route<'_>, call: Exchange<'_, '_>) -> Result<Reply> {
    let Exchange {
        req,
        on_text,
        on_event,
        limits: super::Limits { interrupt, .. },
        ..
    } = call;
    let cwd = workspace(route)?;
    let model = (route.model != DEFAULT_MODEL && !route.model.is_empty()).then_some(route.model);
    let Some(session_id) = route.session_id.filter(|_| !req.tools.is_empty()) else {
        // Side requests (titles, summaries) get a fresh session that never touches the chat's.
        return one_shot(&cwd, model, req, on_text, &interrupt, on_event);
    };
    let can_ask = req
        .tools
        .iter()
        .any(|tool| tool["function"]["name"] == ASK_TOOL);
    let key = conversation_key(session_id, &cwd);
    let parked = CONVERSATIONS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&key);
    let mut conversation = match parked {
        Some(conversation) if conversation.client.alive() => conversation,
        _ => open(&cwd, None)?,
    };
    let result = run(
        &mut conversation,
        req,
        model,
        PermissionPolicy {
            can_ask,
            approval: route.approval,
        },
        on_text,
        &interrupt,
        on_event,
    );
    if conversation.client.alive() {
        CONVERSATIONS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key, conversation);
    }
    result
}

/// Close every `agy` session bound to `session_id` (new chat, reset, provider switch).
pub(in crate::llm) fn forget(session_id: &str) {
    let prefix = format!("{session_id}\0");
    let removed: Vec<Conversation> = {
        let mut map = CONVERSATIONS.lock().unwrap_or_else(PoisonError::into_inner);
        let keys: Vec<String> = map
            .keys()
            .filter(|key| key.starts_with(&prefix))
            .cloned()
            .collect();
        keys.iter().filter_map(|key| map.remove(key)).collect()
    };
    for mut conversation in removed {
        abandon(&mut conversation);
        conversation.client.close_session(&conversation.session);
    }
}

fn conversation_key(session_id: &str, cwd: &Path) -> String {
    format!("{session_id}\0{}", cwd.display())
}

fn workspace(route: &Route<'_>) -> Result<PathBuf> {
    let dir = match route.cwd {
        Some(dir) if !dir.as_os_str().is_empty() => dir.to_path_buf(),
        _ => std::env::current_dir().context("Antigravity CLI needs a workspace directory")?,
    };
    dir.canonicalize()
        .with_context(|| format!("Antigravity CLI workspace {} is unavailable", dir.display()))
}

/// Start (or reuse) the `agy acp` process for `cwd` and open a new session on it.
fn open(cwd: &Path, model: Option<&str>) -> Result<Conversation> {
    let client = Client::for_workspace(cwd)?;
    let session = client.new_session(cwd)?;
    let mut conversation = Conversation {
        client,
        session: session.id,
        model: session.model,
        mode: session.mode,
        updates: session.updates,
        in_flight: None,
        parked: None,
    };
    if let Some(model) = model {
        select_model(&mut conversation, model)?;
    }
    Ok(conversation)
}

fn select_model(conversation: &mut Conversation, model: &str) -> Result<()> {
    if conversation.model.as_deref() == Some(model) {
        return Ok(());
    }
    conversation
        .client
        .request(
            "session/set_model",
            json!({"sessionId": conversation.session, "modelId": model}),
        )
        .with_context(|| format!("Antigravity CLI could not switch to model `{model}`; run `agy models` for the models your account offers"))?;
    conversation.model = Some(model.to_owned());
    Ok(())
}

fn run(
    conversation: &mut Conversation,
    req: &Chat,
    model: Option<&str>,
    permissions: PermissionPolicy<'_>,
    on_text: OnText<'_, '_>,
    interrupt: &Arc<AtomicBool>,
    on_event: &mut dyn FnMut(&StreamEvent) -> bool,
) -> Result<Reply> {
    if conversation.parked.is_none() {
        settle(conversation);
    }
    if let Err(error) = sync_mode(conversation, &permissions) {
        abandon(conversation);
        return Err(error);
    }
    let turn = match conversation.parked.take() {
        Some(parked) => match render::permission_answer(req, &parked.call_id, &parked.options) {
            Some(option) => {
                conversation.client.respond(
                    &parked.request_id,
                    json!({"outcome": {"outcome": "selected", "optionId": option}}),
                );
                Some(parked.turn)
            }
            None => {
                // The question was not answered (new message, cancel, model switch): settle it.
                conversation.client.respond(
                    &parked.request_id,
                    json!({"outcome": {"outcome": "cancelled"}}),
                );
                abandon(conversation);
                settle(conversation);
                None
            }
        },
        None => None,
    };
    let turn = match turn {
        Some(turn) => turn,
        None => {
            if let Some(model) = model {
                select_model(conversation, model)?;
            }
            let history = conversation_is_new(conversation);
            let prompt = render::prompt(req, history.then_some(MAX_HISTORY_CHARS))?;
            let id = conversation
                .client
                .start_prompt(&conversation.session, prompt)?;
            conversation.in_flight = Some(id);
            Turn::default()
        }
    };
    drive(
        conversation,
        turn,
        &permissions,
        on_text,
        interrupt,
        on_event,
    )
}

fn sync_mode(conversation: &mut Conversation, permissions: &PermissionPolicy<'_>) -> Result<()> {
    if let Some(mode) = &mut conversation.mode {
        let auto = permissions.can_ask
            && permissions
                .approval
                .is_some_and(|approval| approval.get().is_automatic());
        mode.sync(auto, |mode_id| {
            conversation.client.request(
                "session/set_mode",
                json!({"sessionId": conversation.session, "modeId": mode_id}),
            )?;
            Ok(())
        })
        .context("Antigravity CLI could not switch approval mode")?;
    }
    Ok(())
}

/// A session that has not completed a prompt yet receives earlier chat history once.
fn conversation_is_new(conversation: &Conversation) -> bool {
    conversation.client.prompts(&conversation.session) == 0
}

/// Stream one prompt until it ends or asks for permission.
fn drive(
    conversation: &mut Conversation,
    mut turn: Turn,
    permissions: &PermissionPolicy<'_>,
    on_text: OnText<'_, '_>,
    interrupt: &Arc<AtomicBool>,
    on_event: &mut dyn FnMut(&StreamEvent) -> bool,
) -> Result<Reply> {
    let prompt = conversation
        .in_flight
        .context("Antigravity CLI has no running prompt")?;
    let mut last = Instant::now();
    loop {
        if interrupt.load(std::sync::atomic::Ordering::SeqCst) {
            conversation.client.cancel(&conversation.session);
            return Err(Interrupted.into());
        }
        // The provider owns its tool loop. Apply mode changes on this same ACP session
        // even when it hasn't sent a chunk, and cancel rather than run on with stale policy.
        if permissions.approval.is_some()
            && let Err(error) = sync_mode(conversation, permissions)
        {
            conversation.client.cancel(&conversation.session);
            return Err(error);
        }
        let message = match conversation
            .updates
            .recv_timeout(Duration::from_millis(100))
        {
            Ok(message) => message,
            Err(RecvTimeoutError::Timeout) => {
                if last.elapsed() > SILENCE {
                    conversation.client.cancel(&conversation.session);
                    bail!(
                        "Antigravity CLI sent nothing for {} minutes; the turn was cancelled",
                        SILENCE.as_secs() / 60
                    );
                }
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => {
                conversation.in_flight = None;
                bail!(
                    "Antigravity CLI exited during the turn{}",
                    conversation.client.failure()
                );
            }
        };
        last = Instant::now();
        match message {
            Message::Response { id, result } if id == prompt => {
                conversation.in_flight = None;
                conversation.client.prompt_finished(&conversation.session);
                let result = result.map_err(|error| anyhow!(client::describe_error(&error)))?;
                return finish(turn, &result);
            }
            Message::Response { .. } => {}
            Message::Notification { method, params } => {
                if method == "session/update" {
                    apply_update(&mut turn, &params["update"], on_text, on_event)?;
                }
            }
            Message::Request { id, method, params } => {
                if method != "session/request_permission" {
                    conversation
                        .client
                        .respond_error(&id, -32601, "method not supported by Dial");
                    continue;
                }
                let options = render::permission_options(&params);
                if permissions.can_ask && !options.is_empty() {
                    let call_id = format!("{PERMISSION_CALL}{}", client::request_key(&id));
                    let arguments = render::permission_question(&params, &options);
                    let reply = Reply {
                        text: turn.text.clone(),
                        reasoning: turn.reasoning.clone(),
                        tool_calls: vec![ToolCall {
                            id: call_id.clone(),
                            name: ASK_TOOL.into(),
                            arguments,
                            malformed_arguments: false,
                        }],
                        finish_reason: "tool_calls".into(),
                        ..Reply::default()
                    };
                    conversation.parked = Some(Parked {
                        call_id,
                        request_id: id,
                        options,
                        turn,
                    });
                    return Ok(reply);
                }
                // Without a way to ask the user, nothing is approved on their behalf.
                let denied = render::reject_option(&options);
                let note = format!(
                    "\n[agy] Denied: {} (Dial cannot ask for approval here)\n",
                    render::tool_title(&params["toolCall"])
                );
                status(note, on_event)?;
                match denied {
                    Some(option) => conversation.client.respond(
                        &id,
                        json!({"outcome": {"outcome": "selected", "optionId": option}}),
                    ),
                    None => conversation
                        .client
                        .respond(&id, json!({"outcome": {"outcome": "cancelled"}})),
                }
            }
        }
    }
}

fn apply_update(
    turn: &mut Turn,
    update: &Value,
    on_text: OnText<'_, '_>,
    on_event: &mut dyn FnMut(&StreamEvent) -> bool,
) -> Result<()> {
    match update["sessionUpdate"].as_str().unwrap_or_default() {
        "agent_message_chunk" => {
            let text = render::content_text(&update["content"]);
            if text.is_empty() {
                return Ok(());
            }
            if let Some(callback) = on_text.as_deref_mut()
                && !callback(&text)
            {
                return Err(Interrupted.into());
            }
            turn.text.push_str(&text);
        }
        "agent_thought_chunk" => {
            let text = render::content_text(&update["content"]);
            if !text.is_empty() {
                reason(turn, &text, on_event)?;
            }
        }
        "tool_call" | "tool_call_update" => {
            let event = match render::tool_update(&mut turn.tools, update) {
                Some(tool) => StreamEvent::ProviderTool(tool),
                None => StreamEvent::Activity,
            };
            if !on_event(&event) {
                return Err(Interrupted.into());
            }
        }
        "plan" => {
            let plan = render::plan(update);
            if !plan.is_empty() {
                status(plan, on_event)?;
            }
        }
        _ => {
            if !on_event(&StreamEvent::Activity) {
                return Err(Interrupted.into());
            }
        }
    }
    Ok(())
}

fn status(text: String, on_event: &mut dyn FnMut(&StreamEvent) -> bool) -> Result<()> {
    if on_event(&StreamEvent::ProviderStatus(text)) {
        Ok(())
    } else {
        Err(Interrupted.into())
    }
}

fn reason(
    turn: &mut Turn,
    text: &str,
    on_event: &mut dyn FnMut(&StreamEvent) -> bool,
) -> Result<()> {
    turn.reasoning.push_str(text);
    if on_event(&StreamEvent::Reasoning(text.to_owned())) {
        Ok(())
    } else {
        Err(Interrupted.into())
    }
}

/// `agy` ends an out-of-quota turn normally, with the notice as its last message line.
fn quota_notice(text: &str) -> Option<&str> {
    let line = text.trim_end().lines().next_back()?.trim();
    let notice = line.strip_prefix('⚠')?;
    notice
        .contains("quota reached")
        .then(|| notice.trim_start_matches('\u{fe0f}').trim())
}

fn finish(turn: Turn, result: &Value) -> Result<Reply> {
    if let Some(notice) = quota_notice(&turn.text) {
        return Err(super::errors::Classified::new(
            super::errors::ErrorClass::QuotaExhausted { reset_at: None },
            format!("Antigravity CLI: {notice}"),
        )
        .into());
    }
    let usage = &result["usage"];
    let count = |key: &str| usage[key].as_u64();
    let stop = result["stopReason"].as_str().unwrap_or("end_turn");
    let mut text = turn.text;
    if stop == "refusal" && text.trim().is_empty() {
        text = "Antigravity declined this request.".into();
    }
    Ok(Reply {
        text,
        reasoning: turn.reasoning,
        provider_tools: turn.tools,
        finish_reason: match stop {
            "max_tokens" => "length",
            "cancelled" => "cancelled",
            _ => "stop",
        }
        .into(),
        prompt_tokens: count("inputTokens"),
        completion_tokens: count("outputTokens"),
        reasoning_tokens: count("thoughtTokens"),
        cached_prompt_tokens: count("cachedReadTokens"),
        ..Reply::default()
    })
}

/// Wait briefly for a cancelled or abandoned prompt to end before starting another.
fn settle(conversation: &mut Conversation) {
    let Some(prompt) = conversation.in_flight else {
        return;
    };
    let deadline = Instant::now() + SETTLE;
    while Instant::now() < deadline {
        match conversation
            .updates
            .recv_timeout(Duration::from_millis(200))
        {
            Ok(Message::Response { id, .. }) if id == prompt => {
                conversation.in_flight = None;
                conversation.client.prompt_finished(&conversation.session);
                return;
            }
            Ok(Message::Request { id, .. }) => conversation
                .client
                .respond(&id, json!({"outcome": {"outcome": "cancelled"}})),
            Ok(_) | Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    conversation.in_flight = None;
}

/// Stop the running prompt without waiting for it.
fn abandon(conversation: &mut Conversation) {
    if let Some(parked) = conversation.parked.take() {
        conversation.client.respond(
            &parked.request_id,
            json!({"outcome": {"outcome": "cancelled"}}),
        );
    }
    if conversation.in_flight.is_some() {
        conversation.client.cancel(&conversation.session);
    }
}

/// A request outside a chat: a throwaway session, no approvals, closed afterwards.
fn one_shot(
    cwd: &Path,
    model: Option<&str>,
    req: &Chat,
    on_text: OnText<'_, '_>,
    interrupt: &Arc<AtomicBool>,
    on_event: &mut dyn FnMut(&StreamEvent) -> bool,
) -> Result<Reply> {
    let mut conversation = open(cwd, model)?;
    let prompt = vec![json!({"type": "text", "text": render::transcript(req, MAX_ONE_SHOT_CHARS)})];
    let result = conversation
        .client
        .start_prompt(&conversation.session, prompt)
        .and_then(|id| {
            conversation.in_flight = Some(id);
            drive(
                &mut conversation,
                Turn::default(),
                &PermissionPolicy {
                    can_ask: false,
                    approval: None,
                },
                on_text,
                interrupt,
                on_event,
            )
        });
    abandon(&mut conversation);
    conversation.client.close_session(&conversation.session);
    result
}

/// How long a model listing is reused; signing in or out shows up after this.
const LISTING_TTL: Duration = Duration::from_secs(10 * 60);
const LISTING_RETRY: Duration = Duration::from_secs(30);
const LISTING_TIMEOUT: Duration = Duration::from_secs(20);

type Listing = std::result::Result<Vec<(String, String)>, String>;
static LISTING: LazyLock<Mutex<Option<(Instant, Listing)>>> = LazyLock::new(|| Mutex::new(None));

/// Catalog rows for the Antigravity CLI: hidden unless `agy` is installed; models come from
/// `agy models` (the account's own list), reused for [`LISTING_TTL`].
pub fn discover() -> Option<(
    super::catalog::ProviderStatus,
    Vec<super::catalog::ModelEntry>,
)> {
    let binary = binary()?;
    let listing = {
        let mut cached = LISTING.lock().unwrap_or_else(PoisonError::into_inner);
        let fresh = cached.as_ref().is_some_and(|(at, listing)| {
            at.elapsed()
                < if listing.is_ok() {
                    LISTING_TTL
                } else {
                    LISTING_RETRY
                }
        });
        if !fresh {
            *cached = Some((Instant::now(), list_models(&binary)));
        }
        cached.as_ref().map(|(_, listing)| listing.clone())?
    };
    let (state, detail, models) = match listing {
        Ok(models) => (
            "reachable",
            "Runs Google's Antigravity agent through `agy acp`; agy signs in and runs its own tools".to_owned(),
            models,
        ),
        Err(error) => ("unavailable", error, Vec::new()),
    };
    let entries: Vec<_> =
        std::iter::once((DEFAULT_MODEL.to_owned(), "agy default model".to_owned()))
            .chain(models)
            .filter(|_| state == "reachable")
            .map(|(id, label)| super::catalog::ModelEntry {
                selection: model_selection(&id),
                label,
                source: "Antigravity CLI (agy models)".into(),
                available: true,
                metadata: super::catalog::ModelMetadata {
                    vision: Some(true),
                    tools: Some(true),
                    reasoning: Some(true),
                    kind: super::catalog::ModelKind::Chat,
                    ..Default::default()
                },
            })
            .collect();
    let status = super::catalog::ProviderStatus {
        id: PROVIDER.into(),
        label: "Antigravity CLI (agy)".into(),
        base_url: Some(BASE_URL.into()),
        state: state.into(),
        detail,
        models: entries.len(),
    };
    Some((status, entries))
}

pub fn model_selection(model: &str) -> super::model_config::ModelSelection {
    let mut selection = super::model_config::ModelSelection::new(PROVIDER, model);
    selection.base_url = Some(BASE_URL.into());
    selection.protocol = Some(super::model_config::ApiProtocol::AgyAcp);
    selection.context_window = Some(CONTEXT_WINDOW);
    selection
}

/// `agy models` rows (`id<TAB>label`), bounded in time.
fn list_models(binary: &Path) -> Listing {
    let mut child = std::process::Command::new(binary)
        .arg("models")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|error| format!("Cannot run agy: {error}"))?;
    let deadline = Instant::now() + LISTING_TIMEOUT;
    while child.try_wait().ok().flatten().is_none() {
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err("`agy models` did not finish in time".into());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let output = child
        .wait_with_output()
        .map_err(|error| format!("Cannot read agy output: {error}"))?;
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let models = render::model_rows(&text);
    if models.is_empty() {
        if text.to_ascii_lowercase().contains("sign in") {
            return Err("Not signed in: run `agy` once in a terminal to sign in".into());
        }
        return Err("`agy models` listed no models".into());
    }
    Ok(models)
}
