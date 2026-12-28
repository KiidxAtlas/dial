//! Responses protocol adapter for API endpoints and ChatGPT plan usage. Full history and native
//! replay are retained; only a terminal completed response authorizes local tool execution.
use super::transports::Exchange;
use super::{Chat, Interrupted, Limits, Patience, Reply, StreamEvent, ToolCall};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{Arc, atomic::AtomicBool},
};
#[derive(Debug)]
pub(in crate::llm) struct TerminalFailure {
    kind: &'static str,
    code: &'static str,
    /// For an unrecognized failure, `label: value` facts the provider sent: its own code (or
    /// incomplete reason), error type and rejected parameter. Only plain identifiers are kept;
    /// provider messages may echo prompt text and are never kept.
    details: Vec<String>,
}
/// Maps a provider failure code (or, failing that, an incomplete reason) onto the fixed
/// identifiers `TerminalFailure` classifies. Every Responses stream reader uses this one table
/// so a code is classified the same way on each path.
fn known_code(code: &str, reason: &str) -> &'static str {
    match code {
        "server_error" => "server_error",
        "model_error" => "model_error",
        "websocket_connection_limit_reached" => "websocket_connection_limit_reached",
        "previous_response_not_found" => "previous_response_not_found",
        "rate_limit_exceeded" => "rate_limit_exceeded",
        "insufficient_quota" => "insufficient_quota",
        "context_length_exceeded" => "context_length_exceeded",
        "invalid_encrypted_content" => "invalid_encrypted_content",
        "usage_not_included" => "usage_not_included",
        "usage_limit_reached" => "usage_limit_reached",
        "invalid_api_key" => "invalid_api_key",
        "model_not_found" => "model_not_found",
        "authentication_error" => "authentication_error",
        "permission_denied" => "permission_denied",
        "subscription_sharing_usage_limit_exceeded" => "subscription_sharing_usage_limit_exceeded",
        "subscription_sharing_usage_unavailable" => "subscription_sharing_usage_unavailable",
        _ => match reason {
            "max_output_tokens" => "max_output_tokens",
            "content_filter" => "content_filter",
            _ => "unclassified_failure",
        },
    }
}
/// A provider value safe to show and record: a short plain identifier such as `reasoning.effort`.
fn identifier(value: &str) -> Option<&str> {
    (!value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.')))
    .then_some(value)
}
impl TerminalFailure {
    /// A failure from a stream event's `type`, its error fields and the incomplete `reason`
    /// (empty when absent).
    pub(in crate::llm) fn from_event(kind: &str, event: &Value, reason: &str) -> Self {
        let field = |name: &str| {
            event
                .pointer(&format!("/response/error/{name}"))
                .and_then(Value::as_str)
                .or_else(|| {
                    event
                        .pointer(&format!("/error/{name}"))
                        .and_then(Value::as_str)
                })
                .or_else(|| event.get(name).and_then(Value::as_str))
                .unwrap_or("")
        };
        // The top-level event `type` is the stream event name, so only nested error types count.
        let error_type = event
            .pointer("/response/error/type")
            .or_else(|| event.pointer("/error/type"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let code = field("code");
        // ChatGPT reports an exhausted plan with no code, only `type: usage_limit_reached`.
        let known = known_code(if code.is_empty() { error_type } else { code }, reason);
        let kind = match kind {
            "response.failed" => "response.failed",
            "response.incomplete" => "response.incomplete",
            _ => "error",
        };
        let mut details = Vec::new();
        if known == "unclassified_failure" {
            let label = if kind == "response.incomplete" {
                "reason"
            } else {
                "code"
            };
            let raw = if code.is_empty() { reason } else { code };
            details.push(match identifier(raw) {
                Some(raw) => format!("provider {label}: {raw}"),
                None => format!("no provider {label}"),
            });
            if let Some(error_type) = identifier(error_type) {
                details.push(format!("type: {error_type}"));
            }
            if let Some(param) = identifier(field("param")) {
                details.push(format!("param: {param}"));
            }
        }
        Self {
            kind,
            code: known,
            details,
        }
    }
    /// The server no longer holds this socket's response chain, or the socket reached its age
    /// limit. Sending the full request on a new socket succeeds.
    pub(in crate::llm) fn stale_socket(&self) -> bool {
        matches!(
            self.code,
            "previous_response_not_found" | "websocket_connection_limit_reached"
        )
    }
    /// A bare `error` event, as opposed to a response that started and then failed.
    pub(in crate::llm) fn is_error_event(&self) -> bool {
        self.kind == "error"
    }
    pub(in crate::llm) fn invalid_encrypted_content(&self) -> bool {
        self.code == "invalid_encrypted_content"
    }
    /// Unrecognized `error`/`response.failed` codes are retried like server errors: they come from
    /// mid-stream provider faults far more often than from a request that can never succeed, and
    /// known permanent codes (auth, quota, missing model) are classified before reaching here.
    /// An unrecognized failure that the provider marks as an invalid request, or that names the
    /// parameter it rejected, is permanent: resending the same request cannot succeed.
    pub(in crate::llm) fn retryable(&self) -> bool {
        self.kind != "response.incomplete"
            && !self.rejects_request()
            && matches!(
                self.code,
                "server_error"
                    | "model_error"
                    | "websocket_connection_limit_reached"
                    | "previous_response_not_found"
                    | "unclassified_failure"
            )
    }
    fn rejects_request(&self) -> bool {
        self.details
            .iter()
            .any(|detail| detail == "type: invalid_request_error" || detail.starts_with("param: "))
    }
    /// The provider refused a reasoning setting (`reasoning.effort`, `reasoning`, …).
    fn rejects_reasoning(&self) -> bool {
        self.details
            .iter()
            .any(|detail| detail.starts_with("param: reasoning"))
    }
    pub(in crate::llm) fn class(&self) -> super::errors::ErrorClass {
        match self.code {
            "rate_limit_exceeded" => super::errors::ErrorClass::RateLimited { retry_after: None },
            // A request that does not fit never succeeds by resending it: compaction must run.
            "context_length_exceeded" => super::errors::ErrorClass::ContextOverflow,
            "insufficient_quota"
            | "usage_not_included"
            | "usage_limit_reached"
            | "subscription_sharing_usage_limit_exceeded"
            | "subscription_sharing_usage_unavailable" => {
                super::errors::ErrorClass::QuotaExhausted { reset_at: None }
            }
            "invalid_api_key" | "authentication_error" | "permission_denied" => {
                super::errors::ErrorClass::Auth
            }
            "server_error"
            | "model_error"
            | "websocket_connection_limit_reached"
            | "previous_response_not_found"
            | "unclassified_failure"
                if self.retryable() =>
            {
                super::errors::ErrorClass::Transient
            }
            _ => super::errors::ErrorClass::Fatal,
        }
    }
    /// `<event kind>:<code>`; both are fixed protocol identifiers, never provider text.
    pub(in crate::llm) fn kind_label(&self) -> String {
        format!("{}:{}", self.kind, self.code)
    }
}
impl std::fmt::Display for TerminalFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if matches!(
            self.code,
            "subscription_sharing_usage_limit_exceeded" | "subscription_sharing_usage_unavailable"
        ) {
            return f.write_str("ChatGPT plan usage is unavailable or its shared allowance is exhausted; review Dial in ChatGPT Settings > Usage");
        }
        let field = if self.kind == "response.incomplete" {
            "reason"
        } else {
            "code"
        };
        if self.code == "unclassified_failure" {
            write!(
                f,
                "Responses {} ({field}: {}, {}); no tool calls were executed",
                self.kind,
                self.code,
                self.details.join(", ")
            )?;
            if self.rejects_reasoning() {
                f.write_str(
                    ". The model refused this reasoning level; choose a lower one with /effort",
                )?;
            }
            return Ok(());
        }
        write!(
            f,
            "Responses {} ({field}: {}); no tool calls were executed",
            self.kind, self.code
        )?;
        if self.code == "usage_limit_reached" {
            f.write_str(
                ". This account's usage limit is reached; wait for it to reset or choose another account or model",
            )?;
        }
        // Sending again cannot succeed, and the person reading this may see no other hint.
        if self.code == "model_not_found" {
            f.write_str(
                ". The provider does not offer this model to this account; choose another model",
            )?;
        }
        Ok(())
    }
}
impl std::error::Error for TerminalFailure {}

pub(in crate::llm) fn advances_reply_event(event: &Value) -> bool {
    match event["type"].as_str() {
        Some(
            "response.output_text.delta"
            | "response.refusal.delta"
            | "response.reasoning_summary_text.delta"
            | "response.function_call_arguments.delta",
        ) => event["delta"].as_str().is_some_and(|s| !s.is_empty()),
        Some(
            "response.output_item.added"
            | "response.output_item.done"
            | "response.completed"
            | "response.failed"
            | "response.incomplete"
            | "error",
        ) => true,
        _ => false,
    }
}

/// Whether a Responses body asks the model to reason (an effort other than `none`).
pub(in crate::llm) fn requests_reasoning(body: &Value) -> bool {
    body["reasoning"]["effort"]
        .as_str()
        .is_some_and(|effort| effort != "none")
}

/// Move the transport idle clock between reasoning and answering. Reasoning models stream
/// nothing while they think: after `response.created` (for a request that asked for reasoning)
/// or a reasoning output item, silence is bounded by the reasoning patience
/// ([`Patience::reasoning`]); answer output returns it to the ordinary idle limit. Call after
/// [`advances_reply_event`] marked progress, for events the server sent.
pub(in crate::llm) fn track_reasoning(
    event: &Value,
    reasoning_requested: bool,
    patience: &Patience,
) {
    match event["type"].as_str() {
        Some("response.created" | "response.in_progress") if reasoning_requested => {
            patience.reasoning();
        }
        Some("response.output_item.added") => {
            if event["item"]["type"] == "reasoning" {
                patience.reasoning();
            } else {
                patience.answering();
            }
        }
        Some(
            "response.output_text.delta"
            | "response.refusal.delta"
            | "response.function_call_arguments.delta",
        ) if event["delta"].as_str().is_some_and(|s| !s.is_empty()) => patience.answering(),
        _ => {}
    }
}

fn request_api(
    model: &str,
    chat: &Chat,
    profile: Option<&super::profiles::ModelProfile>,
) -> Result<Value> {
    let mut body = request_flat(model, chat, profile, false)?;
    if !profile.is_some_and(super::profiles::ModelProfile::inherits_output_limit) {
        body["max_output_tokens"] = json!(
            profile
                .and_then(|p| p.max_tokens)
                .filter(|n| *n > 0)
                .unwrap_or(chat.max_tokens)
        );
    }
    if let Some(p) = profile {
        if p.capabilities.temperature {
            body["temperature"] = json!(p.temperature.unwrap_or(chat.temperature));
        }
        if p.capabilities.top_p
            && let Some(top_p) = p.top_p
        {
            body["top_p"] = json!(top_p);
        }
    }
    if let Some(profile) = profile {
        super::openrouter::apply(&mut body, profile)?;
    }
    Ok(body)
}

#[cfg(any(test, feature = "test-support"))]
pub use crate::llm::TestFirstParty;

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static TEST_FIRST_PARTY: std::cell::RefCell<Option<String>> =
        const { std::cell::RefCell::new(None) };
}

