//! Anthropic native Messages SSE accumulation. Signed thinking blocks survive tool replay.
use super::{Interrupted, Reply, StreamEvent};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub const BASE_URL: &str = "https://api.anthropic.com/v1";

/// Whether to offer this Claude model deferred tools and `tool_reference` results
/// (platform.claude.com/docs/en/agents-and-tools/tool-use/tool-search-tool). Only the closed set
/// of generations before 4.5 is excluded, so a newly released model needs no entry here. An
/// endpoint that refuses them is resent the plain set (see [`deferral_rejected`]).
pub fn defers_tools(model: &str) -> bool {
    crate::llm::identity::Identity::new(model).claude_4_5_or_later()
}

#[cfg(any(test, feature = "test-support"))]
pub use crate::llm::TestFirstParty;

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static TEST_FIRST_PARTY: std::cell::RefCell<Option<String>> =
        const { std::cell::RefCell::new(None) };
}

/// Treat `origin` (`scheme://host:port`) as Anthropic's first-party host on this thread, so a
/// fake server can exercise wire behaviour gated on `api.anthropic.com`.
#[cfg(any(test, feature = "test-support"))]
pub fn test_first_party(origin: &str) -> TestFirstParty {
    super::override_first_party(&TEST_FIRST_PARTY, origin)
}

/// Whether `url` is Anthropic's own Messages host (exactly `api.anthropic.com`), never a proxy.
pub(in crate::llm) fn first_party(url: &str) -> bool {
    #[cfg(any(test, feature = "test-support"))]
    if super::test_origin_matches(&TEST_FIRST_PARTY, url) {
        return true;
    }
    super::host_of(url).as_deref() == Some("api.anthropic.com")
}

/// The tool exposure a Messages request to `url` uses: deferred tools only on the first-party
/// host, without a proxy body hook, for Claude 4.5 or later, unless that endpoint and model have
/// already refused them in this process. Everything else is sent plain.
pub(in crate::llm) fn tool_exposure(
    url: &str,
    model: &str,
    shaped: bool,
) -> super::tool_offer::Exposure {
    if !shaped && first_party(url) && defers_tools(model) && !deferral_refused(url, model) {
        super::tool_offer::Exposure::Deferred
    } else {
        super::tool_offer::Exposure::Plain
    }
}

/// Whether a 400 says the request's `defer_loading` tools or `tool_reference` results were not
/// accepted. The request is then resent plain and the refusal is remembered.
pub(in crate::llm) fn deferral_rejected(status: u16, body: &[u8]) -> bool {
    if status != 400 {
        return false;
    }
    let text = String::from_utf8_lossy(body).to_ascii_lowercase();
    ["defer_loading", "tool_reference", "tool reference"]
        .iter()
        .any(|field| text.contains(field))
}

/// Endpoints (URL without query) and models that refused deferred tools in this process.
static DEFERRAL_REFUSED: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashSet<(String, String)>>,
> = std::sync::LazyLock::new(Default::default);

fn deferral_key(url: &str, model: &str) -> (String, String) {
    (
        url.split('?').next().unwrap_or(url).to_owned(),
        model.to_owned(),
    )
}

fn deferral_refused(url: &str, model: &str) -> bool {
    DEFERRAL_REFUSED
        .lock()
        .is_ok_and(|set| set.contains(&deferral_key(url, model)))
}

/// Remember that this endpoint and model refused deferred tools: later requests start plain.
pub(in crate::llm) fn refuse_deferral(url: &str, model: &str) {
    if let Ok(mut set) = DEFERRAL_REFUSED.lock() {
        set.insert(deferral_key(url, model));
    }
}

/// A structurally unfinished generation, not a completed reply or executable call.
/// Static text only: safe to preserve through provider error redaction.
#[derive(Debug)]
pub(in crate::llm) struct IncompleteStream;
impl std::fmt::Display for IncompleteStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Anthropic stream ended before blocks or stop reason completed")
    }
}
impl std::error::Error for IncompleteStream {}

/// Shared progress policy for transport idle handling and the agent silence watchdog.
/// Usage updates, keepalives, unknown extensions and empty deltas are not output.
/// Lifecycle events are bounded by the accumulator's duplicate/block checks.
pub(in crate::llm) fn advances_reply(data: &str) -> bool {
    // The accumulator still reports malformed input; do not hide it as a stall.
    serde_json::from_str::<Value>(data).is_ok_and(|event| advances_event(&event))
}

