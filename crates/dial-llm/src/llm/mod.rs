//! Blocking OpenAI-compatible chat client for `mlx_lm.server` and remote
//! OpenAI-style endpoints.
//!
//! The client never retries (see `provider` for bounded endpoint retries) and
//! never echoes request content or credentials into errors: prompts may
//! contain private data, so error text carries only the HTTP status and a
//! short excerpt of the *server's* reply, with the bearer token redacted.
//!
//! Besides plain and streaming (SSE) completions this module lifts tool calls
//! that a server returned as plain text (`<tool_call>…</tool_call>`) into structured
//! [`ToolCall`]s when the request offered tools.

mod adapters;
use adapters::{copilot, coreweave, factory_droid, gitlab_duo_agent, opencode};
mod auth_state;
pub use auth_state::{auth, catalog, credential_store, secrets};
mod clients;
use clients::anthropic_cache;
pub use clients::{
    agy, anthropic, anthropic_oauth, apple, chatgpt, codex_ws, ollama, openrouter, responses,
};
pub(crate) use clients::{azure, gemini};
pub mod auth_service;
pub mod decision;
mod local;
pub use local::{
    local_evidence, local_fit, local_format, local_hints, local_runtime, local_sampling,
    local_server,
};
mod model_meta;
pub(crate) use model_meta::template_framing;
pub use model_meta::{
    download, identity, model_config, model_sampling, policy, profiles, template_options,
};
pub mod oauth;
pub mod provider;
mod requests;
pub use requests::{batch, cache_warmer, fallback, images, media, messages, prompt, usage, wire};
mod resilience;
pub use resilience::{errors, reasoning_memory, reliability, steering, thinking_loop};
use resilience::{retry, schema_fit};
pub mod server;
mod tool_codec;
pub use text_tool_calls::mentions_call_markup;
pub use tool_codec::{json_repair, tool_dialect, tool_offer, tool_repair};
use tool_codec::{markup, text_tool_calls};
mod transport;
use transport::{cancel, connect, key_pool, stream, transports, ws_setup};
pub mod usage_report;
pub mod wire_exchange;
pub(crate) use cancel::Patience;
#[cfg(any(test, feature = "test-support"))]
pub mod fake;

/// Whether `url` is on `origin` (`scheme://host:port`), so `…:5000` does not match `…:50001`.
#[cfg(any(test, feature = "test-support"))]
fn same_origin(url: &str, origin: &str) -> bool {
    url.strip_prefix(origin)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// Per-thread test override of one provider's first-party host. Each provider owns its slot, so
/// overriding one host never reroutes another provider.
#[cfg(any(test, feature = "test-support"))]
pub(crate) type FirstPartySlot = std::thread::LocalKey<std::cell::RefCell<Option<String>>>;

/// Restores a provider's first-party host check when dropped.
#[cfg(any(test, feature = "test-support"))]
pub struct TestFirstParty(&'static FirstPartySlot);

#[cfg(any(test, feature = "test-support"))]
impl Drop for TestFirstParty {
    fn drop(&mut self) {
        self.0.with(|cell| cell.borrow_mut().take());
    }
}

/// Treat `origin` (`scheme://host:port`) as the provider's first-party host on this thread.
#[cfg(any(test, feature = "test-support"))]
pub(crate) fn override_first_party(slot: &'static FirstPartySlot, origin: &str) -> TestFirstParty {
    slot.with(|cell| *cell.borrow_mut() = Some(origin.to_owned()));
    TestFirstParty(slot)
}

/// Whether `url` is on the origin this thread's test override names in `slot`.
#[cfg(any(test, feature = "test-support"))]
pub(crate) fn test_origin_matches(slot: &'static FirstPartySlot, url: &str) -> bool {
    slot.with(|cell| {
        cell.borrow()
            .as_deref()
            .is_some_and(|origin| same_origin(url, origin))
    })
}

use anyhow::{Context, Result, bail, ensure};
use dial_tool_calls::normalize_arguments;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::fmt;
use std::io::Read;
use std::sync::{Arc, atomic::AtomicBool};
use std::time::Duration;

/// `mlx_lm.server` maps this model name to the model/adapter it was started
/// with. Any other value makes the server try to load that path or repo on
/// demand, so callers talking to a `ModelServer` must always send this label.
pub const SERVER_MODEL: &str = "default_model";

/// Largest accepted non-streaming response body.
pub const MAX_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
/// Largest accepted raw streamed body (SSE/NDJSON framing included). Streaming wraps every few
/// tokens in JSON, so this is several times the longest decoded reply. Exceeding it ends the
/// attempt as a retryable incomplete stream, never as a partially executed reply.
pub const MAX_STREAM_BYTES: usize = 64 * 1024 * 1024;
/// Most error-body bytes read for classification (Google RPC details follow the message).
const ERROR_EXCERPT_BYTES: usize = 4096;
/// Longest server error excerpt placed in an error message.
const DISPLAY_EXCERPT_BYTES: usize = 512;

/// The caller's text callback returned false; the stream was abandoned and the
/// connection dropped. Match with `error.downcast_ref::<Interrupted>()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Interrupted;

impl fmt::Display for Interrupted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("interrupted")
    }
}

impl std::error::Error for Interrupted {}

/// The server answered with a non-2xx status.
#[derive(Debug)]
pub struct HttpError {
    pub status: u16,
    excerpt: String,
    pub retry_after: Option<Duration>,
    /// Decided from the full body before any redaction replaces the excerpt.
    pub class: errors::ErrorClass,
    /// `x-should-retry: false`: the provider says resending this exact request cannot succeed.
    /// The class is kept, so key/account rotation and model fallback still apply.
    pub retry_refused: bool,
    invalid_encrypted_content: bool,
    /// Provider text of a tool-schema refusal, longer than the excerpt. Only matched, never shown.
    schema_rejection: Option<String>,
}

impl fmt::Display for HttpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "model server returned HTTP {}: {}",
            self.status, self.excerpt
        )
    }
}

impl std::error::Error for HttpError {}

/// The provider explicitly rejected encrypted Responses input, not an unrelated bad request.
pub fn rejects_encrypted_responses_input(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<HttpError>()
        .is_some_and(|error| error.invalid_encrypted_content)
        || error
            .downcast_ref::<responses::TerminalFailure>()
            .is_some_and(|error| error.invalid_encrypted_content())
}

/// The request could not be sent or no response head arrived.
#[derive(Debug)]
pub struct TransportError {
    message: String,
    /// A connection or timeout failure before the response body was available.
    pub connection: bool,
}

impl fmt::Display for TransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for TransportError {}

/// Whether retrying is reasonable before a response body has been consumed.
pub fn is_transient(error: &anyhow::Error) -> bool {
    if let Some(http) = error.downcast_ref::<HttpError>() {
        return http.class.is_retryable() && !http.retry_refused;
    }
    error
        .downcast_ref::<TransportError>()
        .is_some_and(|t| t.connection)
}

#[derive(Debug, Clone)]
pub struct Chat {
    pub messages: Vec<Value>,
    /// OpenAI function schemas: `{"type":"function","function":{...}}`.
    pub tools: Vec<Value>,
    pub temperature: f64,
    pub max_tokens: u32,
    pub seed: Option<u64>,
}

impl Chat {
    /// The request as the JSON object `before_provider_request` hooks receive and may rewrite.
    pub fn to_payload(&self) -> Value {
        serde_json::json!({
            "messages": self.messages,
            "tools": self.tools,
            "temperature": self.temperature,
            "max_tokens": self.max_tokens,
            "seed": self.seed,
        })
    }

    /// Rebuild the request from a hook-rewritten payload. A malformed payload is an error, so the
    /// provider never receives a body the hooks did not validly produce.
    pub fn from_payload(payload: Value) -> Result<Self> {
        #[derive(serde::Deserialize)]
        struct Wire {
            messages: Vec<Value>,
            tools: Vec<Value>,
            temperature: f64,
            max_tokens: u32,
            seed: Option<u64>,
        }
        let wire: Wire = serde_json::from_value(payload).map_err(|error| {
            anyhow::anyhow!("before_provider_request payload is not a valid request: {error}")
        })?;
        Ok(Self {
            messages: wire.messages,
            tools: wire.tools,
            temperature: wire.temperature,
            max_tokens: wire.max_tokens,
            seed: wire.seed,
        })
    }
}

/// Canonical serialized input envelope size, without allocating a second copy of its JSON.
pub fn input_bytes(request: &Chat) -> Result<usize> {
    #[derive(serde::Serialize)]
    struct Input<'a> {
        messages: &'a [Value],
        tools: &'a [Value],
    }
    struct Counter(usize);
    impl std::io::Write for Counter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 = self.0.checked_add(bytes.len()).ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "serialized input size overflow",
                )
            })?;
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut counter = Counter(0);
    serde_json::to_writer(
        &mut counter,
        &Input {
            messages: &request.messages,
            tools: &request.tools,
        },
    )?;
    Ok(counter.0)
}