/// Treat `origin` (`scheme://host:port`) as the OpenAI API host on this thread, so a fake server
/// can exercise wire behaviour gated on `api.openai.com`.
#[cfg(any(test, feature = "test-support"))]
pub fn test_first_party(origin: &str) -> TestFirstParty {
    super::override_first_party(&TEST_FIRST_PARTY, origin)
}

/// Whether `url` is the OpenAI API's own host (exactly `api.openai.com`).
pub(in crate::llm) fn first_party(url: &str) -> bool {
    #[cfg(any(test, feature = "test-support"))]
    if super::test_origin_matches(&TEST_FIRST_PARTY, url) {
        return true;
    }
    super::host_of(url).as_deref() == Some("api.openai.com")
}

pub(in crate::llm) fn tool_exposure(
    url: &str,
    account_id: Option<&str>,
) -> super::tool_offer::Exposure {
    use super::tool_offer::Exposure;
    if account_id.is_none() && first_party(url) {
        Exposure::AllowedTools
    } else {
        Exposure::Plain
    }
}

/// Whether `url`'s host is `domain` or one of its subdomains.
fn host_within(url: &str, domain: &str) -> bool {
    super::host_of(url).is_some_and(|host| {
        let host = host.to_ascii_lowercase();
        host == domain
            || host
                .strip_suffix(domain)
                .is_some_and(|rest| rest.ends_with('.'))
    })
}

/// Responses wire differences between hosts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::llm) struct Dialect {
    /// `reasoning.summary: "auto"` beside a reasoning effort. Without it the OpenAI backends stream
    /// no `response.reasoning_summary_text.*` events. Sent only to OpenAI's own hosts: api.x.ai
    /// rejects the field, and Codex models before gpt-5.4 reject it.
    pub reasoning_summary: bool,
    /// `include: ["reasoning.encrypted_content"]`; abliteration.ai and sakana.ai never return it.
    pub encrypted_reasoning: bool,
    /// api.meta.ai accepts only `tool_choice: "auto"` and rejects the field otherwise.
    pub tool_choice: bool,
    /// The stream idle limit. abliteration.ai and sakana.ai stream long reasoning turns without
    /// keepalives, so they wait until cancelled instead.
    pub idle_limit: bool,
    /// x.ai routes prompt-cache affinity by the `x-grok-conv-id` header.
    pub grok_conversation: bool,
}

pub(in crate::llm) fn dialect(url: &str, codex: bool, model: &str) -> Dialect {
    let azure = [
        "openai.azure.com",
        "cognitiveservices.azure.com",
        "services.ai.azure.com",
    ]
    .iter()
    .any(|domain| host_within(url, domain));
    let quiet = host_within(url, "abliteration.ai") || host_within(url, "sakana.ai");
    Dialect {
        reasoning_summary: if codex {
            codex_reasoning_summary(model)
        } else {
            first_party(url) || azure
        },
        encrypted_reasoning: !quiet,
        tool_choice: !host_within(url, "meta.ai"),
        idle_limit: !quiet,
        grok_conversation: !codex && (host_within(url, "x.ai") || host_within(url, "grok.com")),
    }
}

/// Codex accepts `reasoning.summary` from the gpt-5.4 wire generation on.
fn codex_reasoning_summary(model: &str) -> bool {
    let Some(version) = model.to_ascii_lowercase().strip_prefix("gpt-").map(|rest| {
        rest.split(|c: char| !(c.is_ascii_digit() || c == '.'))
            .next()
            .unwrap_or_default()
            .to_owned()
    }) else {
        return false;
    };
    let mut parts = version.split('.').map(str::parse::<u32>);
    match (parts.next(), parts.next()) {
        (Some(Ok(major)), minor) => (major, minor.and_then(Result::ok).unwrap_or(0)) >= (5, 4),
        _ => false,
    }
}

/// Applies a host's [`Dialect`] to a built Responses body.
pub(in crate::llm) fn apply_dialect(body: &mut Value, dialect: Dialect) {
    if dialect.reasoning_summary
        && body["reasoning"]["effort"]
            .as_str()
            .is_some_and(|effort| effort != "none")
    {
        body["reasoning"]["summary"] = json!("auto");
    }
    let Some(object) = body.as_object_mut() else {
        return;
    };
    if !dialect.encrypted_reasoning {
        object.remove("include");
    }
    if !dialect.tool_choice
        && let Some(choice) = object.remove("tool_choice")
        && choice == "none"
    {
        // A forced text-only turn (handoff) withholds the tools instead.
        object.insert("tools".into(), json!([]));
        object.remove("parallel_tool_calls");
    }
}

/// Stream patience for a Responses request to `url`; a request that asks for reasoning may stay
/// silent until its first event for the reasoning patience.
fn stream_patience(url: &str, timeout: u64, dialect: Dialect, reasoning: bool) -> Patience {
    if dialect.idle_limit {
        Patience::for_stream(timeout, super::is_local_url(url)).expecting_reasoning(reasoning)
    } else {
        Patience::new(None, std::time::Duration::ZERO)
    }
}

/// Header names of the Codex turn-state token (codex-rs `X_CODEX_TURN_STATE_HEADER`).
pub(in crate::llm) const TURN_STATE_HEADER: &str = "x-codex-turn-state";

/// The first `x-codex-turn-state` the backend issued in each session's current turn, echoed on
/// later requests of that turn for sticky routing.
static TURN_STATES: std::sync::LazyLock<
    parking_lot::Mutex<std::collections::HashMap<String, String>>,
> = std::sync::LazyLock::new(Default::default);

/// Starts or continues a turn for `session`: a request whose newest non-tool message is not the
/// assistant's begins a new turn and forgets the previous turn's state.
pub(in crate::llm) fn begin_codex_turn(session: &str, chat: &Chat) {
    let continuing = chat
        .messages
        .iter()
        .rev()
        .find(|message| message["role"] != "tool")
        .is_some_and(|message| message["role"] == "assistant");
    if !continuing {
        TURN_STATES.lock().remove(session);
    }
}

pub(in crate::llm) fn codex_turn_state(session: &str) -> Option<String> {
    TURN_STATES.lock().get(session).cloned()
}

/// Keeps the first non-empty turn state the backend sent for this turn.
pub(in crate::llm) fn record_codex_turn_state(session: &str, value: &str) {
    let value = value.trim();
    if !value.is_empty() && value.bytes().all(|b| b.is_ascii_graphic()) {
        TURN_STATES
            .lock()
            .entry(session.to_owned())
            .or_insert_with(|| value.to_owned());
    }
}

/// Identity of one ChatGPT Codex request.
pub(in crate::llm) struct CodexIdentity<'a> {
    pub account_id: &'a str,
    pub token: &'a str,
    pub model: &'a str,
    pub service_tier: Option<&'a str>,
    pub session: Option<&'a str>,
    pub websocket: bool,
}