fn advances_event(event: &Value) -> bool {
    match event["type"].as_str() {
        Some("message_start" | "content_block_start" | "content_block_stop" | "message_stop") => {
            true
        }
        Some("content_block_delta") => {
            let delta = &event["delta"];
            let field = match delta["type"].as_str() {
                Some("text_delta") => "text",
                Some("thinking_delta") => "thinking",
                Some("signature_delta") => "signature",
                Some("input_json_delta") => "partial_json",
                _ => return false,
            };
            delta[field].as_str().is_some_and(|piece| !piece.is_empty())
        }
        _ => false,
    }
}

/// Whether `event` only shows that the server is still generating: a `ping`, or a thinking delta
/// without text, which replaces pings while the model thinks longer than its summary shows.
fn keeps_alive(event: &Value) -> bool {
    event["type"] == "ping"
        || (event["type"] == "content_block_delta"
            && event["delta"]["type"] == "thinking_delta"
            && event["delta"]["thinking"] == "")
}

/// Longest span after the last real progress that keep-alives may cover once the message started.
pub(in crate::llm) const PING_PATIENCE: std::time::Duration = std::time::Duration::from_secs(600);

/// The transport idle clock's progress policy for one Anthropic stream. Anthropic may buffer a tool
/// call's input while the model writes it, sending only `ping` keep-alives (every 30 s) for minutes
/// before the arguments arrive in one burst. A thinking block whose text is omitted streams the
/// same way, and so can the gap before the first content block. Once `message_start` arrived, those
/// keep-alives show the generation is alive, bounded by [`PING_PATIENCE`] since the last
/// real progress, so keep-alives alone cannot hold a reply open indefinitely. Before
/// `message_start` only [`advances_reply`] events count.
#[derive(Default)]
pub(in crate::llm) struct ReplyProgress {
    last_progress: Option<std::time::Instant>,
    message_started: bool,
    keepalive_since_progress: bool,
    text_open: bool,
    stopping: bool,
}

impl ReplyProgress {
    /// Payload-free evidence from this attempt, not a diagnosis of the provider.
    pub(in crate::llm) fn stall_detail(&self) -> String {
        let phase = if self.message_started {
            "after message start"
        } else {
            "before message start"
        };
        let activity = if self.keepalive_since_progress {
            "keep-alive received"
        } else {
            "no keep-alive observed"
        };
        format!("Anthropic stream reached the idle limit {phase}; {activity} since last progress")
    }

    /// Whether the server may now stay silent for minutes without having stalled: before or
    /// between content blocks, or inside a thinking or tool-input block. Pings are not guaranteed
    /// to repeat in these gaps. An open text block streams steadily, and after `message_delta`
    /// only the stop event is left.
    pub(in crate::llm) fn may_go_quiet(&self) -> bool {
        self.message_started && !self.text_open && !self.stopping
    }

    pub(in crate::llm) fn advances(&mut self, data: &str) -> bool {
        self.advances_at(data, std::time::Instant::now())
    }

    fn advances_at(&mut self, data: &str, now: std::time::Instant) -> bool {
        let Ok(event) = serde_json::from_str::<Value>(data) else {
            return false;
        };
        self.message_started |= event["type"] == "message_start";
        match event["type"].as_str() {
            Some("content_block_start") => {
                self.text_open = event["content_block"]["type"] == "text";
            }
            Some("content_block_stop") => self.text_open = false,
            Some("message_delta") => self.stopping = true,
            _ => {}
        }
        if advances_event(&event) {
            self.keepalive_since_progress = false;
            self.last_progress = Some(now);
            return true;
        }
        let alive = keeps_alive(&event);
        self.keepalive_since_progress |= alive;
        alive
            && self.message_started
            && self
                .last_progress
                .is_some_and(|last| now.duration_since(last) < PING_PATIENCE)
    }
}