/// One tool call, owned by the standalone `dial-tool-calls` crate.
pub use dial_tool_calls::ToolCall;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Reply {
    pub text: String,
    pub tool_calls: Vec<ToolCall>,
    pub finish_reason: String,
    pub prompt_tokens: Option<u64>,
    pub completion_tokens: Option<u64>,
    pub reasoning: String,
    pub reasoning_tokens: Option<u64>,
    pub cached_prompt_tokens: Option<u64>,
    /// Total prompt-cache writes (all TTL buckets). Anthropic: `usage.cache_creation_input_tokens`,
    /// or the sum of the reported buckets when only the split is present.
    pub cache_creation_tokens: Option<u64>,
    /// Anthropic 5-minute cache writes (`usage.cache_creation.ephemeral_5m_input_tokens`).
    /// `None` when the provider did not report the split; never invented as zero.
    pub cache_creation_5m_tokens: Option<u64>,
    /// Anthropic 1-hour cache writes (`usage.cache_creation.ephemeral_1h_input_tokens`).
    /// `None` when the provider did not report the split; never invented as zero.
    pub cache_creation_1h_tokens: Option<u64>,
    /// Effective native cache lifetime accepted for this request, after refusal fallback.
    /// `None` when caching is disabled or the provider's retention is unknown.
    pub cache_warm_tier: Option<cache_warmer::Tier>,
    /// Native content blocks (including signed/redacted thinking) required for tool-turn replay.
    pub provider_content: Vec<Value>,
    /// Host whose API produced `provider_content`, when its opaque blocks (signed thinking) are
    /// only valid there. Stored as `dial_provider_origin` and checked before native replay.
    pub provider_origin: Option<String>,
    /// OpenRouter `reasoning_details` blocks, merged across stream chunks, and the route that
    /// produced them. Stored as `dial_reasoning_details` and replayed only to that route.
    pub reasoning_details: ReasoningDetails,
    /// Provider credit metering for the turn (Devin `creditCost`, `committedCreditCost`,
    /// `committedAcuCost`). `None` when the provider reported none; each field is set only when
    /// the provider reported it non-zero.
    pub credits: Option<ReplyCredits>,
    /// Fingerprint of the final outbound payload that produced this reply (cache diagnostics).
    pub wire: Option<wire::Observation>,
    /// Measured prompt-processing rate (uncached prompt tokens/s), when the server reported it.
    pub prefill_tokens_per_second: Option<f64>,
    /// Measured generation rate (output tokens/s), when the server reported it.
    pub decode_tokens_per_second: Option<f64>,
    /// Seconds the server spent loading the model for this request, when reported (Ollama).
    pub load_secs: Option<f64>,
    /// The tool calls were read out of the reply's text or reasoning by Dial instead of arriving
    /// structured: the server's own tool-call parser did not handle this model's format.
    pub text_calls_lifted: bool,
    /// The message layout dispatch actually sent for this reply's request.
    pub wire_form: messages::WireForm,
    /// How the backend that produced this reply bills it; `None` for replies that did not come
    /// from a provider request (fixtures, synthesized replies).
    pub billing: Option<usage::Billing>,
    /// Wall time from the final attempt's dispatch to its first streamed output (text, reasoning
    /// or tool arguments). `None` when the reply was not streamed through callbacks.
    pub first_output: Option<Duration>,
    /// Reasoning effort the request asked for (`off` when thinking was disabled); `None` leaves
    /// the provider default in place.
    pub requested_effort: Option<String>,
    /// Provider classifier category of a declined turn (`finish_reason == "refusal"`), e.g.
    /// Anthropic `stop_details.category`. A bounded label only, never provider explanation text.
    pub refusal_category: Option<String>,
    /// Tools the provider's own agent harness ran during this reply (`agy`), for display and
    /// history only. Dial never dispatches them and never replays them to a model.
    pub provider_tools: Vec<ProviderTool>,
}

/// OpenRouter `reasoning_details` from one reply. `route` is the producing host and model
/// ([`replay_route`]); the blocks are replayed unmodified, and only to that route, because
/// their signatures and encrypted payloads are not valid elsewhere.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ReasoningDetails {
    pub route: String,
    pub details: Vec<Value>,
}

/// The replay scope of a Chat Completions reply: the endpoint host and the requested model.
fn replay_route(url: &str, model: &str) -> String {
    format!("{}/{model}", host_of(url).unwrap_or_default())
}

/// One tool a provider-side agent harness ran itself. Unlike [`ToolCall`], it is already done.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProviderTool {
    pub id: String,
    /// Display name; chosen so the transcript classifies it like Dial's own tool of that kind.
    pub name: String,
    pub summary: String,
    pub arguments: Value,
    /// `None` while it runs.
    pub result: Option<ProviderToolResult>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProviderToolResult {
    pub text: String,
    pub is_error: bool,
    pub data: Option<Value>,
}

impl ProviderTool {
    /// The persisted record (`dial_provider_tools` entry on the assistant message).
    pub fn record(&self) -> Value {
        let mut record = json!({
            "id": self.id,
            "name": self.name,
            "summary": self.summary,
            "arguments": self.arguments,
        });
        if let Some(result) = &self.result {
            record["text"] = json!(result.text);
            record["is_error"] = json!(result.is_error);
            if let Some(data) = &result.data {
                record["data"] = data.clone();
            }
        }
        record
    }
}

/// A provider stop that is neither a finished answer nor a truncation. See [`Reply::provider_stop`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderStop {
    /// The provider declined the request (`stop_reason: "refusal"`); the content may be empty or
    /// partial and must not be treated as a finished answer. `category` is the provider's label
    /// (Anthropic `stop_details.category`, an open set such as `cyber` or `bio`) when reported.
    Refusal { category: Option<String> },
    /// A server-side tool loop paused (`stop_reason: "pause_turn"`). Sending the conversation
    /// again with this assistant turn appended, and no new user text, resumes it.
    PauseTurn,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ReplyCredits {
    pub cost: Option<i64>,
    pub committed_cost: Option<i64>,
    pub acu_cost: Option<f64>,
}

impl Reply {
    /// `mlx_lm.server` silently drops a tool call whose JSON it cannot parse
    /// (seen with small models emitting `{{...}}`), leaving
    /// `finish_reason == "tool_calls"` with no calls and no text. The engine
    /// should tell the model its call was unreadable rather than treat the turn
    /// as an empty final answer.
    pub fn dropped_tool_call(&self) -> bool {
        self.finish_reason == "tool_calls" && self.tool_calls.is_empty()
    }

    /// The refusal or pause this reply ended with, when it did not finish or truncate normally.
    pub fn provider_stop(&self) -> Option<ProviderStop> {
        match self.finish_reason.as_str() {
            "refusal" | "content_filter" => Some(ProviderStop::Refusal {
                category: self.refusal_category.clone(),
            }),
            "pause_turn" => Some(ProviderStop::PauseTurn),
            _ => None,
        }
    }

    /// Terminal explanation for a provider decline; never a reason to retry an empty answer.
    pub fn refusal_message(&self) -> Option<String> {
        match self.provider_stop()? {
            ProviderStop::Refusal {
                category: Some(category),
            } => Some(format!(
                "The provider declined this request (category: {category})."
            )),
            ProviderStop::Refusal { category: None } => {
                Some("The provider declined this request.".into())
            }
            ProviderStop::PauseTurn => None,
        }
    }
}
/// Stages reported by a local inference engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InferencePhase {
    Loading,
    Processing,
    Generating,
}

/// Origin of a phase-local rate, independent of whether the current token count is exact.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RateSource {
    Native,
    Observed,
    Estimated,
}

/// Optional measurements from a completed request. First output is measured from the
/// final attempt, not from the beginning of the (possibly retried) request.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct InferenceTiming {
    pub first_output_ms: Option<u64>,
    pub load_secs: Option<f64>,
    pub prefill_tokens_per_second: Option<f64>,
    pub decode_tokens_per_second: Option<f64>,
}

/// Whole-request output throughput includes prompt processing and retry delays.
pub fn request_tokens_per_second(output: Option<u64>, seconds: f64) -> Option<f64> {
    output
        .map(|n| n as f64 / seconds)
        .filter(|r| r.is_finite() && *r > 0.0)
}

impl Reply {
    pub fn inference_timing(&self) -> InferenceTiming {
        let valid = |rate: &f64| rate.is_finite() && *rate > 0.0;
        InferenceTiming {
            first_output_ms: self.first_output.map(|d| d.as_millis() as u64),
            load_secs: self.load_secs.filter(|n| n.is_finite() && *n >= 0.0),
            prefill_tokens_per_second: self.prefill_tokens_per_second.filter(valid),
            decode_tokens_per_second: self.decode_tokens_per_second.filter(valid),
        }
    }
}

/// Request-local telemetry. It never becomes conversation content or billable usage.
#[derive(Debug, Clone, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct ModelProgress {
    pub phase: InferencePhase,
    #[serde(default)]
    pub processed_tokens: Option<u64>,
    #[serde(default)]
    pub prompt_tokens: Option<u64>,
    #[serde(default)]
    pub output_tokens: Option<u64>,
    #[serde(default)]
    pub tokens_per_second: Option<f64>,
    #[serde(default)]
    pub rate_source: Option<RateSource>,
    #[serde(default)]
    pub estimated: bool,
    /// Prompt tokens served from the server's prompt cache (llama.cpp `prompt_progress.cache`).
    #[serde(default)]
    pub cached_tokens: Option<u64>,
    /// Seconds remaining, computed by the agent from measured speed; never sent by a server.
    #[serde(default)]
    pub eta_secs: Option<f64>,
}

impl ModelProgress {
    pub fn new(phase: InferencePhase) -> Self {
        Self {
            phase,
            processed_tokens: None,
            prompt_tokens: None,
            output_tokens: None,
            tokens_per_second: None,
            rate_source: None,
            estimated: false,
            cached_tokens: None,
            eta_secs: None,
        }
    }