/// Identity headers shared by SSE, WebSocket and compaction requests:
/// account, beta, originator, version, routing hint, the workspace's
/// data residency from the access token, session ids and this turn's state.
pub(in crate::llm) fn codex_headers(identity: &CodexIdentity<'_>) -> Vec<(&'static str, String)> {
    let mut headers = vec![
        ("chatgpt-account-id", identity.account_id.to_owned()),
        (
            "OpenAI-Beta",
            if identity.websocket {
                "responses_websockets=2026-02-06"
            } else {
                "responses=experimental"
            }
            .to_owned(),
        ),
        ("originator", super::chatgpt::ORIGINATOR.to_owned()),
        ("version", super::chatgpt::client_version()),
        (
            "x-codex-routing-hint",
            match identity.service_tier {
                Some(tier) => format!("model={};tier={tier}", identity.model),
                None => format!("model={}", identity.model),
            },
        ),
    ];
    if let Some(residency) = codex_residency(identity.token) {
        headers.push(("x-openai-internal-codex-residency", residency));
    }
    // The backend derives prompt-cache affinity from the session headers, not `prompt_cache_key`;
    // without them a WebSocket-to-SSE fallback lands on arbitrary replicas and rarely hits cache.
    if let Some(session) = identity.session {
        headers.extend([
            ("session_id", session.to_owned()),
            ("conversation_id", session.to_owned()),
        ]);
        if identity.websocket {
            headers.extend([
                ("x-session-id", session.to_owned()),
                ("x-client-request-id", session.to_owned()),
            ]);
        }
        if let Some(state) = codex_turn_state(session) {
            headers.push((TURN_STATE_HEADER, state));
        }
    }
    headers
}

/// A region-pinned workspace's residency, read from the access token's claims
/// (`chatgpt_data_residency`, else `chatgpt_compute_residency`). Unverified hints only.
fn codex_residency(token: &str) -> Option<String> {
    let claims = super::oauth::util::jwt_claims(token)?;
    let auth = &claims["https://api.openai.com/auth"];
    ["chatgpt_data_residency", "chatgpt_compute_residency"]
        .iter()
        .filter_map(|claim| auth[claim].as_str())
        .map(str::trim)
        .find(|value| identifier(value).is_some())
        .map(str::to_owned)
}

/// Narrow a request whose surface holds sent but uncallable tools with
/// `tool_choice: {"type":"allowed_tools","mode":"auto","tools":[...]}`, so the `tools` array
/// stays the same while the callable set changes (developers.openai.com/api/docs/guides/
/// function-calling, "Allowed tools"). Flat API bodies only: each entry names a top-level
/// function. A forced `tool_choice` (handoff's `none`) wins; nothing callable becomes `none`.
fn apply_allowed_tools(body: &mut Value, chat: &Chat) {
    let Some(names) = super::tool_offer::allowed_names(&chat.tools) else {
        return;
    };
    if body.get("tool_choice").is_some() {
        return;
    }
    body["tool_choice"] = if names.is_empty() {
        json!("none")
    } else {
        json!({
            "type": "allowed_tools",
            "mode": "auto",
            "tools": names
                .iter()
                .map(|name| json!({"type": "function", "name": name}))
                .collect::<Vec<_>>(),
        })
    };
}

/// Whether a Responses request carries the session's prompt-cache routing key. ChatGPT/Codex routes
/// and the OpenAI API (`api.openai.com`, where the key is only a cache-routing hint) send it
/// whenever one exists, unless the profile sets `prompt_cache = false`. Other API-key hosts keep
/// the declared-capability gate, since an OpenAI-compatible server may reject the field.
pub(in crate::llm) fn sends_prompt_cache_key(
    profile: Option<&super::profiles::ModelProfile>,
    codex: bool,
    url: &str,
) -> bool {
    let opted_out = profile.and_then(|p| p.prompt_cache) == Some(false);
    if codex || super::host_of(url).as_deref() == Some("api.openai.com") {
        !opted_out
    } else {
        !opted_out && profile.is_some_and(|p| p.capabilities.prompt_cache)
    }
}

/// OpenAI prompt-cache policy for API-key Responses requests. Operator opt-in only:
/// `prompt_cache = true` declares explicit breakpoints; `cache_retention = "long"` requests the
/// 24h retention on api.openai.com. ChatGPT subscription routes never reach this path.
fn apply_api_prompt_cache(
    body: &mut Value,
    profile: Option<&super::profiles::ModelProfile>,
    url: &str,
) {
    let Some(profile) = profile else { return };
    let keyed = body.get("prompt_cache_key").is_some();
    if keyed
        && profile.cache_retention == super::profiles::CacheRetention::Long
        && super::host_of(url).as_deref() == Some("api.openai.com")
    {
        body["prompt_cache_retention"] = json!("24h");
    }
    if profile.prompt_cache == Some(true) && profile.capabilities.prompt_cache {
        body["prompt_cache_options"] = json!({"mode":"explicit","ttl":"30m"});
        if let Some(input) = body["input"].as_array_mut() {
            mark_latest_stable_breakpoint(input);
        }
    }
}

/// Marks the newest stable cache breakpoint for requests without a stateful baseline:
/// marks the newest cacheable item before the latest user/developer turn. Plain-string
/// instructions and user text are wrapped as `input_text` so the marker can sit on them;
/// assistant output is never a breakpoint target.
fn mark_latest_stable_breakpoint(input: &mut [Value]) -> bool {
    let Some(latest) = input
        .iter()
        .rposition(|item| matches!(item["role"].as_str(), Some("user" | "developer")))
    else {
        return false;
    };
    if latest == 0 {
        return false;
    }
    for item in input[..latest].iter_mut().rev() {
        let wraps_text = match item["role"].as_str() {
            Some("developer" | "system" | "user") => true,
            Some("assistant") => false,
            _ => continue,
        };
        if let Some(text) = item["content"]
            .as_str()
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
        {
            if wraps_text {
                item["content"] = json!([{
                    "type": "input_text",
                    "text": text,
                    "prompt_cache_breakpoint": {"mode": "explicit"}
                }]);
                return true;
            }
            continue;
        }
        if let Some(blocks) = item["content"].as_array_mut()
            && blocks.iter().all(cacheable_block)
            && let Some(last) = blocks.last_mut()
        {
            last["prompt_cache_breakpoint"] = json!({"mode": "explicit"});
            return true;
        }
    }
    false
}

fn cacheable_block(block: &Value) -> bool {
    matches!(
        block["type"].as_str(),
        Some("input_text" | "input_image" | "input_file")
    )
}

pub(in crate::llm) fn exchange_api(
    endpoint: super::Endpoint<'_>,
    call: Exchange<'_, '_>,
    cache_key: Option<&str>,
) -> Result<Reply> {
    exchange_with_keys(
        Endpoint {
            headers: endpoint.headers,
            url: endpoint.url,
            token: endpoint.auth.unwrap_or(""),
            account_id: None,
            model: endpoint.model,
        },
        call.req,
        call.limits,
        call.on_text,
        call.profile,
        call.on_event,
        CacheKeys {
            prompt_cache_key: cache_key,
            session_key: None,
        },
    )
}