/// Documented fallback when older Models API responses omit max_input_tokens.
/// Live catalog values and explicit operator limits take precedence.
pub(crate) fn documented_context_window(model: &str) -> Option<u32> {
    // https://platform.claude.com/docs/en/models/overview (verified 2026-10-06).
    for (id, window) in [
        ("claude-opus-5-5", 1_000_000),
        ("claude-opus-5", 1_000_000),
        ("claude-sonnet-5-5", 1_000_000),
        ("claude-sonnet-5", 1_000_000),
        ("claude-fable-5-1", 1_000_000),
        ("claude-fable-5", 1_000_000),
        ("claude-haiku-5-5", 1_000_000),
        ("claude-haiku-4-5", 200_000),
    ] {
        if model == id
            || model.strip_prefix(id).is_some_and(|suffix| {
                suffix.len() == 9
                    && suffix.starts_with('-')
                    && suffix[1..].bytes().all(|byte| byte.is_ascii_digit())
            })
        {
            return Some(window);
        }
    }
    // Exact older model cards remain authoritative when the live Models API omits capacity.
    super::catalog::bundled_model("anthropic", model).and_then(|model| model.context_window)
}

pub(crate) fn subscription_token(token: &str) -> bool {
    token.starts_with("sk-ant-oat01-")
}