    pub fn normalize(&mut self) {
        self.tokens_per_second = self.tokens_per_second.filter(|n| n.is_finite() && *n > 0.0);
        self.rate_source = self
            .tokens_per_second
            .map(|_| self.rate_source.unwrap_or(RateSource::Native));
        self.eta_secs = self.eta_secs.filter(|n| n.is_finite() && *n >= 0.0);
        if let (Some(done), Some(total)) = (self.processed_tokens, self.prompt_tokens) {
            self.processed_tokens = Some(done.min(total));
        }
    }
}

/// Incremental provider events, separate from visible answer text and retry notices.
#[derive(Debug, Clone, PartialEq)]
pub enum StreamEvent {
    /// Backoff begins (`waiting`) or a fresh request starts. Consumers must
    /// reset request-local estimates and reasoning guards between attempts.
    Retry {
        waiting: bool,
    },
    Progress(ModelProgress),
    /// The model is ready, but the server has not acknowledged the real request.
    WaitingForResponse,
    /// Validated provider activity without displayable content (e.g. signed thinking or block
    /// transitions). Not a keepalive, token estimate, or evidence that generation has started.
    Activity,
    /// A provider explicitly left visible reasoning, even if output bytes haven't arrived yet.
    ReasoningEnded,
    /// Displayable provider workflow activity, not generated answer or thought text.
    ProviderStatus(String),
    /// A tool the provider's own harness started (`result: None`) or finished. Display only.
    ProviderTool(ProviderTool),
    /// Generated text withheld from the visible callback while tool syntax is being collected.
    /// Counts as output and liveness, but is neither prose nor an executable tool call.
    HiddenText(String),
    Reasoning(String),
    ToolArguments {
        index: u64,
        id: String,
        name: String,
        delta: String,
    },
    /// Provider-confirmed complete call, with authoritative arguments (not a JSON heuristic).
    ToolCallComplete {
        index: u64,
        id: String,
        name: String,
        arguments: String,
    },
}

/// Ceiling on one streamed reply. Not a policy: silence is bounded by [`Patience`]; this only keeps a stream
/// that never ends from running forever.
const STREAM_CEILING: Duration = Duration::from_secs(6 * 3600);

/// Redirects stay off for every target: following one would replay the bearer
/// token to whatever host the server names. Remote targets honour the
/// environment's proxy settings; loopback and LAN targets never use a proxy.
///
/// A non-streaming call is bounded as a whole by `timeout_secs`. A streaming call (`patience`) is not: opening the
/// connection and sending the request are bounded, then the transport enforces only how long the server may stay
/// silent (see [`cancel::Patience`]).
pub fn agent_with(
    timeout_secs: u64,
    env_proxy: bool,
    interrupt: Option<Arc<AtomicBool>>,
    patience: Option<Patience>,
) -> ureq::Agent {
    agent_with_policy(
        HttpPolicy {
            redirects: RedirectPolicy::Refuse,
            proxy: if env_proxy {
                ProxyPolicy::Environment
            } else {
                ProxyPolicy::Direct
            },
            deadline: match patience {
                Some(patience) => HttpDeadline::Streaming {
                    patience,
                    read_ceiling: (timeout_secs > 0).then_some(STREAM_CEILING),
                },
                None => HttpDeadline::WholeRequest(
                    (timeout_secs > 0).then(|| Duration::from_secs(timeout_secs)),
                ),
            },
        },
        interrupt,
    )
}

/// Construction policy only: authentication, guarded resolvers and protocol framing stay with callers.
#[derive(Clone, Debug)]
pub(crate) struct HttpPolicy {
    pub redirects: RedirectPolicy,
    pub proxy: ProxyPolicy,
    pub deadline: HttpDeadline,
}
#[derive(Clone, Copy, Debug)]
pub(crate) enum RedirectPolicy {
    Refuse,
    Follow(u32),
}
#[derive(Clone, Copy, Debug)]
pub(crate) enum ProxyPolicy {
    Environment,
    Direct,
}
#[derive(Clone, Debug)]
pub(crate) enum HttpDeadline {
    WholeRequest(Option<Duration>),
    Streaming {
        patience: Patience,
        read_ceiling: Option<Duration>,
    },
}

fn tls_root_certs_from_env() -> Option<ureq::tls::RootCerts> {
    let mut paths: Vec<std::path::PathBuf> =
        ["SSL_CERT_FILE", "REQUESTS_CA_BUNDLE", "NODE_EXTRA_CA_CERTS"]
            .into_iter()
            .filter_map(std::env::var_os)
            .filter(|value| !value.is_empty())
            .map(std::path::PathBuf::from)
            .collect();
    if paths.is_empty() {
        return None;
    }
    #[cfg(unix)]
    {
        let system_bundle = std::path::PathBuf::from("/etc/ssl/certs/ca-certificates.crt");
        if system_bundle.is_file() && !paths.contains(&system_bundle) {
            paths.push(system_bundle);
        }
    }
    let mut certs = Vec::new();
    for path in paths {
        if let Ok(bytes) = std::fs::read(&path) {
            for item in ureq::tls::parse_pem(&bytes).flatten() {
                if let ureq::tls::PemItem::Certificate(cert) = item {
                    certs.push(cert);
                }
            }
        }
    }
    if certs.is_empty() {
        None
    } else {
        Some(ureq::tls::RootCerts::new_with_certs(&certs))
    }
}

pub(crate) fn agent_with_policy(
    policy: HttpPolicy,
    interrupt: Option<Arc<AtomicBool>>,
) -> ureq::Agent {
    crate::install_tls_provider();
    let builder = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(match policy.redirects {
            RedirectPolicy::Refuse => 0,
            RedirectPolicy::Follow(limit) => limit,
        });
    let builder = if let Some(root_certs) = tls_root_certs_from_env() {
        builder.tls_config(
            ureq::tls::TlsConfig::builder()
                .root_certs(root_certs)
                .build(),
        )
    } else {
        builder
    };
    let builder = match &policy.deadline {
        HttpDeadline::WholeRequest(timeout) => builder.timeout_global(*timeout),
        // `recv_*` ceilings are set (not left unset) so ureq reports the phase in each timeout; the transport reads
        // that to apply the first-event and idle limits.
        HttpDeadline::Streaming { read_ceiling, .. } => builder
            .timeout_global(None)
            .timeout_resolve(Some(Duration::from_secs(15)))
            .timeout_connect(Some(Duration::from_secs(30)))
            .timeout_send_request(Some(Duration::from_secs(60)))
            .timeout_send_body(Some(Duration::from_secs(120)))
            .timeout_recv_response(*read_ceiling)
            .timeout_recv_body(*read_ceiling),
    };
    let builder = if matches!(policy.proxy, ProxyPolicy::Environment) {
        builder
    } else {
        builder.proxy(None)
    };
    let patience = match policy.deadline {
        HttpDeadline::Streaming { patience, .. } => Some(patience),
        HttpDeadline::WholeRequest(_) => None,
    };
    match (patience, interrupt) {
        (Some(patience), interrupt) => {
            cancel::patient_agent(builder.build(), interrupt.unwrap_or_default(), patience)
        }
        (None, Some(interrupt)) => cancel::agent(builder.build(), interrupt),
        (None, None) => ureq::Agent::new_with_config(builder.build()),
    }
}

/// Poll cancellation below TLS while retaining a caller's guarded DNS resolver.
/// The caller still owns bounded DNS, connect and write deadlines.
pub fn cancellable_agent_with_resolver(
    config: ureq::config::Config,
    interrupt: Arc<AtomicBool>,
    resolver: impl ureq::unversioned::resolver::Resolver,
) -> ureq::Agent {
    cancel::agent_with_resolver(config, interrupt, resolver)
}

/// Opens a non-billing background TCP+TLS connection to a hosted provider's origin so the first
/// model request can reuse it from the process-wide connection pool.
pub fn prewarm_origin(base_url: &str) {
    cancel::prewarm_origin(base_url);
}

/// Hosts that are reachable only locally: loopback, RFC 1918 / link-local /
/// unique-local addresses, `localhost`, mDNS `.local` names and Docker's
/// `*.docker.internal` names (`host.docker.internal`, `model-runner.docker.internal`).
pub(crate) fn is_local_host(host: &str) -> bool {
    let host = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_ascii_lowercase();
    if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        return match ip {
            std::net::IpAddr::V4(v4) => v4.is_loopback() || v4.is_private() || v4.is_link_local(),
            std::net::IpAddr::V6(v6) => {
                v6.is_loopback()
                    || (v6.segments()[0] & 0xfe00) == 0xfc00
                    || (v6.segments()[0] & 0xffc0) == 0xfe80
            }
        };
    }
    host == "localhost"
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || host.ends_with(".docker.internal")
}

/// Whether `url` names this machine: `localhost` or a loopback address (bracketed IPv6 included).
/// Private ranges are not loopback, so LAN servers still need an explicit key variable.
pub fn is_loopback_url(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|url| url.host_str().is_some_and(is_loopback_host))
}