fn content(value: &Value, assistant: bool) -> Result<Value> {
    if value.is_string() {
        return Ok(value.clone());
    }
    if value.is_null() {
        return Ok(json!(""));
    }
    let blocks = value
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("unsupported Responses message content"))?;
    let mut out = Vec::new();
    for block in blocks {
        match block["type"].as_str() {
        Some("text") if assistant => out.push(json!({"type":"output_text","text":block["text"].as_str().unwrap_or(""),"annotations":[]})),
        Some("text") => out.push(json!({"type":"input_text","text":block["text"].as_str().unwrap_or("")})),
        Some("image_url") if !assistant => {
            let url=block["image_url"]["url"].as_str().ok_or_else(||anyhow::anyhow!("invalid Responses image"))?;
            let mut image=json!({"type":"input_image","image_url":url});
            image["detail"]=json!(block["image_url"]["detail"].as_str().unwrap_or("auto"));
            out.push(image);
        },
        _=>bail!("unsupported Responses content block"),
    }
    }
    Ok(json!(out))
}
#[cfg(any(test, feature = "test-support"))]
pub fn request(
    model: &str,
    chat: &Chat,
    profile: Option<&super::profiles::ModelProfile>,
) -> Result<Value> {
    request_inner(model, chat, profile, true)
}
fn request_inner(
    model: &str,
    chat: &Chat,
    profile: Option<&super::profiles::ModelProfile>,
    subscription: bool,
) -> Result<Value> {
    let mut input = Vec::new();
    for message in &chat.messages {
        match message["role"].as_str() {
            Some("system" | "developer") => input.push(json!({"role":"developer","content":content(&message["content"],false)?})),
            Some("user") => input.push(json!({"role":"user","content":content(&message["content"],false)?})),
            Some("tool") => input.push(json!({"type":"function_call_output","call_id":message["tool_call_id"],"output":message["content"].as_str().unwrap_or("")})),
            Some("assistant") => {
                let native=message["dial_provider_content"].as_array().filter(|items| !items.is_empty() && items.iter().all(|item| item["type"]=="dial_response_item"));
                if let Some(native)=native { input.extend(native.iter().map(|item|item["item"].clone())); continue; }
                if !message["content"].is_null() { input.push(json!({"role":"assistant","content":content(&message["content"],true)?})); }
                for call in message["tool_calls"].as_array().into_iter().flatten() {
                    input.push(json!({"type":"function_call","call_id":call["id"],"name":call["function"]["name"],"namespace":"dial","arguments":call["function"]["arguments"]}));
                }
            },
            _=>bail!("unsupported Responses message role"),
        }
    }
    let mut body = json!({"model":model,"input":input,"tools":[],"store":false,"stream":true,"include":["reasoning.encrypted_content"]});
    if !chat.tools.is_empty() {
        let mut functions = Vec::new();
        for tool in &chat.tools {
            ensure!(
                tool["type"] == "function" && tool["function"]["name"].is_string(),
                "Responses supports Dial function tools only"
            );
            let mut function = tool["function"].clone();
            function["type"] = json!("function");
            function["strict"] = json!(false);
            if let Some(parameters) = function.get_mut("parameters") {
                super::tool_offer::project_remote_parameters(model, parameters);
            }
            if profile.is_some_and(|p| p.capabilities.strict_tools)
                && let Some(parameters) = crate::llm::reliability::strict_tool_parameters(
                    function["name"].as_str().unwrap_or_default(),
                    &function["parameters"],
                )
            {
                function["parameters"] = parameters;
                function["strict"] = json!(true);
            }
            functions.push(function);
        }
        body["tools"] = json!([{"type":"namespace","name":"dial","description":"Tools executed locally by Dial.","tools":functions}]);
    }
    if let Some(profile) = profile {
        if !chat.tools.is_empty() {
            // A forced Handoff replaces the parallel setting: no tool call is requested at all.
            if profile.force_tool_choice_none {
                body["tool_choice"] = json!("none");
            } else if let Some(parallel) = profile.capabilities.parallel_tool_calls {
                body["parallel_tool_calls"] = json!(parallel);
            }
        }
        profile.validate_responses_request(chat)?;
        ensure!(
            !subscription
                || (profile.temperature.is_none()
                    && profile.top_p.is_none()
                    && !profile.max_tokens.is_some_and(|n| n > 0)),
            "ChatGPT plan usage does not support sampling or output-token limit overrides; remove them from this model profile"
        );
        ensure!(
            !subscription || profile.cache_retention == super::profiles::CacheRetention::Auto,
            "ChatGPT plan usage does not support cache_retention overrides; remove them from this model profile"
        );
        if let Some(effort) = profile.reasoning_effort.or_else(|| {
            (profile.thinking == Some(false)).then_some(super::profiles::ReasoningEffort::None)
        }) {
            body["reasoning"] = json!({"effort":profile.reasoning_effort_wire(effort)});
        }
        if let Some(tier) = profile.request_tiers.service_tier_for(&profile.provider) {
            body["service_tier"] = json!(tier);
        }
    }
    Ok(body)
}
pub(in crate::llm) fn request_codex(
    model: &str,
    chat: &Chat,
    profile: Option<&super::profiles::ModelProfile>,
) -> Result<Value> {
    request_flat(model, chat, profile, true)
}

/// Convert already-prepared Dial messages to the native Codex Responses input format.
pub fn input_items(messages: &[Value]) -> Result<Value> {
    let chat = Chat {
        messages: messages.to_vec(),
        tools: Vec::new(),
        temperature: 0.0,
        max_tokens: 1,
        seed: None,
    };
    Ok(request_codex("codex", &chat, None)?["input"].clone())
}
fn request_flat(
    model: &str,
    chat: &Chat,
    profile: Option<&super::profiles::ModelProfile>,
    subscription: bool,
) -> Result<Value> {
    let mut body = request_inner(model, chat, profile, subscription)?;
    if let Some(input) = body["input"].as_array_mut() {
        for item in input {
            if item["type"] == "function_call" {
                item.as_object_mut().unwrap().remove("namespace");
            }
        }
    }
    if let Some(tools) = body["tools"]
        .as_array_mut()
        .and_then(|tools| tools.first_mut())
        .filter(|tool| tool["type"] == "namespace")
    {
        let functions = tools["tools"].take();
        body["tools"] = functions;
    }
    Ok(body)
}
fn tool_name(item: &Value) -> Result<String> {
    ensure!(
        item.get("namespace").is_none_or(|n| n == "dial"),
        "Responses returned an unexpected tool namespace"
    );
    let name = item["name"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow::anyhow!("Responses function call has no name"))?;
    Ok(name.strip_prefix("dial.").unwrap_or(name).into())
}
fn completed(response: &Value) -> Result<Reply> {
    ensure!(
        response["status"] == "completed",
        "Responses did not complete successfully"
    );
    reply_from_output(response, false)
}
/// `partial` keeps token-limited message text, but never releases or replays that turn's calls.
fn reply_from_output(response: &Value, partial: bool) -> Result<Reply> {
    let items = response["output"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("Responses completion has no output array"))?;
    let mut reply = Reply {
        finish_reason: "stop".into(),
        ..Default::default()
    };
    let mut ids = std::collections::HashSet::new();
    // A refusal applies to the whole reply, independent of where calls occur in output order.
    let refused = items.iter().any(|item| {
        item["type"] == "message"
            && item["content"]
                .as_array()
                .is_some_and(|blocks| blocks.iter().any(|block| block["type"] == "refusal"))
    });
    if refused {
        reply.finish_reason = "refusal".into();
    }
    for item in items {
        match item["type"].as_str() {
            Some("message") => {
                ensure!(
                    item["role"] == "assistant"
                        && item
                            .get("status")
                            .is_none_or(|s| { s == "completed" || (partial && s == "incomplete") }),
                    "Responses message is unfinished"
                );
                for block in item["content"].as_array().into_iter().flatten() {
                    match block["type"].as_str() {
                        Some("output_text") => {
                            reply.text.push_str(block["text"].as_str().unwrap_or(""))
                        }
                        Some("refusal") => {
                            reply.text.push_str(block["refusal"].as_str().unwrap_or(""))
                        }
                        _ => {}
                    }
                }
            }
            Some("function_call") if partial || refused => continue,
            Some("function_call") => {
                ensure!(
                    reply.tool_calls.len() < 128,
                    "too many Responses function calls"
                );
                ensure!(
                    item.get("status").is_none_or(|s| s == "completed"),
                    "Responses function call is unfinished"
                );
                let id = item["call_id"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| anyhow::anyhow!("Responses function call has no call ID"))?;
                ensure!(ids.insert(id), "duplicate Responses function call ID");
                let raw = item["arguments"].as_str().ok_or_else(|| {
                    anyhow::anyhow!("Responses function call has no argument string")
                })?;
                let arguments = super::json_repair::parse_arguments(raw).filter(Value::is_object);
                let malformed = arguments.is_none();
                reply.tool_calls.push(ToolCall {
                    id: id.into(),
                    name: tool_name(item)?,
                    arguments: arguments.unwrap_or_else(|| Value::String(raw.into())),
                    malformed_arguments: malformed,
                });
                reply.finish_reason = "tool_calls".into();
            }
            Some("reasoning") => {
                for part in item["summary"].as_array().into_iter().flatten() {
                    if let Some(text) = part["text"].as_str() {
                        reply.reasoning.push_str(text);
                    }
                }
            }
            // Built-in web search runs inside the provider; it is kept as native output, never executed locally.
            Some("web_search_call") => {}
            // Perplexity's Agent API reports provider-hosted search hits as their own item. The
            // cited answer is in the message; the hits are neither executed nor replayed.
            Some("search_results") => continue,
            _ => bail!("Responses returned an unsupported output item"),
        }
        // Preserve native IDs, call namespaces and encrypted reasoning for the next HTTP request.
        reply
            .provider_content
            .push(json!({"type":"dial_response_item","item":item}));
    }
    let usage = &response["usage"];
    reply.prompt_tokens = usage["input_tokens"].as_u64();
    reply.completion_tokens = usage["output_tokens"].as_u64();
    reply.cached_prompt_tokens = usage["input_tokens_details"]["cached_tokens"].as_u64();
    reply.reasoning_tokens = usage["output_tokens_details"]["reasoning_tokens"].as_u64();
    Ok(reply)
}
/// An image turn accepts one or more completed hosted images, never a partial preview.
fn completed_image(response: &Value) -> Result<Reply> {
    let mut response = response.clone();
    let output = response["output"]
        .as_array_mut()
        .context("Responses completion has no output array")?;
    let images: Vec<_> = output
        .iter()
        .filter(|item| item["type"] == "image_generation_call")
        .cloned()
        .collect();
    ensure!(
        !images.is_empty(),
        "Responses image generation returned no image"
    );
    ensure!(
        images.iter().all(|image| image["status"] == "completed"
            && image["result"].as_str().is_some_and(|s| !s.is_empty())),
        "Responses image generation is unfinished or has no image data"
    );
    output.retain(|item| item["type"] != "image_generation_call");
    let mut reply = completed(&response)?;
    reply.provider_content.extend(
        images
            .into_iter()
            .map(|image| json!({"type":"dial_response_item", "item":image})),
    );
    Ok(reply)
}