fn claude_sdk_headers() -> [(&'static str, String); 8] {
    let arch = match std::env::consts::ARCH {
        "x86_64" | "x64" => "x64".to_owned(),
        "aarch64" | "arm64" => "arm64".to_owned(),
        "x86" | "i686" => "x86".to_owned(),
        other => format!("other::{other}"),
    };
    let os = match std::env::consts::OS {
        "macos" => "MacOS".to_owned(),
        "windows" => "Windows".to_owned(),
        "linux" => "Linux".to_owned(),
        "freebsd" => "FreeBSD".to_owned(),
        other => format!("Other::{other}"),
    };
    [
        ("X-Stainless-Arch", arch),
        ("X-Stainless-Lang", "js".into()),
        ("X-Stainless-OS", os),
        ("X-Stainless-Package-Version", "0.112.1".into()),
        ("X-Stainless-Retry-Count", "0".into()),
        ("X-Stainless-Runtime", "node".into()),
        ("X-Stainless-Runtime-Version", "v26.3.0".into()),
        ("X-Stainless-Timeout", "600".into()),
    ]
}
/// Pinned compatibility identity shared by subscription inference and usage requests.
pub(in crate::llm) const CLAUDE_CODE_VERSION: &str = "2.1.290";
pub(in crate::llm) const CLAUDE_USER_AGENT: &str = "claude-cli/2.1.290 (external, cli)";
pub(in crate::llm) const CLAUDE_OAUTH_BETA: &str = "oauth-2025-04-20";
const MODEL_BETAS: &str = "oauth-2025-04-20,interleaved-thinking-2025-05-14,thinking-token-count-2026-05-13,context-management-2025-06-27,prompt-caching-scope-2026-01-05,structured-outputs-2025-12-15";
const MESSAGE_BETAS: &str = "claude-code-20250219,oauth-2025-04-20,interleaved-thinking-2025-05-14,thinking-token-count-2026-05-13,context-management-2025-06-27,prompt-caching-scope-2026-01-05,mid-conversation-system-2026-04-07,effort-2025-11-24,fallback-credit-2026-06-01";
pub(in crate::llm) const USAGE_BETAS: &str = "claude-code-20250219,oauth-2025-04-20,interleaved-thinking-2025-05-14,redact-thinking-2026-02-12,context-management-2025-06-27,prompt-caching-scope-2026-01-05,mid-conversation-system-2026-04-07,advanced-tool-use-2025-11-20,effort-2025-11-24,extended-cache-ttl-2025-04-11";
pub(in crate::llm) const CLAUDE_BILLING_PREFIX: &str = "x-anthropic-billing-header:";
pub(in crate::llm) const CCH_PLACEHOLDER: &str = "cch=00000";
pub(in crate::llm) const CCH_SEED: u64 = 0x4d659218e32a3268;
pub(in crate::llm) const BILLING_SALT: &str = "59cf53e54c78";

/// Claude OAuth requests use Anthropic's native CLI authentication headers.
/// Never forward subscription credentials to a proxy or custom endpoint.
/// Gateways that front the Messages API take their own credential header instead of `x-api-key`:
/// Cloudflare AI Gateway reads `cf-aig-authorization` and Snowflake Cortex a bearer token.
/// The result always carries `anthropic-version` once; callers must not add another.
pub(crate) fn auth_headers(url: &str, token: &str) -> Result<Vec<(&'static str, String)>> {
    ensure!(
        !token.is_empty() && token.bytes().all(|b| b.is_ascii_graphic()),
        "invalid Anthropic credential"
    );
    let mut headers = vec![version_header()];
    if subscription_token(token) {
        let uri: ureq::http::Uri = url
            .parse()
            .context("invalid Anthropic subscription endpoint")?;
        ensure!(
            uri.scheme_str() == Some("https")
                && uri
                    .authority()
                    .is_some_and(|a| a.as_str() == "api.anthropic.com")
                && matches!(uri.path(), "/v1" | "/v1/models" | "/v1/messages")
                && uri.query().is_none(),
            "Anthropic subscription credentials require the official endpoint"
        );
        headers.push(("Authorization", format!("Bearer {token}")));
        headers.extend(claude_sdk_headers());
        let beta = if uri.path() == "/v1/models" {
            MODEL_BETAS
        } else {
            MESSAGE_BETAS
        };
        headers.push(("anthropic-beta", beta.into()));
        headers.push(("User-Agent", CLAUDE_USER_AGENT.into()));
        headers.push(("anthropic-dangerous-direct-browser-access", "true".into()));
        headers.push(("x-app", "cli".into()));
        headers.push(("Connection", "keep-alive".into()));
    } else {
        headers.push(match gateway_auth(url) {
            // developers.cloudflare.com/ai-gateway/usage/providers/anthropic/
            GatewayAuth::Cloudflare => ("cf-aig-authorization", format!("Bearer {token}")),
            // docs.snowflake.com/en/user-guide/snowflake-cortex/cortex-rest-api: Snowflake
            // expects a bearer token (PAT or OAuth), not the SDK's default `x-api-key`.
            GatewayAuth::Bearer => ("Authorization", format!("Bearer {token}")),
            GatewayAuth::ApiKey => ("x-api-key", token.into()),
        });
    }
    Ok(headers)
}

/// The Messages API version header, for requests that send no credential.
pub(crate) fn version_header() -> (&'static str, String) {
    ("anthropic-version", "2023-06-01".into())
}

enum GatewayAuth {
    Cloudflare,
    Bearer,
    ApiKey,
}

fn gateway_auth(url: &str) -> GatewayAuth {
    match super::host_of(url).as_deref() {
        Some("gateway.ai.cloudflare.com") => GatewayAuth::Cloudflare,
        Some(host) if host.ends_with(".snowflakecomputing.com") => GatewayAuth::Bearer,
        _ => GatewayAuth::ApiKey,
    }
}

#[cfg(test)]
mod auth_tests;

#[derive(Default)]
pub(in crate::llm) struct Accumulator {
    blocks: BTreeMap<u64, Value>,
    arguments: BTreeMap<u64, String>,
    open: std::collections::BTreeSet<u64>,
    usage: Value,
    stop_reason: Option<String>,
    stop_details: Value,
    started: bool,
    stopped: bool,
    claude_code_oauth: bool,
}
impl Accumulator {
    pub(in crate::llm) fn for_claude_code() -> Self {
        Self {
            claude_code_oauth: true,
            ..Default::default()
        }
    }
    pub(in crate::llm) fn feed(
        &mut self,
        data: &str,
        on_text: &mut dyn FnMut(&str) -> bool,
        on_event: &mut dyn FnMut(&StreamEvent) -> bool,
    ) -> Result<bool> {
        let event: Value = serde_json::from_str(data).context("invalid Anthropic stream JSON")?;
        match event["type"].as_str().unwrap_or_default() {
            "ping" => {}
            "error" => {
                // These are the streamed equivalents of retryable HTTP errors.
                // Never retain upstream messages, which may contain credentials.
                let kind = event.pointer("/error/type").and_then(Value::as_str);
                let transient = match kind {
                    Some("overloaded_error") => {
                        Some("Anthropic stream overloaded before completion")
                    }
                    Some("api_error") => {
                        Some("Anthropic stream failed with an internal server error")
                    }
                    Some("rate_limit_error") => {
                        Some("Anthropic stream rate limited before completion")
                    }
                    _ => None,
                };
                if let Some(message) = transient {
                    return Err(super::stream::IncompleteStream(message).into());
                }
                bail!(
                    "Anthropic reported a stream error ({})",
                    kind.filter(|s| s.len() <= 80
                        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
                        .unwrap_or("unknown")
                );
            }
            "message_start" => {
                ensure!(!self.started, "duplicate Anthropic message_start");
                self.started = true;
                self.usage = event["message"]["usage"].clone();
                super::usage::capture(super::provider::anthropic_usage_snapshot(&self.usage));
            }
            "content_block_start" => {
                ensure!(
                    self.started && !self.stopped,
                    "Anthropic block before message_start"
                );
                let index = event["index"]
                    .as_u64()
                    .context("Anthropic block has no index")?;
                ensure!(
                    self.blocks.len() < 128 && !self.blocks.contains_key(&index),
                    "duplicate or excessive Anthropic blocks"
                );
                let block = event["content_block"].clone();
                ensure!(
                    block.is_object(),
                    "Anthropic content block is not an object"
                );
                // Thinking and tool input can be buffered for minutes after the
                // first block opens. Report generation without inventing tokens.
                if self.blocks.is_empty()
                    && !on_event(&StreamEvent::Progress(super::ModelProgress::new(
                        super::InferencePhase::Generating,
                    )))
                {
                    return Err(Interrupted.into());
                }
                if let Some(text) = block
                    .get("text")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    && !on_text(text)
                {
                    return Err(Interrupted.into());
                }
                if let Some(text) = block
                    .get("thinking")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    && !on_event(&StreamEvent::Reasoning(text.to_owned()))
                {
                    return Err(Interrupted.into());
                }
                self.blocks.insert(index, block);
                self.open.insert(index);
            }
            "content_block_delta" => {
                let index = event["index"]
                    .as_u64()
                    .context("Anthropic delta has no index")?;
                ensure!(
                    self.open.contains(&index),
                    "Anthropic delta for closed block"
                );
                let block = self
                    .blocks
                    .get_mut(&index)
                    .context("Anthropic delta for unknown block")?;
                let delta = &event["delta"];
                match delta["type"].as_str().unwrap_or_default() {
                    "text_delta" | "thinking_delta" | "signature_delta" => {
                        let (field, kind) = match delta["type"].as_str().unwrap() {
                            "text_delta" => ("text", "text"),
                            "thinking_delta" => ("thinking", "thinking"),
                            _ => ("signature", "thinking"),
                        };
                        ensure!(
                            block["type"] == kind,
                            "Anthropic delta type conflicts with block"
                        );
                        let text = delta[field]
                            .as_str()
                            .context("Anthropic text delta is not a string")?;
                        if block[field].is_null() {
                            block[field] = json!("");
                        }
                        match &mut block[field] {
                            Value::String(buffer) => buffer.push_str(text),
                            _ => bail!("invalid Anthropic block text"),
                        }
                        if field == "text" && !text.is_empty() && !on_text(text) {
                            return Err(Interrupted.into());
                        }
                        if field == "thinking"
                            && !text.is_empty()
                            && !on_event(&StreamEvent::Reasoning(text.to_owned()))
                        {
                            return Err(Interrupted.into());
                        }
                    }
                    "input_json_delta" => {
                        ensure!(
                            matches!(block["type"].as_str(), Some("tool_use" | "server_tool_use")),
                            "Anthropic input delta outside tool block"
                        );
                        let piece = delta["partial_json"]
                            .as_str()
                            .context("invalid Anthropic tool JSON delta")?;
                        self.arguments.entry(index).or_default().push_str(piece);
                        let mut name = block["name"].as_str().unwrap_or_default().to_owned();
                        if self.claude_code_oauth
                            && let Some(stripped) = name.strip_prefix('_')
                        {
                            name = stripped.to_owned();
                        }
                        if block["type"] == "tool_use"
                            && !on_event(&StreamEvent::ToolArguments {
                                index,
                                id: block["id"].as_str().unwrap_or_default().to_owned(),
                                name,
                                delta: piece.to_owned(),
                            })
                        {
                            return Err(Interrupted.into());
                        }
                    }
                    // Unknown delta types (e.g. `citations_delta`) add no reply content; skip them.
                    _ => {}
                }
            }
            "content_block_stop" => {
                let index = event["index"]
                    .as_u64()
                    .context("Anthropic block_stop has no index")?;
                ensure!(
                    self.open.remove(&index),
                    "Anthropic stop for unknown or closed block"
                );
                let block = &self.blocks[&index];
                if block["type"] == "tool_use" {
                    let name = block["name"].as_str().unwrap_or_default();
                    let name = if self.claude_code_oauth {
                        name.strip_prefix('_').unwrap_or(name)
                    } else {
                        name
                    };
                    let arguments = self
                        .arguments
                        .get(&index)
                        .cloned()
                        .unwrap_or_else(|| block["input"].to_string());
                    if !on_event(&StreamEvent::ToolCallComplete {
                        index,
                        id: block["id"].as_str().unwrap_or_default().to_owned(),
                        name: name.to_owned(),
                        arguments,
                    }) {
                        return Err(Interrupted.into());
                    }
                }
                if let Some(raw) = self.arguments.remove(&index) {
                    // No-argument tools stream a single empty `partial_json`; that means `{}`.
                    // Unparseable text is kept verbatim so the refusal can show the model its input.
                    self.blocks.get_mut(&index).unwrap()["input"] = if raw.trim().is_empty() {
                        json!({})
                    } else {
                        super::json_repair::parse_arguments(&raw)
                            .unwrap_or_else(|| Value::String(raw.clone()))
                    };
                }
            }
            "message_delta" => {
                ensure!(self.started, "Anthropic message delta before start");
                if let Some(reason) = event["delta"]["stop_reason"].as_str() {
                    self.stop_reason = Some(reason.to_owned());
                }
                if event["delta"]["stop_details"].is_object() {
                    self.stop_details = event["delta"]["stop_details"].clone();
                }
                if let Some(fields) = event["usage"].as_object() {
                    if !self.usage.is_object() {
                        self.usage = json!({});
                    }
                    for (key, value) in fields {
                        if key == "cache_creation"
                            && let Some(incoming) = value.as_object()
                            && let Some(existing) = self.usage[key].as_object_mut()
                        {
                            // A delta may repeat only one TTL bucket; keep the other from message_start.
                            existing.extend(incoming.clone());
                        } else if !value.is_null() {
                            self.usage[key] = value.clone();
                        }
                    }
                }
                super::usage::capture(super::provider::anthropic_usage_snapshot(&self.usage));
            }
            "message_stop" => {
                if !(self.started
                    && self.stop_reason.is_some()
                    && (self.open.is_empty() || self.cut_off()))
                {
                    return Err(IncompleteStream.into());
                }
                self.stopped = true;
                return Ok(true);
            }
            // Unknown event types are future extensions; they must not abort the reply.
            _ => {}
        }
        // The transport's idle clock and the agent's silence watchdog must see the same real
        // progress. Signatures and lifecycle transitions have no text callback of their own.
        if advances_reply(data) && !on_event(&StreamEvent::Activity) {
            return Err(Interrupted.into());
        }
        Ok(false)
    }
    /// Whether the provider reported that it stopped generating early. Such a reply is final even
    /// with a block still open or `message_stop` missing: resending the same request would hit the
    /// same stop, so it must reach the agent's recovery instead of the transport's retry.
    pub(in crate::llm) fn cut_off(&self) -> bool {
        matches!(
            self.stop_reason.as_deref(),
            Some("max_tokens" | "model_context_window_exceeded" | "refusal")
        )
    }
    pub(in crate::llm) fn finish(mut self) -> Result<Reply> {
        if !(self.stopped || self.cut_off()) {
            return Err(IncompleteStream.into());
        }
        let unfinished = !self.open.is_empty();
        for index in std::mem::take(&mut self.open) {
            let raw = self.arguments.remove(&index).unwrap_or_default();
            if let Some(block) = self.blocks.get_mut(&index)
                && block["type"] == "tool_use"
            {
                // Text, never an object: input that happens to parse is still an unfinished call.
                block["input"] = Value::String(raw);
            }
        }
        let mut reply = super::provider::anthropic_reply(
            &json!({"content":self.blocks.into_values().collect::<Vec<_>>(),"stop_reason":self.stop_reason,"stop_details":self.stop_details,"usage":self.usage}),
        )?;
        if unfinished {
            // An unsigned thinking block or partial call is not valid native history; the
            // portable text is replayed instead.
            reply.provider_content.clear();
        }
        Ok(reply)
    }
}

#[cfg(test)]
mod tests;