/// Whether a URL host names this machine: `localhost` or a loopback address (bracketed IPv6
/// included). Private ranges are not loopback, so LAN servers still need an explicit key variable.
pub fn is_loopback_host(host: &str) -> bool {
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    bare.eq_ignore_ascii_case("localhost")
        || bare
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

pub(crate) fn host_of(url: &str) -> Option<String> {
    url.parse::<ureq::http::Uri>()
        .ok()?
        .host()
        .map(str::to_string)
}

/// Whether `url` addresses a server reachable only from this machine or its network (see
/// [`is_local_host`]). A URL without a host is not local.
pub fn is_local_url(url: &str) -> bool {
    host_of(url).is_some_and(|host| is_local_host(&host))
}

/// The chat-completions URL for `base_url`: `{base}/chat/completions` when the
/// base already has a path (`…/v1`, `…/openai/v1`), and
/// `{base}/v1/chat/completions` for a bare `scheme://host[:port]`, which is
/// how `mlx_lm.server`, Ollama, LM Studio and vLLM are addressed. A base that
/// already ends in `/chat/completions` is used as is.
pub fn completions_url(base_url: &str) -> String {
    let base = base_url.trim_end_matches('/');
    if base.ends_with("/chat/completions") {
        return base.to_string();
    }
    let after_scheme = base.split_once("://").map_or(base, |(_, rest)| rest);
    if after_scheme.contains('/') {
        format!("{base}/chat/completions")
    } else {
        format!("{base}/v1/chat/completions")
    }
}

/// One non-streaming chat completion. `model_label` should be [`SERVER_MODEL`]
/// for servers started by [`crate::llm::server::ModelServer`].
pub fn chat(base_url: &str, model_label: &str, req: &Chat, timeout_secs: u64) -> Result<Reply> {
    chat_with_auth(base_url, None, model_label, req, timeout_secs)
}

/// [`chat`] with an optional bearer token, sent as `Authorization: Bearer`.
pub fn chat_with_auth(
    base_url: &str,
    auth: Option<&str>,
    model_label: &str,
    req: &Chat,
    timeout_secs: u64,
) -> Result<Reply> {
    chat_at(
        &completions_url(base_url),
        auth,
        model_label,
        req,
        timeout_secs,
    )
}

/// Streaming chat completion over SSE. `on_text` receives each non-empty
/// content delta (text of `<tool_call>` blocks is withheld when
/// the request offers tools) and returns false to abandon the stream: the
/// connection is dropped and the call fails with [`Interrupted`].
///
/// Silence is bounded by `timeout_secs` after meaningful progress; local cold starts
/// may wait longer for the first event. A stream that ends before a `finish_reason`
/// or `[DONE]` is discarded (the caller already saw partial text through `on_text`).
pub fn chat_stream(
    base_url: &str,
    auth: Option<&str>,
    model_label: &str,
    req: &Chat,
    timeout_secs: u64,
    on_text: &mut dyn FnMut(&str) -> bool,
) -> Result<Reply> {
    chat_stream_at(
        &completions_url(base_url),
        auth,
        model_label,
        req,
        timeout_secs,
        on_text,
    )
}

/// The provider route is kept together when forwarding a request through transports.
#[derive(Clone, Copy)]
pub(super) struct Endpoint<'a> {
    pub url: &'a str,
    pub auth: Option<&'a str>,
    pub model: &'a str,
    pub headers: &'a [(&'a str, &'a str)],
}

/// Retry-wide limits for one provider chat call: the per-request timeout and the cancellation flag.
pub struct Limits {
    pub timeout_secs: u64,
    pub interrupt: Arc<AtomicBool>,
}

/// Optional per-call controls for a chat request: cancellation, model profile, the reasoning markers
/// of the model's own chat template and the event sink.
pub(super) struct Control<'a> {
    pub interrupt: Option<Arc<AtomicBool>>,
    pub profile: Option<&'a profiles::ModelProfile>,
    pub framing: Option<&'a markup::ReasoningFraming>,
    pub on_event: &'a mut dyn FnMut(&StreamEvent) -> bool,
}

pub(crate) fn chat_at(
    url: &str,
    auth: Option<&str>,
    model_label: &str,
    req: &Chat,
    timeout_secs: u64,
) -> Result<Reply> {
    chat_at_controlled(
        Endpoint {
            headers: &[],
            url,
            auth,
            model: model_label,
        },
        req,
        timeout_secs,
        Control {
            interrupt: None,
            profile: None,
            framing: None,
            on_event: &mut |_| true,
        },
    )
}

fn chat_at_controlled(
    endpoint: Endpoint<'_>,
    req: &Chat,
    timeout_secs: u64,
    control: Control<'_>,
) -> Result<Reply> {
    let Control {
        interrupt,
        profile,
        framing,
        on_event,
    } = control;
    let Endpoint {
        url,
        auth,
        model: model_label,
        headers,
    } = endpoint;
    let (body, dialect) = profiled_chat_body(url, model_label, req, timeout_secs, false, profile)?;
    let mut response = send_with_headers(url, auth, &body, timeout_secs, None, interrupt, headers)?;
    check_http_status(&mut response, auth, Some("reading chat response"))?;
    let bytes = read_bounded(response.body_mut().as_reader(), MAX_RESPONSE_BYTES)
        .context("reading chat response")?;
    ensure!(
        !bytes.truncated,
        "chat response exceeds {MAX_RESPONSE_BYTES} bytes"
    );
    let mut reply = parse_reply(&bytes.data).map_err(|error| response_error(error, auth))?;
    scope_reasoning_details(&mut reply, url, model_label);
    // The streamed path heals leaked `<think>` blocks the same way: they become reasoning, never
    // visible text that a later request would replay as the assistant's answer.
    let (visible_text, leaked_reasoning) =
        markup::Healer::for_dialect(lifting_dialect(dialect, req, profile))
            .with_framing(framing.cloned())
            .rewrite(&reply.text);
    reply.text = visible_text;
    reply.reasoning.push_str(&leaked_reasoning);
    if !reply.reasoning.is_empty() && !on_event(&StreamEvent::Reasoning(reply.reasoning.clone())) {
        return Err(Interrupted.into());
    }
    finish_chat_tools(&mut reply, url, req, profile, dialect)?;
    Ok(reply)
}

pub(crate) fn chat_stream_at(
    url: &str,
    auth: Option<&str>,
    model_label: &str,
    req: &Chat,
    timeout_secs: u64,
    on_text: &mut dyn FnMut(&str) -> bool,
) -> Result<Reply> {
    chat_stream_at_controlled(
        Endpoint {
            headers: &[],
            url,
            auth,
            model: model_label,
        },
        req,
        timeout_secs,
        on_text,
        Control {
            interrupt: None,
            profile: None,
            framing: None,
            on_event: &mut |_| true,
        },
    )
}

fn chat_stream_at_controlled(
    endpoint: Endpoint<'_>,
    req: &Chat,
    timeout_secs: u64,
    on_text: &mut dyn FnMut(&str) -> bool,
    control: Control<'_>,
) -> Result<Reply> {
    let Control {
        interrupt,
        profile,
        framing,
        on_event,
    } = control;
    let Endpoint {
        url,
        auth,
        model: model_label,
        headers,
    } = endpoint;
    let (body, dialect) = profiled_chat_body(url, model_label, req, timeout_secs, true, profile)?;
    let reasoning_requested = requests_reasoning(&body, profile);
    let patience = Patience::for_stream(timeout_secs, is_local_url(url))
        .expecting_reasoning(reasoning_requested);
    let mut response = send_with_headers(
        url,
        auth,
        &body,
        timeout_secs,
        Some(patience.clone()),
        interrupt,
        headers,
    )?;
    check_http_status(&mut response, auth, Some("reading chat response"))?;
    let is_sse = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.to_ascii_lowercase().contains("text/event-stream"));
    let callback = std::cell::RefCell::new(on_event);
    let mut markup = markup::Healer::for_dialect(lifting_dialect(dialect, req, profile))
        .with_framing(framing.cloned());
    let mut hidden =
        |text: &str| (callback.borrow_mut())(&StreamEvent::HiddenText(text.to_owned()));
    // A thinking handoff can supersede a later answer. Hold answer chunks for this
    // opt-in route until we know whether the response is an answer or a handoff.
    let hold_answer = thinking_tool_offer(req, url, profile);
    let mut pending_answer = String::new();
    let mut publish = |text: &str| {
        if hold_answer {
            pending_answer.push_str(text);
            true
        } else {
            on_text(text)
        }
    };
    let mut hider = text_tool_calls::Hider::new(
        &mut publish,
        &mut hidden,
        !req.tools.is_empty()
            && is_local_url(url)
            && !(dialect.is_some() && profile.is_some_and(|p| p.force_tool_choice_none)),
    )
    .for_dialect(lifting_dialect(dialect, req, profile));
    let mut reply = if is_sse {
        let mut accumulator = stream::Accumulator::with_patience(patience.clone());
        if is_local_url(url) {
            accumulator.report_first_response();
        }
        if reasoning_requested {
            accumulator.expect_reasoning();
        }
        let mut forward = |piece: &str| {
            markup.push(piece, &mut |text| hider.push(text), &mut |text| {
                (callback.borrow_mut())(&StreamEvent::Reasoning(text.to_owned()))
            })
        };
        let read = stream::read_events_with_progress(
            response.body_mut().as_reader(),
            MAX_STREAM_BYTES,
            stream::MAX_LINE_BYTES,
            patience,
            // The accumulator marks semantic progress while parsing once; role-only
            // preambles and empty data keepalives must not restart the watchdog.
            |_| false,
            |data| {
                accumulator.feed_with_events(data, &mut forward, &mut |event| {
                    // No native tools were offered. Never publish a speculative execution event
                    // from a server that unexpectedly inferred a native call from ordinary text.
                    if dialect.is_some()
                        && matches!(
                            event,
                            StreamEvent::ToolArguments { .. }
                                | StreamEvent::ToolCallComplete { .. }
                        )
                    {
                        return true;
                    }
                    (callback.borrow_mut())(event)
                })
            },
        );
        if let Err(error) = read {
            // A finish_reason commits this reply. Disconnection or expiration of
            // the trailing-usage grace window must not discard or regenerate it.
            if !accumulator.is_complete()
                || (error.downcast_ref::<stream::IncompleteStream>().is_none()
                    && error.downcast_ref::<stream::StalledStream>().is_none())
            {
                return Err(response_error(error, auth));
            }
        }
        accumulator
            .finish()
            .map_err(|error| response_error(error, auth))?
    } else {
        // A server that ignores `stream: true` answers with one JSON body.
        let bytes = read_bounded(response.body_mut().as_reader(), MAX_RESPONSE_BYTES)
            .context("reading chat response")?;
        ensure!(
            !bytes.truncated,
            "chat response exceeds {MAX_RESPONSE_BYTES} bytes"
        );
        let reply = parse_reply(&bytes.data).map_err(|error| response_error(error, auth))?;
        if !reply.reasoning.is_empty()
            && !(callback.borrow_mut())(&StreamEvent::Reasoning(reply.reasoning.clone()))
        {
            return Err(Interrupted.into());
        }
        let mut visible = |text: &str| hider.push(text);
        let mut reasoning =
            |text: &str| (callback.borrow_mut())(&StreamEvent::Reasoning(text.to_owned()));
        if !markup.push(&reply.text, &mut visible, &mut reasoning) {
            return Err(Interrupted.into());
        }
        reply
    };
    let mut visible = |text: &str| hider.push(text);
    let mut reasoning =
        |text: &str| (callback.borrow_mut())(&StreamEvent::Reasoning(text.to_owned()));
    if !markup.finish(&mut visible, &mut reasoning) {
        return Err(Interrupted.into());
    }
    let (visible_text, leaked_reasoning) =
        markup::Healer::for_dialect(lifting_dialect(dialect, req, profile))
            .with_framing(framing.cloned())
            .rewrite(&reply.text);
    reply.text = visible_text;
    reply.reasoning.push_str(&leaked_reasoning);
    if !hider.finish() {
        return Err(Interrupted.into());
    }
    let handed_off = finish_chat_tools(&mut reply, url, req, profile, dialect)?;
    if reply.tool_calls.is_empty() && !hider.reveal_rejected(&reply.text) {
        return Err(Interrupted.into());
    }
    if !handed_off && !pending_answer.is_empty() && !on_text(&pending_answer) {
        return Err(Interrupted.into());
    }
    scope_reasoning_details(&mut reply, url, model_label);
    Ok(reply)
}