#[derive(Default)]
pub(in crate::llm) struct Accumulator {
    calls: BTreeMap<u64, (String, String)>,
    added: std::collections::HashSet<u64>,
    finished: BTreeMap<u64, Value>,
    unfinished_call: bool,
    result: Option<Reply>,
    image_generation: bool,
}
impl Accumulator {
    #[cfg(test)]
    fn feed(
        &mut self,
        data: &str,
        on_text: &mut dyn FnMut(&str) -> bool,
        on_event: &mut dyn FnMut(&StreamEvent) -> bool,
    ) -> Result<bool> {
        self.feed_event(&serde_json::from_str(data)?, on_text, on_event)
    }

    pub(in crate::llm) fn feed_event(
        &mut self,
        event: &Value,
        on_text: &mut dyn FnMut(&str) -> bool,
        on_event: &mut dyn FnMut(&StreamEvent) -> bool,
    ) -> Result<bool> {
        let usage = &event["response"]["usage"];
        super::usage::capture(super::usage::Snapshot {
            input: usage["input_tokens"].as_u64(),
            output: usage["output_tokens"].as_u64(),
            cache_read: usage["input_tokens_details"]["cached_tokens"].as_u64(),
            reasoning: usage["output_tokens_details"]["reasoning_tokens"].as_u64(),
            ..Default::default()
        });
        match event["type"].as_str() {
            Some("response.output_text.delta" | "response.refusal.delta") => {
                let delta = event["delta"]
                    .as_str()
                    .ok_or_else(|| anyhow::anyhow!("invalid Responses text delta"))?;
                if !on_text(delta) {
                    return Err(Interrupted.into());
                }
            }
            Some("response.reasoning_summary_text.delta") => {
                if let Some(delta) = event["delta"].as_str()
                    && !on_event(&StreamEvent::Reasoning(delta.into()))
                {
                    return Err(Interrupted.into());
                }
            }
            Some("response.output_item.added") => {
                let index = event["output_index"]
                    .as_u64()
                    .ok_or_else(|| anyhow::anyhow!("Responses call has no output index"))?;
                ensure!(
                    self.added.len() < 1024 && self.added.insert(index),
                    "too many or duplicate Responses output items"
                );
                if event["item"]["type"] == "function_call" {
                    ensure!(self.calls.len() < 128, "too many streamed Responses calls");
                    let id = event["item"]["call_id"].as_str().unwrap_or("").to_owned();
                    let name = tool_name(&event["item"])?;
                    ensure!(
                        self.calls.insert(index, (id, name)).is_none(),
                        "duplicate streamed Responses call index"
                    );
                }
                if matches!(
                    event["item"]["type"].as_str(),
                    Some("function_call" | "message")
                ) && !on_event(&StreamEvent::ReasoningEnded)
                {
                    return Err(Interrupted.into());
                }
            }
            Some("response.output_item.done") => {
                let index = event["output_index"]
                    .as_u64()
                    .ok_or_else(|| anyhow::anyhow!("Responses item has no output index"))?;
                ensure!(
                    self.added.contains(&index) && event["item"].is_object(),
                    "Responses finished an unknown output item"
                );
                ensure!(
                    self.finished.insert(index, event["item"].clone()).is_none(),
                    "duplicate finished Responses output item"
                );
                let item = &event["item"];
                if item["type"] == "reasoning" && !on_event(&StreamEvent::ReasoningEnded) {
                    return Err(Interrupted.into());
                }
                // A done envelope can precede max_output_tokens. Keep incomplete calls for
                // terminal validation, but never announce them as complete to the caller.
                if item["type"] == "function_call" {
                    if let Some(arguments) = item["arguments"].as_str()
                        && item.get("status").is_none_or(|s| s == "completed")
                    {
                        if !on_event(&StreamEvent::ToolCallComplete {
                            index,
                            id: item["call_id"].as_str().unwrap_or_default().to_owned(),
                            name: tool_name(item)?,
                            arguments: arguments.to_owned(),
                        }) {
                            return Err(Interrupted.into());
                        }
                    } else {
                        self.unfinished_call = true;
                    }
                }
            }
            Some("response.function_call_arguments.delta") => {
                let index = event["output_index"]
                    .as_u64()
                    .ok_or_else(|| anyhow::anyhow!("Responses call has no output index"))?;
                let (id, name) = self.calls.get(&index).ok_or_else(|| {
                    anyhow::anyhow!("Responses arguments preceded their function call")
                })?;
                let delta = event["delta"]
                    .as_str()
                    .ok_or_else(|| anyhow::anyhow!("Responses arguments delta is invalid"))?;
                if !on_event(&StreamEvent::ToolArguments {
                    index,
                    id: id.clone(),
                    name: name.clone(),
                    delta: delta.into(),
                }) {
                    return Err(Interrupted.into());
                }
            }
            Some("response.completed") => {
                ensure!(
                    !self.unfinished_call,
                    "Responses completed with an unfinished function call; no tool calls were executed"
                );
                let mut response = event["response"].clone();
                // Subscription routing may put complete output only in output_item.done, with an
                // empty terminal output array. Retain those items, but release them only after
                // response.completed and reject any unfinished streamed item.
                if response["output"].as_array().is_some_and(Vec::is_empty)
                    && !self.added.is_empty()
                {
                    ensure!(
                        self.finished.len() == self.added.len(),
                        "Responses completed with unfinished streamed output; no tool calls were executed"
                    );
                    response["output"] = json!(self.finished.values().collect::<Vec<_>>());
                }
                self.result = Some(if self.image_generation {
                    completed_image(&response)?
                } else {
                    completed(&response)?
                });
                return Ok(true);
            }
            Some(kind @ ("response.failed" | "response.incomplete" | "error")) => {
                let code = event
                    .pointer("/response/error/code")
                    .and_then(Value::as_str)
                    .or_else(|| event.pointer("/error/code").and_then(Value::as_str))
                    .or_else(|| event.get("code").and_then(Value::as_str))
                    .unwrap_or("");
                let reason = event
                    .pointer("/response/incomplete_details/reason")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if kind == "response.incomplete"
                    && !self.image_generation
                    && reason == "max_output_tokens"
                    && code.is_empty()
                    && let Ok(reply) = self.truncated_reply(&event["response"])
                {
                    self.result = Some(reply);
                    return Ok(true);
                }
                return Err(TerminalFailure::from_event(kind, event, reason).into());
            }
            Some(_) => {}
            None => bail!("Responses stream event has no type"),
        }
        // Output items have no content callback of their own. The agent's silence watchdog must
        // see the same lifecycle progress the transport's idle clock does.
        if matches!(
            event["type"].as_str(),
            Some("response.output_item.added" | "response.output_item.done")
        ) && !on_event(&StreamEvent::Activity)
        {
            return Err(Interrupted.into());
        }
        Ok(false)
    }

    /// Recover text and usage from a token-limited reply, without executing or replaying tools.
    fn truncated_reply(&self, response: &Value) -> Result<Reply> {
        let mut response = response.clone();
        if response["output"].as_array().is_some_and(Vec::is_empty) && !self.finished.is_empty() {
            response["output"] = json!(self.finished.values().collect::<Vec<_>>());
        }
        let mut reply = reply_from_output(&response, true)?;
        reply.finish_reason = "length".into();
        Ok(reply)
    }

    pub(in crate::llm) fn finish(self) -> Result<Reply> {
        self.result.ok_or_else(|| {
            super::stream::IncompleteStream(
                "Responses stream ended before response.completed; no tool calls were executed",
            )
            .into()
        })
    }
}
/// Optional visible-text callback; returning `false` interrupts the stream.
type OnText<'a> = Option<&'a mut dyn FnMut(&str) -> bool>;

/// Responses authentication and routing travel together; account IDs are only sent for Codex.
#[derive(Clone, Copy)]
pub struct Endpoint<'a> {
    pub url: &'a str,
    pub token: &'a str,
    pub account_id: Option<&'a str>,
    pub model: &'a str,
    pub headers: &'a [(&'a str, &'a str)],
}

/// Prompt-cache and session identifiers for one Responses exchange.
#[derive(Clone, Copy, Default)]
pub(in crate::llm) struct CacheKeys<'a> {
    pub prompt_cache_key: Option<&'a str>,
    pub session_key: Option<&'a str>,
}

/// Instructions and retained-history budget for one native Responses compaction.
pub(in crate::llm) struct CompactOptions<'a> {
    pub instructions: &'a str,
    pub v2: bool,
    pub retained_budget: u32,
}

/// Native replay is account/endpoint-owned, including encrypted compaction state.
pub(in crate::llm) fn has_native_history(chat: &Chat) -> bool {
    chat.messages.iter().any(|message| {
        !message["dial_compaction_model"].is_null()
            || message["dial_provider_content"]
                .as_array()
                .is_some_and(|items| {
                    items
                        .iter()
                        .any(|item| item["type"] == "dial_response_item")
                })
    })
}

/// Both transports must verify and stamp the same native-history ownership.
///
/// Native items replay only to the account/endpoint (and, for compaction state, the model) that
/// produced them. Items from any other owner are never sent: those messages fall back to their
/// portable text and tool calls. A refreshed OAuth token, a rotated pooled key or a model switch
/// therefore loses native reasoning continuity for earlier turns instead of refusing the chat.
pub(in crate::llm) fn validate_history<'a>(
    endpoint: Endpoint<'_>,
    chat: &'a Chat,
) -> Result<(String, std::borrow::Cow<'a, Chat>)> {
    let replay_scope = super::model_config::native_replay_scope(
        "responses",
        endpoint.url,
        None,
        endpoint.account_id,
        Some(endpoint.token),
        endpoint.headers,
    );
    for message in &chat.messages {
        ensure!(
            message["dial_anthropic_compaction"].is_null(),
            "Anthropic compaction state cannot be replayed through Responses; start a clean chat or explicitly compact to a portable summary"
        );
    }
    let foreign = |message: &Value| {
        message["dial_compaction_model"]
            .as_str()
            .is_some_and(|model| model != endpoint.model)
            || message["dial_provider_content"]
                .as_array()
                .is_some_and(|items| {
                    items.iter().any(|item| {
                        item["type"] == "dial_response_item"
                            && item["scope"].as_str() != Some(replay_scope.as_str())
                    })
                })
    };
    if !chat.messages.iter().any(foreign) {
        return Ok((replay_scope, std::borrow::Cow::Borrowed(chat)));
    }
    let mut portable = chat.clone();
    for message in &mut portable.messages {
        if !foreign(message) {
            continue;
        }
        if let Some(object) = message.as_object_mut() {
            object.remove("dial_compaction_model");
            if let Some(items) = object
                .get_mut("dial_provider_content")
                .and_then(Value::as_array_mut)
            {
                items.retain(|item| item["type"] != "dial_response_item");
                if items.is_empty() {
                    object.remove("dial_provider_content");
                }
            }
        }
    }
    Ok((replay_scope, std::borrow::Cow::Owned(portable)))
}

pub(in crate::llm) fn stamp_history(reply: &mut Reply, replay_scope: &str) {
    for item in &mut reply.provider_content {
        if item["type"] == "dial_response_item" {
            item["scope"] = json!(replay_scope);
        }
    }
}

#[cfg(test)]
pub(in crate::llm) fn exchange(
    endpoint: Endpoint<'_>,
    chat: &Chat,
    timeout: u64,
    on_text: &mut OnText<'_>,
    interrupt: Arc<AtomicBool>,
    profile: Option<&super::profiles::ModelProfile>,
    on_event: &mut dyn FnMut(&StreamEvent) -> bool,
) -> Result<Reply> {
    exchange_with_keys(
        endpoint,
        chat,
        Limits {
            timeout_secs: timeout,
            interrupt,
        },
        on_text,
        profile,
        on_event,
        CacheKeys::default(),
    )
}

/// Grounded search turns the caller built; the stream is read by the same parser as chat turns.
pub(in crate::llm) fn exchange_codex_body(
    endpoint: Endpoint<'_>,
    body: &Value,
    timeout: u64,
    interrupt: Arc<AtomicBool>,
) -> Result<Reply> {
    stream_body(
        endpoint,
        body,
        timeout,
        &mut None,
        interrupt,
        &mut |_: &StreamEvent| true,
        None,
    )
}
/// The Responses body for a chat whose history [`validate_history`] accepted. API-key requests
/// send the same body over HTTP and WebSocket.
pub(in crate::llm) fn request_body(
    endpoint: Endpoint<'_>,
    chat: &Chat,
    profile: Option<&super::profiles::ModelProfile>,
    cache_key: Option<&str>,
) -> Result<Value> {
    let Endpoint {
        url,
        account_id,
        model,
        ..
    } = endpoint;
    let codex = account_id.is_some();
    let exposure = tool_exposure(url, account_id);
    let offered = super::tool_offer::normalize(chat, exposure);
    let chat = &*offered;
    let mut body = if codex {
        request_codex(model, chat, profile)?
    } else {
        request_api(model, chat, profile)?
    };
    if exposure == super::tool_offer::Exposure::AllowedTools && !chat.tools.is_empty() {
        apply_allowed_tools(&mut body, chat);
    }
    if sends_prompt_cache_key(profile, codex, url)
        && let Some(key) = cache_key
    {
        body["prompt_cache_key"] = json!(key);
    }
    if !codex {
        apply_api_prompt_cache(&mut body, profile, url);
    }
    apply_dialect(&mut body, dialect(url, codex, model));
    Ok(body)
}
pub(in crate::llm) fn exchange_with_keys(
    endpoint: Endpoint<'_>,
    chat: &Chat,
    limits: Limits,
    on_text: &mut OnText<'_>,
    profile: Option<&super::profiles::ModelProfile>,
    on_event: &mut dyn FnMut(&StreamEvent) -> bool,
    keys: CacheKeys<'_>,
) -> Result<Reply> {
    let Limits {
        timeout_secs: timeout,
        interrupt,
    } = limits;
    let CacheKeys {
        prompt_cache_key: cache_key,
        session_key,
    } = keys;
    let Endpoint {
        url,
        account_id: codex_account_id,
        model,
        ..
    } = endpoint;
    let (replay_scope, chat) = validate_history(endpoint, chat)?;
    let chat = &*chat;
    let body = request_body(endpoint, chat, profile, cache_key)?;
    let dialect = dialect(url, codex_account_id.is_some(), model);
    if let (Some(_), Some(session)) = (codex_account_id, session_key) {
        begin_codex_turn(session, chat);
    }
    let mut headers = endpoint.headers.to_vec();
    if dialect.grok_conversation
        && let Some(key) = cache_key
        && !headers
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case("x-grok-conv-id"))
    {
        headers.push(("x-grok-conv-id", key));
    }
    let mut reply = stream_body(
        Endpoint {
            headers: &headers,
            ..endpoint
        },
        &body,
        timeout,
        on_text,
        interrupt,
        on_event,
        session_key,
    )?;
    stamp_history(&mut reply, &replay_scope);
    Ok(reply)
}

/// Sends a prebuilt Responses body on the ChatGPT Codex path and reads it with the shared parser.
fn stream_body(
    endpoint: Endpoint<'_>,
    body: &Value,
    timeout: u64,
    on_text: &mut OnText<'_>,
    interrupt: Arc<AtomicBool>,
    on_event: &mut dyn FnMut(&StreamEvent) -> bool,
    session_key: Option<&str>,
) -> Result<Reply> {
    stream_body_inner(
        endpoint,
        body,
        timeout,
        on_text,
        interrupt,
        on_event,
        StreamPurpose::Chat(session_key),
    )
}

/// Execute an approved image-only turn through the ordinary Responses transport and return every
/// completed image's base64 data, in output order.
/// The caller owns account/origin validation and approval; this never retries or falls back.
///
/// # Errors
/// Fails on transport errors, unfinished responses or a response without an image.
pub fn generate_image(endpoint: Endpoint<'_>, body: &Value, timeout: u64) -> Result<Vec<String>> {
    generate_image_with_control(endpoint, body, timeout, Arc::new(AtomicBool::new(false)))
}

/// Cancellable variant of [`generate_image`].
pub fn generate_image_with_control(
    endpoint: Endpoint<'_>,
    body: &Value,
    timeout: u64,
    cancel: Arc<AtomicBool>,
) -> Result<Vec<String>> {
    let reply = stream_body_inner(
        endpoint,
        body,
        timeout,
        &mut None,
        cancel,
        &mut |_| true,
        StreamPurpose::Image,
    )?;
    let images: Vec<String> = reply
        .provider_content
        .iter()
        .filter(|part| part["item"]["type"] == "image_generation_call")
        .filter_map(|part| part["item"]["result"].as_str())
        .map(str::to_owned)
        .collect();
    ensure!(!images.is_empty(), "Responses returned no completed image");
    Ok(images)
}

enum StreamPurpose<'a> {
    Chat(Option<&'a str>),
    Image,
}