/// Whether a chat completions body asks the model to reason: an effort or thinking switch in any
/// [`profiles::ThinkingFormat`] spelling, or a profile that declares a reasoning API, unless the
/// body turns thinking off. Such a model may accept the request and then stay silent while it
/// reasons, so its stream gets the reasoning patience once the server answered.
fn requests_reasoning(body: &Value, profile: Option<&profiles::ModelProfile>) -> bool {
    let disabled = body["reasoning_effort"] == "none"
        || body["reasoning"]["enabled"] == false
        || body["thinking"]["type"] == "disabled"
        || body["enable_thinking"] == false
        || body["chat_template_kwargs"]["enable_thinking"] == false
        || body["venice_parameters"]["disable_thinking"] == true;
    !disabled
        && (body["reasoning_effort"].is_string()
            || body["reasoning"]["effort"].is_string()
            || body["thinking"]["type"] == "enabled"
            || body["enable_thinking"] == true
            || body["chat_template_kwargs"]["enable_thinking"] == true
            || profile.is_some_and(|p| p.capabilities.reasoning != profiles::ReasoningApi::None))
}

/// Streaming and ordinary requests use the same wire projection. Only an explicit exact-model
/// profile selects a text dialect, and even then the resolved URL must still be private.
fn profiled_chat_body(
    url: &str,
    model: &str,
    req: &Chat,
    _timeout_secs: u64,
    streaming: bool,
    profile: Option<&profiles::ModelProfile>,
) -> Result<(Value, Option<tool_dialect::ToolDialect>)> {
    let wire = policy::ChatWire::for_route(profile.map(|p| p.provider.as_str()), url);
    let mut body = wire_body(model, req, streaming, Some((url, wire)))?;
    let dialect = profile.and_then(|p| p.tool_dialect);
    if let Some(p) = profile {
        p.validate_request(req, false)?;
        p.apply_openai(&mut body);
        openrouter::apply(&mut body, p)?;
        if let Some(dialect) = dialect {
            ensure!(
                is_local_url(url),
                "tool_dialect requires a loopback or private Chat Completions endpoint"
            );
            ensure!(
                !p.tool_repair,
                "native structured repair is incompatible with tool_dialect"
            );
            if p.force_tool_choice_none {
                body["tools"] = json!([]);
            }
            tool_dialect::project(dialect, &mut body)?;
        }
        if p.thinking_tool_calls {
            ensure!(
                is_local_url(url),
                "thinking_tool_calls requires a loopback or private Chat Completions endpoint"
            );
            if thinking_tool_offer(req, url, profile) {
                text_tool_calls::prompt_thinking_handoff(&mut body["messages"]);
            }
        }
    }
    apply_openai_reasoning_limit(&mut body, url, model);
    Ok((body, dialect))
}

/// The dialect when this request offers tools and may lift calls from its reply. Without offered
/// tools, or with `force_tool_choice_none`, the reply is ordinary text: no dialect frame is hidden
/// and reasoning tags still route to reasoning.
fn lifting_dialect(
    dialect: Option<tool_dialect::ToolDialect>,
    req: &Chat,
    profile: Option<&profiles::ModelProfile>,
) -> Option<tool_dialect::ToolDialect> {
    dialect.filter(|_| !req.tools.is_empty() && !profile.is_some_and(|p| p.force_tool_choice_none))
}

fn thinking_tool_offer(req: &Chat, url: &str, profile: Option<&profiles::ModelProfile>) -> bool {
    !req.tools.is_empty()
        && profile.is_some_and(|p| {
            p.thinking_tool_calls
                && p.tool_dialect.is_none()
                && !p.tool_repair
                && !p.force_tool_choice_none
                && !p.capabilities.strict_tools
        })
        && is_local_url(url)
}

/// Reads the reply's tool calls. A text dialect lifts them from the answer text; otherwise a
/// local server's unparsed text calls are lifted. Calls beyond a single-call request are kept, as
/// they are for native calls: the agent's one-call contract decides which of them run, so a
/// surplus call costs a correction round and never the whole reply.
fn finish_chat_tools(
    reply: &mut Reply,
    url: &str,
    req: &Chat,
    profile: Option<&profiles::ModelProfile>,
    dialect: Option<tool_dialect::ToolDialect>,
) -> Result<bool> {
    if let Some(dialect) = dialect {
        ensure!(
            reply.tool_calls.is_empty(),
            "server returned a native tool call despite an empty native tool offer; reset Tool call format to use native calls"
        );
        if !req.tools.is_empty() && !profile.is_some_and(|p| p.force_tool_choice_none) {
            tool_dialect::lift(dialect, reply, &req.tools);
        }
    } else if !req.tools.is_empty() && !profile.is_some_and(|p| p.force_tool_choice_none) {
        if thinking_tool_offer(req, url, profile)
            && text_tool_calls::lift_thinking_handoff(reply, &req.tools)
        {
            return Ok(true);
        }
        lift_text_calls(reply, url, &req.tools);
    }
    Ok(false)
}

/// Lifts tool calls the server returned as text. On loopback/private endpoints only, a call that
/// ends the reasoning of a reply with no answer text is lifted too, and so is a reply that is
/// nothing but pythonic calls to an offered tool.
fn lift_text_calls(reply: &mut Reply, url: &str, tools: &[Value]) {
    // Only a normal terminal reply can promote text into an executable call. In particular,
    // a complete-looking example before the token limit does not commit the truncated turn.
    if !matches!(reply.finish_reason.as_str(), "" | "stop" | "tool_calls") {
        return;
    }
    let structured = !reply.tool_calls.is_empty();
    lift_calls(reply, url, tools);
    reply.text_calls_lifted = !structured && !reply.tool_calls.is_empty();
}

fn lift_calls(reply: &mut Reply, url: &str, tools: &[Value]) {
    if !is_local_url(url) || !reply.tool_calls.is_empty() {
        return;
    }
    let offered: Vec<String> = tools
        .iter()
        .filter_map(|tool| tool["function"]["name"].as_str().map(str::to_owned))
        .collect();
    // Parse into a candidate: rejecting an unoffered call must not erase quoted source text.
    let mut candidate = reply.clone();
    text_tool_calls::apply(&mut candidate, tools);
    text_tool_calls::apply_pythonic(&mut candidate, &offered);
    text_tool_calls::apply_from_reasoning(&mut candidate, tools);
    if !candidate.tool_calls.is_empty()
        && candidate
            .tool_calls
            .iter()
            .all(|call| offered.contains(&call.name))
    {
        *reply = candidate;
    }
}