fn stream_body_inner(
    endpoint: Endpoint<'_>,
    body: &Value,
    timeout: u64,
    on_text: &mut OnText<'_>,
    interrupt: Arc<AtomicBool>,
    on_event: &mut dyn FnMut(&StreamEvent) -> bool,
    purpose: StreamPurpose<'_>,
) -> Result<Reply> {
    let (session_key, image_generation) = match purpose {
        StreamPurpose::Chat(session) => (session, false),
        StreamPurpose::Image => (None, true),
    };
    let Endpoint {
        url,
        token,
        account_id: codex_account_id,
        model,
        headers: custom_headers,
    } = endpoint;
    let reasoning_requested = requests_reasoning(body);
    let patience = stream_patience(
        url,
        timeout,
        dialect(url, codex_account_id.is_some(), model),
        reasoning_requested,
    );
    ensure!(
        codex_account_id.is_none() || custom_headers.is_empty(),
        "ChatGPT subscription does not permit custom request headers"
    );
    let identity = codex_account_id
        .map(|account_id| {
            codex_headers(&CodexIdentity {
                account_id,
                token,
                model,
                service_tier: body["service_tier"].as_str(),
                session: session_key,
                websocket: false,
            })
        })
        .unwrap_or_default();
    let mut headers: Vec<(&str, &str)> = identity
        .iter()
        .map(|(name, value)| (*name, value.as_str()))
        .collect();
    headers.extend_from_slice(custom_headers);
    let mut response = super::send_with_headers(
        url,
        (!token.is_empty()).then_some(token),
        body,
        timeout,
        Some(patience.clone()),
        Some(interrupt),
        &headers,
    )?;
    let status = response.status().as_u16();
    if let (Some(_), Some(session), true) = (codex_account_id, session_key, status < 300)
        && let Some(state) = response
            .headers()
            .get(TURN_STATE_HEADER)
            .and_then(|value| value.to_str().ok())
    {
        record_codex_turn_state(session, state);
    }
    if !(200..300).contains(&status) {
        // Authorization and plan-usage failures never fall back to separately billed API credentials.
        let bytes = super::read_bounded(
            response.body_mut().as_reader(),
            crate::llm::ERROR_EXCERPT_BYTES,
        )?;
        let delay = super::retry::server_delay(response.headers());
        let error_code = serde_json::from_slice::<Value>(&bytes.data)
            .ok()
            .and_then(|v| {
                v.pointer("/error/code")
                    .or_else(|| v.pointer("/error/type"))
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            });
        let permanent = match error_code.as_deref() {
            Some("insufficient_quota") => Some("insufficient_quota"),
            Some("billing_hard_limit_reached") => Some("billing_hard_limit_reached"),
            Some("invalid_api_key") => Some("invalid_api_key"),
            Some("permission_denied") => Some("permission_denied"),
            _ => None,
        };
        if let Some(code) = permanent {
            return Err(TerminalFailure {
                kind: "error",
                code,
                details: Vec::new(),
            }
            .into());
        }
        if serde_json::from_slice::<Value>(&bytes.data)
            .ok()
            .and_then(|body| {
                body.pointer("/error/code")
                    .or_else(|| body.get("code"))
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .is_some_and(|code| {
                matches!(
                    code.as_str(),
                    "subscription_sharing_usage_limit_exceeded"
                        | "subscription_sharing_usage_unavailable"
                )
            })
        {
            return Err(super::errors::Classified::new(
                super::errors::ErrorClass::QuotaExhausted { reset_at: None },
                "ChatGPT plan usage is unavailable or its shared allowance is exhausted; review Dial in ChatGPT Settings > Usage",
            ).into());
        }
        if codex_account_id.is_some() && matches!(status, 401 | 403) {
            return Err(super::errors::Classified::new(
                super::errors::ErrorClass::Auth,
                "ChatGPT sign-in or plan permission expired; Continue with ChatGPT in /providers",
            )
            .into());
        }
        return Err(super::http_error(status, &bytes, Some(token), delay));
    }
    // Some subscription responses omit Content-Type. The event parser and response.completed
    // remain authoritative; an explicitly different media type is still rejected.
    ensure!(
        response
            .headers()
            .get("content-type")
            .is_none_or(|value| value.to_str().ok().is_some_and(|mime| mime
                .split(';')
                .next()
                .unwrap_or_default()
                .trim()
                .eq_ignore_ascii_case("text/event-stream"))),
        "ChatGPT Responses requires an SSE stream"
    );
    let mut accumulator = Accumulator {
        image_generation,
        ..Default::default()
    };
    super::stream::read_events_with_progress(
        response.body_mut().as_reader(),
        super::MAX_STREAM_BYTES,
        if image_generation { super::MAX_STREAM_BYTES } else { super::stream::MAX_LINE_BYTES },
        patience.clone(),
        |_| false,
        |data| {
            let event: Value = serde_json::from_str(data)
                .map_err(|_| anyhow::anyhow!("invalid Responses stream event"))?;
            if advances_reply_event(&event) || (image_generation && event["type"].as_str().is_some_and(|kind| kind.starts_with("response.image_generation_call."))) {
                patience.mark_event();
            }
            track_reasoning(&event, reasoning_requested, &patience);
            accumulator.feed_event(
                &event,
                &mut |s| on_text.as_deref_mut().is_none_or(|cb| cb(s)),
                on_event,
            )
        },
    )
    .map_err(|e| {
        if e.downcast_ref::<super::stream::StalledStream>().is_some() {
            super::stream::IncompleteStream("Responses made no semantic progress before the idle limit; no tool calls were executed").into()
        } else {
            super::response_error(e, Some(token))
        }
    })?;
    let reply = accumulator.finish()?;
    Ok(reply)
}

fn authored_user_content(content: &Value) -> bool {
    let text = content
        .as_str()
        .or_else(|| {
            content
                .as_array()
                .and_then(|parts| parts.iter().find_map(|part| part["text"].as_str()))
        })
        .unwrap_or("")
        .trim_start();
    ![
        "<summary>",
        "<compaction-notes>",
        "[Task focus from dial",
        "[Current task evidence packet;",
        "<environment_context>",
        "<user_instructions>",
        "<additional_context>",
        "<skills",
        "<token_budget>",
        "<model_switch>",
    ]
    .iter()
    .any(|prefix| text.starts_with(prefix))
}

/// V1 uses the compact endpoint; V2 requires a terminal stream containing exactly one native item.
pub(in crate::llm) fn compact(
    endpoint: Endpoint<'_>,
    chat: &Chat,
    options: CompactOptions<'_>,
    timeout: u64,
    interrupt: Arc<AtomicBool>,
    profile: Option<&super::profiles::ModelProfile>,
    cache_key: Option<&str>,
) -> Result<super::provider::NativeCompactionReply> {
    let CompactOptions {
        instructions,
        v2,
        retained_budget,
    } = options;
    use std::sync::atomic::Ordering;
    // The same ownership rule as ordinary requests: foreign native items compact from their
    // portable form instead of refusing the compaction.
    let (scope, chat) = validate_history(endpoint, chat)?;
    let chat = &*chat;
    let supplemental: Vec<_> = chat
        .messages
        .iter()
        .filter_map(super::provider::compaction::supplemental_context)
        .collect();
    let mut snapshot = chat.clone();
    snapshot.messages.retain(|m| {
        (m["dial_transient"] != true
            || super::provider::compaction::supplemental_context(m).is_some())
            && m["dial_portable_rules"] != true
    });
    let chat = &snapshot;
    let mut body = if endpoint.account_id.is_some() {
        request_codex(endpoint.model, chat, profile)?
    } else {
        request_api(endpoint.model, chat, profile)?
    };
    if endpoint.account_id.is_none() {
        body["max_output_tokens"] = json!(chat.max_tokens);
    }
    if sends_prompt_cache_key(profile, endpoint.account_id.is_some(), endpoint.url)
        && let Some(key) = cache_key
    {
        body["prompt_cache_key"] = json!(key);
    }
    let dialect = dialect(endpoint.url, endpoint.account_id.is_some(), endpoint.model);
    apply_dialect(&mut body, dialect);
    let original_instructions = body["instructions"].as_str().unwrap_or("");
    body["instructions"] = json!(if original_instructions.is_empty() {
        instructions.to_owned()
    } else {
        format!("{original_instructions}\n\n{instructions}")
    });
    let retained = if v2 {
        let mut candidates = Vec::new();
        for message in &chat.messages {
            if !message["dial_compaction_model"].is_null() {
                candidates.extend(
                    message["dial_provider_content"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|item| {
                            item["type"] == "dial_response_item"
                                && item["item"]["type"] == "message"
                                && item["item"]["role"] == "user"
                                && authored_user_content(&item["item"]["content"])
                        })
                        .map(|item| item["item"].clone()),
                );
            } else if message["role"] == "user"
                && message["dial_transient"] != true
                && message["dial_portable_rules"] != true
                && message["dial_compaction_summary"] != true
                && message["dial_compaction_notes"] != true
                && message["dial_snapcompact"].is_null()
                && message["dial_generated_user"] != true
                && authored_user_content(&message["content"])
            {
                let single = Chat {
                    messages: vec![message.clone()],
                    tools: Vec::new(),
                    temperature: 0.0,
                    max_tokens: chat.max_tokens,
                    seed: None,
                };
                let serialized = request_flat(endpoint.model, &single, None, false)?;
                candidates.extend(
                    serialized["input"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .cloned()
                        .map(|mut item| {
                            // Request shorthand omits type; retained native replay needs the
                            // explicit message tag for accounting and later compaction passes.
                            item["type"] = json!("message");
                            item
                        }),
                );
            }
        }
        let mut remaining = u64::from(retained_budget.min(64_000));
        let mut kept = Vec::new();
        for candidate in candidates.into_iter().rev() {
            let cost = crate::llm::wire::estimate(&candidate);
            if cost > remaining {
                break;
            }
            remaining -= cost;
            kept.push(candidate);
        }
        kept.reverse();
        kept
    } else {
        Vec::new()
    };
    let identity = endpoint
        .account_id
        .map(|account_id| {
            codex_headers(&CodexIdentity {
                account_id,
                token: endpoint.token,
                model: endpoint.model,
                service_tier: body["service_tier"].as_str(),
                session: None,
                websocket: false,
            })
        })
        .unwrap_or_default();
    let mut headers: Vec<(&str, &str)> = identity
        .iter()
        .map(|(name, value)| (*name, value.as_str()))
        .collect();
    if endpoint.account_id.is_some() {
        ensure!(
            endpoint.headers.is_empty(),
            "ChatGPT compaction does not permit custom headers"
        );
        if v2 {
            headers.push(("x-codex-beta-features", "remote_compaction_v2"));
        }
    }
    headers.extend_from_slice(endpoint.headers);
    let output;
    let usage;
    if v2 {
        body["input"]
            .as_array_mut()
            .context("Responses compact input is not an array")?
            .push(json!({"type":"compaction_trigger"}));
        body["stream"] = json!(true);
        body["store"] = json!(false);
        let reasoning = requests_reasoning(&body);
        let patience = if dialect.idle_limit {
            Patience::for_stream(timeout, false).expecting_reasoning(reasoning)
        } else {
            stream_patience(endpoint.url, timeout, dialect, reasoning)
        };
        let mut response = super::send_with_headers(
            endpoint.url,
            (!endpoint.token.is_empty()).then_some(endpoint.token),
            &body,
            timeout,
            Some(patience.clone()),
            Some(interrupt.clone()),
            &headers,
        )?;
        super::check_http_status(&mut response, Some(endpoint.token), None)?;
        let mut completed = None;
        let mut done = Vec::new();
        super::stream::read_named_events_with_progress(
            response.body_mut().as_reader(),
            super::MAX_STREAM_BYTES,
            super::stream::MAX_LINE_BYTES,
            patience,
            |data, name| {
                matches!(
                    name,
                    Some("response.output_item.done" | "response.completed" | "response.done")
                ) || serde_json::from_str::<Value>(data).is_ok_and(|event| {
                    advances_reply_event(&event) || event["type"] == "response.done"
                })
            },
            |data, name| {
                if data.trim() == "[DONE]" {
                    return Ok(false);
                }
                let event: Value =
                    serde_json::from_str(data).context("invalid V2 compaction stream JSON")?;
                let usage = &event["response"]["usage"];
                super::usage::capture(super::usage::Snapshot {
                    input: usage["input_tokens"].as_u64(),
                    output: usage["output_tokens"].as_u64(),
                    cache_read: usage["input_tokens_details"]["cached_tokens"].as_u64(),
                    reasoning: usage["output_tokens_details"]["reasoning_tokens"].as_u64(),
                    ..Default::default()
                });
                let kind = event["type"].as_str().or(name);
                match kind {
                    Some("response.output_item.done") => {
                        ensure!(
                            event["item"]["type"] == "compaction"
                                || event["item"]["type"] == "compaction_summary",
                            "V2 compaction returned non-compaction output"
                        );
                        done.push(event["item"].clone());
                        ensure!(
                            done.len() <= 1,
                            "V2 compaction returned more than one output item"
                        );
                    }
                    Some("response.completed" | "response.done") => {
                        ensure!(
                            completed.is_none()
                                && (event["response"]["status"] == "completed"
                                    || (kind == Some("response.done")
                                        && event["response"]["status"].is_null())),
                            "V2 compaction did not complete exactly once"
                        );
                        ensure!(
                            done.len() == 1,
                            "V2 compaction completed without exactly one streamed native output item"
                        );
                        completed = Some(event["response"].clone());
                        if interrupt.load(Ordering::SeqCst) {
                            return Err(super::Interrupted.into());
                        }
                        return Ok(true);
                    }
                    Some(kind @ ("response.failed" | "response.incomplete" | "error")) => {
                        return Err(TerminalFailure::from_event(kind, &event, "").into());
                    }
                    _ => {}
                }
                if interrupt.load(Ordering::SeqCst) {
                    return Err(super::Interrupted.into());
                }
                Ok(false)
            },
        )?;
        let response = completed.ok_or({
            super::stream::IncompleteStream("V2 compaction stream ended before response.completed")
        })?;
        output = done;
        ensure!(
            output.len() == 1,
            "V2 compaction requires exactly one output item"
        );
        usage = response["usage"].clone();
    } else {
        ensure!(
            endpoint.account_id.is_none(),
            "ChatGPT has no automatic V1 compact endpoint"
        );
        let input = body["input"].take();
        let body =
            json!({"model":endpoint.model,"input":input,"instructions":body["instructions"]});
        let url = format!("{}/compact", endpoint.url.trim_end_matches('/'));
        let response = super::provider::compaction::post_json(
            &url,
            (!endpoint.token.is_empty()).then_some(endpoint.token),
            &body,
            timeout,
            interrupt.clone(),
            &headers,
        )?;
        output = response["output"]
            .as_array()
            .cloned()
            .context("V1 compaction response has no output")?;
        usage = response["usage"].clone();
    }
    if interrupt.load(Ordering::SeqCst) {
        return Err(super::Interrupted.into());
    }
    let mut items = if v2 { retained } else { Vec::new() };
    let mut native = 0usize;
    let mut summary = None;
    for mut item in output {
        match item["type"].as_str() {
            Some("compaction") => {
                ensure!(
                    item["encrypted_content"]
                        .as_str()
                        .is_some_and(|s| !s.is_empty()),
                    "Responses compaction has no encrypted state"
                );
                native += 1;
            }
            Some("compaction_summary") => {
                ensure!(
                    item["summary"]
                        .as_str()
                        .or_else(|| item["content"].as_str())
                        .is_some_and(|s| !s.is_empty()),
                    "Responses compaction_summary has no summary state"
                );
                native += 1;
            }
            Some("message") if !v2 => {
                ensure!(
                    matches!(item["role"].as_str(), Some("user" | "assistant")),
                    "V1 compaction returned an invalid message role"
                );
                // V1 may echo source users. Strip the exact transient note even if the
                // provider normalizes input_text to output_text/text blocks or adds ids.
                if item["role"] == "user"
                    && compact_user_text(&item["content"])
                        .is_some_and(|text| supplemental.iter().any(|note| *note == text))
                {
                    continue;
                }
            }
            _ => bail!("Responses compaction returned unsupported output; no tools were executed"),
        }
        if let Some(text) = item["summary"]
            .as_str()
            .or_else(|| item["content"].as_str())
            && !text.trim().is_empty()
        {
            summary = Some(text.to_owned());
        }
        if let Some(object) = item.as_object_mut() {
            object.remove("status");
        }
        items.push(item);
    }
    ensure!(
        native == 1,
        "Responses compaction requires exactly one native compaction item"
    );
    let retained_messages = items
        .iter()
        .filter(|item| item["type"] == "message")
        .count();
    let summary = summary.unwrap_or_else(|| "Provider-native encrypted compaction state; the full immutable conversation remains in the session archive.".to_owned());
    let reply = Reply {
        text: summary.clone(),
        finish_reason: "compaction".into(),
        prompt_tokens: usage["input_tokens"].as_u64(),
        completion_tokens: usage["output_tokens"].as_u64(),
        cached_prompt_tokens: usage["input_tokens_details"]["cached_tokens"].as_u64(),
        reasoning_tokens: usage["output_tokens_details"]["reasoning_tokens"].as_u64(),
        ..Reply::default()
    };
    let wrappers = items
        .into_iter()
        .map(|item| json!({"type":"dial_response_item","item":item,"scope":scope}))
        .collect::<Vec<_>>();
    Ok(super::provider::NativeCompactionReply {
        summary: summary.clone(),
        prefix: vec![
            json!({"role":"assistant","content":summary,"dial_compaction_model":endpoint.model,"dial_provider_content":wrappers}),
        ],
        reply,
        retained_messages,
        notices: Vec::new(),
    })
}

fn compact_user_text(content: &Value) -> Option<String> {
    if let Some(text) = content.as_str() {
        return Some(text.to_owned());
    }
    let parts = content.as_array()?;
    let mut text = String::new();
    for part in parts {
        if !matches!(
            part["type"].as_str(),
            Some("input_text" | "output_text" | "text")
        ) {
            return None;
        }
        text.push_str(part["text"].as_str()?);
    }
    Some(text)
}

#[cfg(test)]
mod tests;