/// Unprofiled OpenAI chat-completions requests to a reasoning model the catalog records: OpenAI
/// documents `max_tokens` as deprecated and incompatible with its reasoning models, and
/// `max_completion_tokens` as its replacement, so the output allowance moves to that field.
/// Other hosts keep `max_tokens`, which OpenAI-compatible servers expect.
fn apply_openai_reasoning_limit(body: &mut Value, url: &str, model: &str) {
    if host_of(url).as_deref() != Some("api.openai.com")
        || !catalog::bundled_model("openai", model).is_some_and(|record| {
            record.reasoning && record.thinking == Some(catalog::ThinkingMode::Effort)
        })
    {
        return;
    }
    if let Some(object) = body.as_object_mut()
        && let Some(limit) = object.remove("max_tokens")
    {
        object.insert("max_completion_tokens".into(), limit);
    }
}

#[cfg(test)]
fn request_body(
    model_label: &str,
    req: &Chat,
    _timeout_secs: u64,
    streaming: bool,
) -> Result<Value> {
    wire_body(model_label, req, streaming, None)
}

/// The Chat Completions body. `route` is the dispatched URL and its provider wire rules; without
/// one the OpenAI defaults apply and no route-scoped reasoning is replayed.
fn wire_body(
    model_label: &str,
    req: &Chat,
    streaming: bool,
    route: Option<(&str, policy::ChatWire)>,
) -> Result<Value> {
    ensure!(
        req.temperature.is_finite() && req.temperature >= 0.0,
        "temperature must be finite and non-negative; the server drops the connection otherwise"
    );
    let wire = route.map(|(_, wire)| wire).unwrap_or_default();
    let output_limit = match wire.output_limit {
        profiles::OutputLimit::MaxTokens => "max_tokens",
        profiles::OutputLimit::MaxCompletionTokens => "max_completion_tokens",
    };
    let mut body = json!({
        "model": wire.wire_model_id.apply(model_label),
        "messages": req.messages,
        // Some OpenAI-compatible servers validate even tool-free maintenance requests
        // against a required array field. Never send null or rely on their default.
        "tools": req.tools,
        "temperature": req.temperature,
        (output_limit): req.max_tokens,
        "stream": streaming,
    });
    // Local prompts must keep matching the text that training captures render.
    let remote = route.is_some_and(|(url, _)| !is_local_url(url));
    for tool in body["tools"].as_array_mut().into_iter().flatten() {
        tool_offer::strip_bookkeeping(tool);
        if remote && let Some(parameters) = tool.pointer_mut("/function/parameters") {
            tool_offer::project_remote_parameters(model_label, parameters);
        }
    }
    let replay = route.map(|(url, _)| replay_route(url, model_label));
    for message in body["messages"].as_array_mut().into_iter().flatten() {
        if let Some(route) = &replay {
            replay_reasoning_details(message, route);
        }
        messages::strip_wire_bookkeeping(message);
        if !wire.replay_reasoning_content
            && message["role"] == "assistant"
            && let Some(object) = message.as_object_mut()
        {
            object.remove("reasoning_content");
        }
        if wire.nine_char_tool_ids {
            nine_char_tool_ids(message);
        }
    }
    if streaming && wire.stream_usage {
        body["stream_options"] = json!({ "include_usage": true });
    }
    if let Some(seed) = req.seed {
        body["seed"] = json!(seed);
    }
    Ok(body)
}

/// Attach the replay scope to reasoning details a reply carried.
fn scope_reasoning_details(reply: &mut Reply, url: &str, model: &str) {
    if !reply.reasoning_details.details.is_empty() {
        reply.reasoning_details.route = replay_route(url, model);
    }
}

/// Restore stored `reasoning_details` onto an assistant message sent back to the route that
/// produced them; another route never receives them.
fn replay_reasoning_details(message: &mut Value, route: &str) {
    let stored = &message["dial_reasoning_details"];
    if message["role"] != "assistant" || stored["route"].as_str() != Some(route) {
        return;
    }
    if let Some(details) = stored["details"].as_array().filter(|d| !d.is_empty()) {
        message["reasoning_details"] = Value::Array(details.clone());
    }
}

/// Mistral accepts only tool-call ids of exactly nine ASCII letters and digits. Its own ids
/// already have that form and are kept; any other id maps to a stable digest, so a call and its
/// result still match, on this and every later request.
fn nine_char_tool_id(id: &str) -> String {
    if id.len() == 9 && id.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return id.to_owned();
    }
    dial_core::sha256_hex(id.as_bytes())[..9].to_owned()
}

fn nine_char_tool_ids(message: &mut Value) {
    for call in message["tool_calls"].as_array_mut().into_iter().flatten() {
        if let Some(id) = call["id"].as_str() {
            call["id"] = json!(nine_char_tool_id(id));
        }
    }
    if let Some(id) = message.get("tool_call_id").and_then(Value::as_str) {
        message["tool_call_id"] = json!(nine_char_tool_id(id));
    }
}

pub(super) fn send_with_headers(
    url: &str,
    auth: Option<&str>,
    body: &Value,
    timeout_secs: u64,
    patience: Option<Patience>,
    interrupt: Option<Arc<AtomicBool>>,
    headers: &[(&str, &str)],
) -> Result<ureq::http::Response<ureq::Body>> {
    let mut request = post_with_headers(url, auth, timeout_secs, patience, interrupt, headers)?;
    if !headers
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("content-type"))
    {
        request = request.header("Content-Type", "application/json");
    }
    // ureq's send_json pretty-prints (indented whitespace is billed as prompt tokens); send compact JSON.
    let bytes = serde_json::to_vec(body)?;
    usage::transport_attempt()?;
    wire::record_value(&bytes, body, "http");
    request
        .send(&bytes)
        .map_err(|error| transport_error(error, url, auth))
}

/// Send exactly the bytes a signing transport hashed; never reserialize a signed body.
pub(super) fn send_prepared_with_headers(
    url: &str,
    auth: Option<&str>,
    body: &[u8],
    timeout_secs: u64,
    patience: Option<Patience>,
    interrupt: Option<Arc<AtomicBool>>,
    headers: &[(&str, &str)],
) -> Result<ureq::http::Response<ureq::Body>> {
    let streaming = patience.is_some();
    let agent = agent_for(url, timeout_secs, interrupt, patience);
    send_prepared_request(
        post_on(&agent, url, auth, streaming, headers)?,
        url,
        auth,
        body,
    )
}

/// A non-streaming [`send_prepared_with_headers`] on a caller-owned agent from [`agent_for`]
/// with a per-request whole-call deadline, so a series of requests to one host reuses the
/// agent's pooled connection instead of opening a new one each time.
pub(super) fn send_prepared_on(
    agent: &ureq::Agent,
    url: &str,
    auth: Option<&str>,
    body: &[u8],
    timeout_secs: u64,
    headers: &[(&str, &str)],
) -> Result<ureq::http::Response<ureq::Body>> {
    let request = post_on(agent, url, auth, false, headers)?
        .config()
        .timeout_global((timeout_secs > 0).then(|| Duration::from_secs(timeout_secs)))
        .build();
    send_prepared_request(request, url, auth, body)
}

fn send_prepared_request(
    mut request: ureq::RequestBuilder<ureq::typestate::WithBody>,
    url: &str,
    auth: Option<&str>,
    body: &[u8],
) -> Result<ureq::http::Response<ureq::Body>> {
    if !request
        .headers_ref()
        .is_some_and(|headers| headers.contains_key("content-type"))
    {
        request = request.header("Content-Type", "application/json");
    }
    usage::transport_attempt()?;
    wire::record(body, "http");
    request
        .send(body)
        .map_err(|error| transport_error(error, url, auth))
}

/// The agent [`send_prepared_with_headers`] uses for `url`: the environment proxy only for
/// remote hosts.
pub(super) fn agent_for(
    url: &str,
    timeout_secs: u64,
    interrupt: Option<Arc<AtomicBool>>,
    patience: Option<Patience>,
) -> ureq::Agent {
    let local = is_local_url(url);
    agent_with(timeout_secs, !local, interrupt, patience)
}

fn post_with_headers(
    url: &str,
    auth: Option<&str>,
    timeout_secs: u64,
    patience: Option<Patience>,
    interrupt: Option<Arc<AtomicBool>>,
    headers: &[(&str, &str)],
) -> Result<ureq::RequestBuilder<ureq::typestate::WithBody>> {
    let streaming = patience.is_some();
    let agent = agent_for(url, timeout_secs, interrupt, patience);
    post_on(&agent, url, auth, streaming, headers)
}

fn post_on(
    agent: &ureq::Agent,
    url: &str,
    auth: Option<&str>,
    streaming: bool,
    headers: &[(&str, &str)],
) -> Result<ureq::RequestBuilder<ureq::typestate::WithBody>> {
    if let Some(token) = auth {
        ensure!(
            !token.is_empty() && token.bytes().all(|b| b.is_ascii_graphic()),
            "api key is empty or contains characters that are not allowed in an HTTP header"
        );
    }
    for (name, value) in headers {
        ensure!(
            !name.is_empty()
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
                && value.bytes().all(|b| (b' '..=b'~').contains(&b)),
            "provider request header contains invalid characters"
        );
    }
    let mut request = agent.post(url);
    if streaming
        && !headers
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case("accept"))
    {
        request = request.header("Accept", "text/event-stream");
    }
    if let Some(token) = auth {
        request = request.header("Authorization", format!("Bearer {token}"));
    }
    for (name, value) in headers {
        request = request.header(*name, model_config::private_header_value(value)?);
    }
    Ok(request)
}

fn transport_error(error: ureq::Error, url: &str, auth: Option<&str>) -> anyhow::Error {
    let connection = match &error {
        // No response has arrived at this boundary. A fresh connection may recover
        // macOS EINVAL or a record-integrity alert, but certificate failures and
        // generic InvalidInput/InvalidData remain permanent. Body errors bypass this policy.
        ureq::Error::Io(io) => {
            let bad_record_mac = io
                .get_ref()
                .and_then(|inner| inner.downcast_ref::<rustls::Error>())
                .is_some_and(|tls| {
                    matches!(
                        tls,
                        rustls::Error::AlertReceived(rustls::AlertDescription::BadRecordMac)
                    )
                });
            (cfg!(target_os = "macos") && io.raw_os_error() == Some(libc::EINVAL))
                || bad_record_mac
                || matches!(
                    io.kind(),
                    std::io::ErrorKind::ConnectionRefused
                        | std::io::ErrorKind::ConnectionReset
                        | std::io::ErrorKind::ConnectionAborted
                        | std::io::ErrorKind::NotConnected
                        | std::io::ErrorKind::BrokenPipe
                        | std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::UnexpectedEof
                        // The network itself is down or changing (sleep/wake, Wi-Fi switch, VPN):
                        // a later attempt can succeed.
                        | std::io::ErrorKind::AddrNotAvailable
                        | std::io::ErrorKind::NetworkDown
                        | std::io::ErrorKind::NetworkUnreachable
                        | std::io::ErrorKind::HostUnreachable
                )
                || errors::is_network_outage_text(&io.to_string())
        }
        ureq::Error::ConnectionFailed | ureq::Error::HostNotFound | ureq::Error::Timeout(_) => true,
        _ => false,
    };
    let cause = match &error {
        // ureq names only the phase ("timeout: receive response"), which reads like a client fault.
        ureq::Error::Timeout(ureq::Timeout::RecvResponse) => {
            "no response before the silence limit (the server may be overloaded or the connection was lost)"
                .to_owned()
        }
        // The usual cause is a local server that is not running; say so instead of only the OS text.
        ureq::Error::Io(io) if io.kind() == std::io::ErrorKind::ConnectionRefused => format!(
            "{error} (nothing is listening there: start the model server, or check the endpoint with `dial config get endpoint`)"
        ),
        error => error.to_string(),
    };
    let message = redact(
        &format!("chat request to {} failed: {cause}", display_url(url)),
        auth,
    );
    anyhow::Error::new(TransportError {
        message,
        connection,
    })
}

/// The URL's scheme, host and path only: userinfo, query and fragment are dropped, so the result
/// is safe to show in diagnostics and messages.
pub fn display_url(url: &str) -> String {
    match url.parse::<ureq::http::Uri>() {
        Ok(uri) => match (uri.scheme_str(), uri.authority()) {
            (Some(scheme), Some(authority)) => {
                let host = authority.as_str().rsplit('@').next().unwrap_or_default();
                format!("{scheme}://{host}{}", uri.path().trim_end_matches('/'))
            }
            _ => "<invalid url>".to_string(),
        },
        Err(_) => "<invalid url>".to_string(),
    }
}

fn redact(text: &str, auth: Option<&str>) -> String {
    match auth {
        Some(token) if !token.is_empty() => text.replace(token, "[redacted]"),
        _ => text.to_string(),
    }
}

/// Only explicitly classified incomplete or stalled streams survive as retryable errors.
/// Other post-response failures are redacted and never become transport errors.
fn response_error(error: anyhow::Error, auth: Option<&str>) -> anyhow::Error {
    if error.downcast_ref::<Interrupted>().is_some()
        || error.downcast_ref::<stream::IncompleteStream>().is_some()
        || error.downcast_ref::<stream::StalledStream>().is_some()
        || error.downcast_ref::<responses::TerminalFailure>().is_some()
        || error
            .downcast_ref::<anthropic::IncompleteStream>()
            .is_some()
    {
        error
    } else if let Some(classified) = error.downcast_ref::<errors::Classified>() {
        // The class survives redaction so classification and retry stay unchanged.
        errors::Classified::new(
            classified.class.clone(),
            redact(&format!("{error:#}"), auth),
        )
        .into()
    } else {
        anyhow::anyhow!("{}", redact(&format!("{error:#}"), auth))
    }
}

/// Leave successful bodies untouched for streaming or the caller's own response limit.
fn check_http_status(
    response: &mut ureq::http::Response<ureq::Body>,
    auth: Option<&str>,
    read_context: Option<&'static str>,
) -> Result<()> {
    let status = response.status();
    if status.is_success() {
        return Ok(());
    }
    let hints = retry::server_delay(response.headers());
    let bytes = read_bounded(response.body_mut().as_reader(), ERROR_EXCERPT_BYTES);
    let bytes = match read_context {
        Some(context) => bytes.context(context)?,
        None => bytes?,
    };
    Err(http_error(status.as_u16(), &bytes, auth, hints))
}

/// Native streams prioritize cancellation over a failed read and redact transport details.
fn stream_error_excerpt(
    response: &mut ureq::http::Response<ureq::Body>,
    auth: Option<&str>,
    interrupt: &AtomicBool,
) -> Result<(Bounded, retry::ServerHints)> {
    let hints = retry::server_delay(response.headers());
    let bytes =
        read_bounded(response.body_mut().as_reader(), ERROR_EXCERPT_BYTES).map_err(|error| {
            if interrupt.load(std::sync::atomic::Ordering::SeqCst) {
                Interrupted.into()
            } else {
                response_error(error, auth)
            }
        })?;
    Ok((bytes, hints))
}

fn http_error(
    status: u16,
    body: &Bounded,
    auth: Option<&str>,
    hints: impl Into<retry::ServerHints>,
) -> anyhow::Error {
    let mut hints = hints.into();
    if hints.delay.is_none() {
        hints.delay = retry::body_delay(&body.data);
    }
    let retry_after = hints.delay;
    // Parse the body once; servers wrap the useful sentence in JSON, which reads better than a
    // one-line blob. A truncated body is never trusted for the message or type.
    let parsed = serde_json::from_slice::<serde_json::Value>(&body.data).ok();
    let message = if body.truncated {
        None
    } else {
        parsed.as_ref().and_then(|value| {
            value
                .pointer("/error/message")
                .or_else(|| value.get("error"))
                .or_else(|| value.get("message"))
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|m| !m.is_empty())
                .map(str::to_owned)
        })
    };
    let error_type = if body.truncated {
        None
    } else {
        parsed.as_ref().and_then(|value| {
            value
                .pointer("/error/type")
                .and_then(serde_json::Value::as_str)
                .filter(|kind| {
                    !kind.is_empty()
                        && kind.len() <= 64
                        && kind.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                })
                .map(str::to_owned)
        })
    };
    // Redact the whole text first so truncation can never leave a partial credential behind.
    let mut excerpt = match &message {
        Some(message) => redact(&self::excerpt(message.as_bytes(), false), auth),
        None => redact(&self::excerpt(&body.data, body.truncated), auth),
    };
    if excerpt.len() > DISPLAY_EXCERPT_BYTES {
        excerpt.truncate(excerpt.floor_char_boundary(DISPLAY_EXCERPT_BYTES));
        excerpt.push('…');
    }
    // Some providers (Anthropic 429s) send only "Error"; the error type is then the only signal.
    let generic = message
        .as_deref()
        .is_none_or(|m| m.eq_ignore_ascii_case("error"));
    if let Some(kind) = error_type.as_deref().filter(|_| generic) {
        excerpt = format!("{excerpt} (type: {kind})");
    }
    // LM Studio loads models on first use and refuses when it cannot (memory guardrail, unsupported
    // architecture); say what to do rather than leaving only its message.
    if status == 400
        && message
            .as_deref()
            .is_some_and(|m| m.contains("Failed to load model"))
    {
        excerpt.push_str(" — the server could not load this model. Load it in LM Studio first (a smaller context length helps), or pick another model.");
    }
    if matches!(status, 401 | 403) {
        excerpt.push_str(
            " — check this provider's API key/environment variable or sign in through /providers.",
        );
    } else if matches!(status, 400 | 404 | 422)
        && message.as_deref().is_some_and(|m| {
            m.to_ascii_lowercase()
                .contains("system message must be at the beginning")
        })
    {
        excerpt.push_str(" — the model's chat template rejected the message layout, not the model selection; it requires a single system message at the beginning.");
    } else if status == 404 {
        excerpt.push_str(" — refresh /models and select an available model; check the provider endpoint in /providers.");
    }
    if message
        .as_deref()
        .is_some_and(|m| errors::LLAMA_NO_JINJA.is_match(m))
    {
        excerpt.push_str(" — this llama-server has Jinja chat templates disabled, so it cannot accept tool calls; restart it with --jinja.");
    }
    if status == 400
        && message.as_deref().is_some_and(|message| {
            message.contains("Failed to initialize samplers")
                && message.contains("failed to parse grammar")
        })
    {
        excerpt.push_str(" — the backend rejected its generation grammar before inference; this is a server/schema compatibility fault, not a failed tool execution. If this endpoint is Docker Model Runner, use the docker-model-runner provider for its wire-schema compatibility policy. If that provider is already selected, inspect the server build and rejected tool schema. Do not retry an unchanged request or disable runtime argument validation.");
    }
    // Validation errors often list every allowed content type, including "image". Only an
    // explicit capability rejection justifies suggesting another model, not malformed history,
    // oversized images, or unsupported image encodings.
    if status == 400
        && message.as_deref().is_some_and(|message| {
            let lower = message.to_ascii_lowercase();
            [
                "does not support image input",
                "does not support images",
                "model does not support image",
                "model doesn't support image",
                "image input is not supported",
                "image inputs are not supported",
                "image input not supported",
                "image inputs not supported",
                "unsupported image input",
                "images are not supported by this model",
                "image_url is only supported by certain models",
                "image_url is not supported by this model",
                "does not support vision",
                "vision is not supported",
                "not a vision model",
            ]
            .iter()
            .any(|reason| lower.contains(reason))
        })
    {
        excerpt.push_str(" — this model rejected image input; select a vision-capable model or remove the image attachment.");
    }
    if status == 400
        && error_type.as_deref() == Some("invalid_request_error")
        && message.as_deref().is_some_and(|m| {
            let trimmed = m.trim();
            trimmed.eq_ignore_ascii_case("error") || trimmed.to_ascii_lowercase().contains("oauth")
        })
    {
        excerpt.push_str(" — the provider returned an opaque 400 invalid_request_error; check provider authentication in /providers (re-authenticate if using OAuth/subscription) or try a fresh request/model.");
    }
    // Classify from the whole (possibly truncated) body, including error codes the excerpt drops,
    // before any custom-header redaction can withhold it.
    let code = parsed
        .as_ref()
        .and_then(|value| {
            value
                .pointer("/error/code")
                .or_else(|| value.pointer("/error/status"))
                .or_else(|| value.get("code"))
                .map(|code| {
                    code.as_str()
                        .map_or_else(|| code.to_string(), str::to_owned)
                })
        })
        .unwrap_or_default();
    let class_text = format!(
        "{} {} {code} {}",
        message.as_deref().unwrap_or_default(),
        error_type.as_deref().unwrap_or_default(),
        String::from_utf8_lossy(&body.data)
    );
    let class = errors::classify_http(status, &class_text, retry_after, hints.reset_at);
    // Gateways nest the upstream error as escaped JSON; unescape its quotes so names match.
    let schema_rejection =
        schema_fit::rejection(status, &redact(&class_text.replace('\\', ""), auth));
    anyhow::Error::new(HttpError {
        status,
        excerpt,
        retry_after,
        class,
        retry_refused: hints.should_retry == Some(false),
        invalid_encrypted_content: status == 400 && code == "invalid_encrypted_content",
        schema_rejection,
    })
}

struct Bounded {
    data: Vec<u8>,
    truncated: bool,
}

/// Read at most `limit` bytes and report whether more were available.
fn read_bounded(reader: impl Read, limit: usize) -> Result<Bounded> {
    let mut data = Vec::new();
    reader.take(limit as u64 + 1).read_to_end(&mut data)?;
    let truncated = data.len() > limit;
    data.truncate(limit);
    Ok(Bounded { data, truncated })
}

/// `reader` read whole when it holds at most `limit` bytes; `None` when longer or unreadable.
fn read_within(reader: impl Read, limit: u64) -> Option<Vec<u8>> {
    let bounded = read_bounded(reader, usize::try_from(limit).ok()?).ok()?;
    (!bounded.truncated).then_some(bounded.data)
}

/// Parse the JSON file at `path` when it holds at most `limit` bytes; `None` when it is missing,
/// longer than `limit`, unreadable or not JSON.
pub(crate) fn read_json_within(path: &std::path::Path, limit: u64) -> Option<serde_json::Value> {
    serde_json::from_slice(&read_within(std::fs::File::open(path).ok()?, limit)?).ok()
}

fn excerpt(bytes: &[u8], truncated: bool) -> String {
    let text = String::from_utf8_lossy(bytes);
    let flattened: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let flattened = flattened.trim();
    if flattened.is_empty() {
        return "<empty body>".to_string();
    }
    if truncated {
        format!("{flattened}…")
    } else {
        flattened.to_string()
    }
}

/// Parse an OpenAI chat completion body into a [`Reply`].
pub fn parse_reply(body: &[u8]) -> Result<Reply> {
    let root: Value = serde_json::from_slice(body).context("chat response is not valid JSON")?;
    let choice = root
        .pointer("/choices/0")
        .context("chat response has no choices")?;
    let message = choice
        .get("message")
        .context("chat response choice has no message")?;
    let mut text = match message.get("content") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(parts)) => parts
            .iter()
            .filter_map(|part| part.get("text").and_then(Value::as_str))
            .collect(),
        Some(_) => bail!("chat response message content is not a string or text parts"),
    };
    let refusal = message["refusal"].as_str().filter(|s| !s.is_empty());
    if let Some(refusal) = refusal {
        text.push_str(refusal);
    }
    let finish_reason =
        stream::chat_finish_reason(choice["finish_reason"].as_str(), refusal.is_some())?;
    let tool_calls = match message.get("tool_calls") {
        _ if matches!(finish_reason.as_str(), "refusal" | "content_filter") => Vec::new(),
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(calls)) => parse_tool_calls(calls)?,
        Some(_) => bail!("chat response tool_calls is not an array"),
    };
    Ok(Reply {
        text,
        tool_calls,
        finish_reason,
        prompt_tokens: root.pointer("/usage/prompt_tokens").and_then(Value::as_u64),
        completion_tokens: root
            .pointer("/usage/completion_tokens")
            .and_then(Value::as_u64),
        reasoning: message
            .get("reasoning_content")
            .and_then(Value::as_str)
            .or_else(|| message.get("reasoning").and_then(Value::as_str))
            .unwrap_or_default()
            .to_owned(),
        reasoning_tokens: root
            .pointer("/usage/completion_tokens_details/reasoning_tokens")
            .and_then(Value::as_u64),
        cached_prompt_tokens: root.get("usage").and_then(stream::cached_prompt_tokens),
        reasoning_details: ReasoningDetails {
            details: stream::merged_reasoning_details(message),
            ..Default::default()
        },
        ..Default::default()
    })
}

fn parse_tool_calls(calls: &[Value]) -> Result<Vec<ToolCall>> {
    let mut seen: HashSet<String> = HashSet::new();
    let server_ids: HashSet<&str> = calls
        .iter()
        .filter_map(|call| call.get("id").and_then(Value::as_str))
        .filter(|id| !id.is_empty())
        .collect();
    let mut parsed = Vec::with_capacity(calls.len());
    for (index, call) in calls.iter().enumerate() {
        ensure!(
            call.is_object(),
            "chat response tool call {index} is not an object"
        );
        // Synthesized ids are positional so they are stable for a given reply;
        // a repeated server id would make tool results ambiguous.
        let id = match call.get("id").and_then(Value::as_str) {
            Some(id) if !id.is_empty() && !seen.contains(id) => id.to_string(),
            _ => {
                let mut fallback = format!("call_{index}");
                let mut suffix = 0usize;
                while seen.contains(&fallback) || server_ids.contains(fallback.as_str()) {
                    suffix += 1;
                    fallback = format!("call_{index}_{suffix}");
                }
                fallback
            }
        };
        ensure!(
            seen.insert(id.clone()),
            "chat response tool call ids collide ({id})"
        );
        let function = call.get("function");
        let name = function
            .and_then(|f| f.get("name"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let (arguments, malformed_arguments) =
            normalize_arguments(function.and_then(|f| f.get("arguments")));
        parsed.push(ToolCall {
            id,
            name,
            arguments,
            malformed_arguments,
        });
    }
    Ok(parsed)
}

/// The assistant turn to append to the history before the tool results.
/// `mlx_lm.server` re-parses `arguments` with `json.loads`, so it must always
/// be a JSON string; malformed calls are replayed as `{}`.
pub fn assistant_message(reply: &Reply) -> Value {
    let mut message = json!({ "role": "assistant" });
    message["content"] = if reply.text.is_empty() && !reply.tool_calls.is_empty() {
        Value::Null
    } else {
        Value::String(reply.text.clone())
    };
    if !reply.provider_content.is_empty() {
        let mut content = reply.provider_content.clone();
        for block in &mut content {
            if block["type"] == "tool_use" && !block["input"].is_object() {
                block["input"] = json!({});
            }
        }
        message["dial_provider_content"] = json!(content);
        if let Some(origin) = &reply.provider_origin {
            message["dial_provider_origin"] = json!(origin);
        }
    }
    if !reply.reasoning.is_empty() && reply.provider_content.is_empty() {
        message["reasoning_content"] = json!(reply.reasoning);
    }
    if !reply.reasoning_details.details.is_empty() {
        message["dial_reasoning_details"] = json!({
            "route": reply.reasoning_details.route,
            "details": reply.reasoning_details.details,
        });
    }
    if !reply.tool_calls.is_empty() {
        message["tool_calls"] = reply
            .tool_calls
            .iter()
            .map(|call| {
                let arguments = if call.malformed_arguments {
                    "{}".to_string()
                } else {
                    call.arguments.to_string()
                };
                json!({
                    "id": call.id,
                    "type": "function",
                    "function": { "name": call.name, "arguments": arguments },
                })
            })
            .collect();
    }
    if !reply.provider_tools.is_empty() {
        message["dial_provider_tools"] = Value::Array(
            reply
                .provider_tools
                .iter()
                .map(ProviderTool::record)
                .collect(),
        );
    }
    message
}

pub fn tool_message(id: &str, content: &str) -> Value {
    json!({ "role": "tool", "tool_call_id": id, "content": content })
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod net_tests;
