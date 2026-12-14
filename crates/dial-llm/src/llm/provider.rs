//! Where completions come from: a local `mlx_lm.server`, an OpenAI-compatible
//! endpoint, or Anthropic's Messages API.
//!
//! Endpoint rules (see [`endpoint_url`]):
//! * `base_url` must be `http` or `https`, with no userinfo, query or fragment
//!   (credentials belong in `api_key`; they would otherwise leak into logs).
//! * Plain `http` is accepted only for local hosts (loopback, private ranges,
//!   `localhost`, `.local`) unless the backend was built
//!   [`with_allow_insecure`](Backend::with_allow_insecure): a bearer token must
//!   not cross the internet in clear text.
//! * The request goes to `{base_url}/chat/completions`; a bare
//!   `scheme://host[:port]` gets `/v1` inserted first, so `https://api.openai.com/v1`
//!   and `http://localhost:11434` both work.
//!
//! Neither prompts nor the API key appear in any error produced here.

pub(super) mod compaction;
mod recovery;
mod spec;
use super::model_config::ApiProtocol;
use super::server::{self, ModelServer};
use super::{self as llm, Chat, Reply, SERVER_MODEL};
use anyhow::{Context, Result, bail, ensure};
pub use compaction::{NativeCompactionFailure, NativeCompactionReply, NativeCompactionRequest};
use spec::Wire;
pub use spec::{
    ProviderKind, UNCONFIGURED_MODEL, UNCONFIGURED_PROVIDER, anthropic_url, context_window_hint,
    endpoint_url, unconfigured_message, validate,
};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

pub use super::retry::RetryControl;

/// The automatic retry interval. Test builds use a short one: a test whose request fails
/// unexpectedly then reports its error within seconds instead of sleeping through up to ten
/// five-minute waits, which looks like a hung suite. Tests of the interval itself set
/// `Backend::retry_backoff` explicitly.
#[cfg(not(any(test, feature = "test-support")))]
const RETRY_BACKOFF: Duration = Duration::from_secs(300);
#[cfg(any(test, feature = "test-support"))]
const RETRY_BACKOFF: Duration = Duration::from_millis(20);
/// Shown once per conversation when llama.cpp's `/props` `chat_template_caps` say the model's chat
/// template cannot render tools natively; llama.cpp's own log warns its fallback may do badly.
const LLAMA_TOOL_TEMPLATE_NOTICE: &str = "llama-server reports this model's chat template has no native tool support (/props chat_template_caps), so tool calls may be unreliable. Restart it with --jinja --chat-template-file <a tool-use template for this model>; see llama.cpp docs/function-calling.md. If the checkpoint emits a supported text format, you can instead select its Tool call format in model settings.";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum AdapterPhase {
    #[default]
    Idle,
    Loading,
    Loaded,
    Used,
    Failed,
}

#[derive(Clone, Debug, Default)]
pub struct AdapterRuntime {
    pub adapter: Option<PathBuf>,
    pub phase: AdapterPhase,
}

pub type AdapterMonitor = Arc<parking_lot::Mutex<AdapterRuntime>>;

/// The inputs `catalog::resolve_credential` needs to read an endpoint's key again at each dispatch.
struct CredentialSource {
    user_dir: PathBuf,
    base_url: String,
    api_key_env: Option<String>,
}

impl CredentialSource {
    /// The key `resolve_credential` gives for this endpoint right now.
    fn resolve(&self) -> Result<Option<String>> {
        self.resolve_with(self.api_key_env.as_deref())
    }

    /// Whether `variable` currently yields a key for this endpoint.
    fn has_key(&self, variable: &str) -> bool {
        llm::key_pool::env_present(variable)
            && matches!(self.resolve_with(Some(variable)), Ok(Some(_)))
    }

    /// The key `resolve_credential` gives for this endpoint when read through `variable`.
    fn resolve_with(&self, variable: Option<&str>) -> Result<Option<String>> {
        llm::catalog::resolve_credential(&self.user_dir, &self.base_url, variable)
    }
}

/// One-shot controls retained by a logical request's caller across rejected inference attempts.
/// Does not capture credentials, cancellation, usage or provider response/transport state.
pub struct RequestControls {
    profile: Option<llm::profiles::ModelProfile>,
    local_hints: Option<llm::local_hints::LocalHints>,
    failover: Option<crate::config::types::FallbackOn>,
}

pub struct Backend {
    #[cfg(any(test, feature = "test-support"))]
    pub chatgpt_url: Option<String>,
    /// The ChatGPT token endpoint for a renewal after a refusal. Test builds renew only when this is
    /// set, so no test contacts the real one.
    #[cfg(any(test, feature = "test-support"))]
    pub chatgpt_token_url: Option<String>,
    kind: ProviderKind,
    python: PathBuf,
    startup_timeout_secs: u64,
    allow_insecure: bool,
    pub retry_backoff: Duration,
    retry_control: RetryControl,
    remote_idle_timeout_secs: u64,
    server: Option<ModelServer>,
    adapter_monitor: AdapterMonitor,
    metadata: llm::catalog::ModelMetadata,
    profile: Option<llm::profiles::ModelProfile>,
    next_profile: Option<llm::profiles::ModelProfile>,
    protocol: Option<ApiProtocol>,
    headers: llm::model_config::RequestHeaders,
    /// A fallback model is ready for the next request; see [`Backend::next_request_failover`].
    next_failover: Option<crate::config::types::FallbackOn>,
    steering_config: Option<crate::config::types::Config>,
    local_engine: llm::local_runtime::LocalEngine,
    /// Explicit retry limits for a bounded caller (diagnostics); kept by [`Backend::without_steering`].
    retry_override: Option<crate::config::types::RetryConfig>,
    steering_runtime: serde_json::Value,
    usage_scope: Option<llm::usage::Scope>,
    account_id: Option<String>,
    prompt_cache_key: Option<String>,
    session_identity_error: Option<String>,
    /// Provider OAuth grant resolved (and refreshed) before every endpoint attempt.
    oauth: Option<llm::oauth::Binding>,
    /// Where a key-authenticated endpoint reads its key at each dispatch; `None` for other routes.
    credential: Option<CredentialSource>,
    /// Several API keys for the same endpoint; the active one replaces `credential`'s variable.
    key_pool: Option<llm::key_pool::KeyPool>,
    /// Stable conversation identity for provider proxy attribution and live steering.
    session_id: Option<String>,
    /// Project root for providers that run a local agent in the workspace (`agy`).
    workspace: Option<PathBuf>,
    agy_approval: Option<crate::config::types::LiveApproval>,
    /// A generated transport correlation ID is not a persistent conversation binding.
    /// Set only when an owner supplies a session ID or binds session state.
    session_bound: bool,
    codex_websocket: bool,
    image_notices: llm::images::NoticeTracker,
    /// The llama.cpp tool-template notice was shown in this conversation.
    tool_template_noticed: bool,
    wire: llm::wire::Shared,
    /// Provider-bound secret masking (`[secrets]`); `None` when off.
    secrets: Option<Arc<llm::secrets::Masker>>,
    /// Test-only idle limit for this backend's model calls, carried to the worker thread that runs them.
    #[cfg(any(test, feature = "test-support"))]
    idle_limit: Option<Duration>,
    /// Persistent local hints for every request (`set_local_hints`).
    local_hints: llm::local_hints::LocalHints,
    /// Hints for the next request only (`next_local_hints`), consumed at the request boundary.
    next_local_hints: Option<llm::local_hints::LocalHints>,
    next_model_loading: bool,
    /// Merged hints the previous request used; the base of a loop-penalty retry.
    last_local_hints: llm::local_hints::LocalHints,
    /// Penalty hints for loop recovery (`set_loop_penalty`); `None` disables retries.
    loop_penalty: Option<llm::local_hints::LocalHints>,
    loop_penalty_retries: u32,
}

/// The conversation state a backend binds to. The storage layer's `Session` implements it, so the
/// provider never depends on session persistence.
pub trait BoundSession {
    fn id(&self) -> &str;
    fn messages(&self) -> Vec<serde_json::Value>;
    fn control_state(&self) -> serde_json::Value;
    fn set_control_state(&mut self, state: serde_json::Value) -> Result<()>;
}

impl Backend {
    pub fn wire_observation(&self) -> Option<llm::wire::Observation> {
        self.wire.lock().latest()
    }

    /// Inspect the selected authentication route without dispatching a request.
    #[cfg(any(test, feature = "test-support"))]
    pub fn test_provider_kind(&self) -> &ProviderKind {
        &self.kind
    }

    /// Inspect the wire protocol requests will use, without dispatching one.
    #[cfg(any(test, feature = "test-support"))]
    pub fn test_protocol(&self) -> Option<ApiProtocol> {
        self.protocol
    }

    /// Control only the pending retry wait for this backend, never an active inference call.
    pub fn retry_control(&self) -> RetryControl {
        self.retry_control.clone()
    }

    pub fn new(kind: ProviderKind, python: PathBuf, startup_timeout_secs: u64) -> Self {
        let account = match &kind {
            ProviderKind::ChatGpt { user_dir, .. } => {
                Some(llm::chatgpt::resolve_account(user_dir, None))
            }
            _ => None,
        };
        let account_id = account.as_ref().and_then(|a| a.as_ref().ok()).cloned();
        let session_identity_error = account.and_then(|a| a.err()).map(|e| format!("{e:#}"));
        Backend {
            #[cfg(any(test, feature = "test-support"))]
            chatgpt_url: None,
            #[cfg(any(test, feature = "test-support"))]
            chatgpt_token_url: None,
            kind,
            python,
            startup_timeout_secs,
            allow_insecure: false,
            retry_backoff: RETRY_BACKOFF,
            retry_control: RetryControl::default(),
            remote_idle_timeout_secs: crate::config::types::DEFAULT_REMOTE_IDLE_TIMEOUT_SECS,
            server: None,
            adapter_monitor: Default::default(),
            metadata: Default::default(),
            profile: None,
            protocol: None,
            headers: Vec::new(),
            next_profile: None,
            local_hints: Default::default(),
            next_local_hints: None,
            next_model_loading: false,
            last_local_hints: Default::default(),
            loop_penalty: None,
            loop_penalty_retries: 0,
            next_failover: None,
            steering_config: None,
            local_engine: Default::default(),
            retry_override: None,
            steering_runtime: serde_json::json!({"state":"disabled","uses":0}),
            usage_scope: None,
            account_id,
            session_id: llm::factory_droid::new_request_id().ok(),
            workspace: None,
            agy_approval: None,
            session_bound: false,
            prompt_cache_key: None,
            session_identity_error,
            oauth: None,
            credential: None,
            key_pool: None,
            codex_websocket: false,
            image_notices: Default::default(),
            tool_template_noticed: false,
            wire: Default::default(),
            secrets: None,
            #[cfg(any(test, feature = "test-support"))]
            idle_limit: None,
        }
    }

    pub fn session_id(&self) -> Option<&str> {
        self.session_id.as_deref()
    }

    /// Give an eligible primary `agy` request the live policy for native Auto mode.
    pub fn set_agy_approval(&mut self, approval: Option<crate::config::types::LiveApproval>) {
        self.agy_approval = approval;
    }
    pub fn with_codex_websocket(mut self, enabled: bool) -> Self {
        self.codex_websocket = enabled;
        self
    }
    /// Session key of a Codex WebSocket response that may accept live steering; `None` means
    /// steering must be journaled and replayed locally. Matches the key `exchange` registers.
    pub fn live_steering_key(&self) -> Option<String> {
        self.codex_websocket.then(|| {
            self.session_id
                .clone()
                .unwrap_or_else(|| "codex-default".into())
        })
    }
    pub fn account_id(&self) -> Option<&str> {
        self.account_id.as_deref()
    }

    pub fn chatgpt_account_binding(&self) -> Option<(&Path, &str)> {
        match &self.kind {
            ProviderKind::ChatGpt { user_dir, .. } => Some((user_dir, self.account_id()?)),
            _ => None,
        }
    }
    pub fn require_session_identity(&self) -> Result<()> {
        if let Some(error) = &self.session_identity_error {
            bail!("{error}");
        }
        Ok(())
    }

    pub fn with_account(mut self, account_id: String) -> Self {
        self.account_id = Some(account_id);
        self.session_identity_error = None;
        self
    }
    /// Bind proxy attribution to an owning conversation. Replacements and fallback backends
    /// must copy this identifier rather than generate a new one.
    pub fn with_session_id(mut self, session_id: impl Into<String>) -> Self {
        let session_id = session_id.into();
        if self.session_id.as_deref() != Some(&session_id) {
            self.image_notices = Default::default();
            self.tool_template_noticed = false;
            self.wire = Default::default();
        }
        self.session_id = Some(session_id);
        self.session_bound = true;
        self
    }

    fn cache_namespace_key(
        &self,
        namespace: &str,
        config: &crate::config::types::Config,
    ) -> Result<String> {
        use sha2::{Digest, Sha256};
        let selection = config.selection();
        let scope = serde_json::json!([
            "dial-cache-v1",
            namespace,
            selection.provider,
            selection.base_url,
            selection
                .protocol
                .unwrap_or_else(|| ApiProtocol::builtin(&selection.provider)),
            self.account_id,
            config.request_headers()
        ]);
        Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(&scope)?)))
    }

    pub fn with_cache_namespace(
        mut self,
        namespace: &str,
        config: &crate::config::types::Config,
    ) -> Result<Self> {
        self.prompt_cache_key = Some(self.cache_namespace_key(namespace, config)?);
        Ok(self)
    }

    /// Borrow a private request namespace without rebinding persistent session identity.
    pub fn swap_cache_namespace(
        &mut self,
        namespace: &str,
        config: &crate::config::types::Config,
    ) -> Result<Option<String>> {
        let key = self.cache_namespace_key(namespace, config)?;
        Ok(self.prompt_cache_key.replace(key))
    }

    pub fn restore_cache_namespace(&mut self, previous: Option<String>) {
        self.prompt_cache_key = previous;
    }
    /// Session state stores public identity and a one-way namespace hash, never auth contents.
    pub fn bind_session(
        &mut self,
        config: &crate::config::types::Config,
        session: &mut impl BoundSession,
    ) -> Result<()> {
        let mut state = session.control_state();
        self.bind_session_control(config, session, &mut state)?;
        session.set_control_state(state)
    }

    /// Stage provider identity alongside other session changes before journaling them together.
    pub fn bind_session_control(
        &mut self,
        config: &crate::config::types::Config,
        session: &impl BoundSession,
        state: &mut serde_json::Value,
    ) -> Result<()> {
        if self.session_id.as_deref() != Some(session.id()) {
            self.image_notices = Default::default();
            self.tool_template_noticed = false;
            self.wire = Default::default();
        }
        self.session_id = Some(session.id().to_owned());
        self.session_bound = true;
        use sha2::{Digest, Sha256};
        if !state.is_object() {
            *state = serde_json::json!({});
        }
        let previous = &state["provider_identity"];
        let mut selection = config.selection();
        if let ProviderKind::ChatGpt { user_dir, .. } = &self.kind {
            let remembered = previous["selection"]["account_id"].as_str();
            let requested = remembered
                .or(selection.account_id.as_deref())
                .or(self.account_id.as_deref());
            let id = llm::chatgpt::resolve_account(user_dir, requested)?;
            ensure!(
                config
                    .chatgpt_allowed_accounts
                    .as_ref()
                    .is_none_or(|ids| ids.contains(&id)),
                "ChatGPT account is restricted by private global policy"
            );
            if let Some(old) = remembered {
                ensure!(
                    old == id
                        || !session.messages().iter().any(|m| m["dial_provider_content"]
                            .as_array()
                            .is_some_and(|items| items
                                .iter()
                                .any(|i| i["type"] == "dial_response_item"))),
                    "ChatGPT account changed with native replay history; start a clean chat"
                );
            }
            self.account_id = Some(id.clone());
            selection.account_id = Some(id);
            if config.active_model_profile().is_none() {
                self.profile = llm::chatgpt::scoped_model_profile(
                    user_dir,
                    self.account_id.as_deref(),
                    &selection.model,
                )?;
            }
            self.metadata = llm::catalog::ModelMetadata {
                vision: self.profile.as_ref().and_then(|p| p.capabilities.vision),
                ..Default::default()
            };
        }
        let history_generation = state["provider_identity"]["history_generation"]
            .as_u64()
            .unwrap_or(0);
        let scope = serde_json::json!([
            "dial-cache-v1",
            session.id(),
            &selection.provider,
            &selection.base_url,
            selection
                .protocol
                .unwrap_or_else(|| ApiProtocol::builtin(&selection.provider)),
            &selection.account_id,
            config.request_headers(),
            history_generation
        ]);
        let key = format!("{:x}", Sha256::digest(serde_json::to_vec(&scope)?));
        self.prompt_cache_key = Some(key.clone());
        let role_accounts = state["provider_identity"]["role_accounts"].clone();
        state["provider_identity"] = serde_json::json!({"selection":selection,"cache_key":key,
            "role_accounts":role_accounts,"history_generation":history_generation});
        self.session_identity_error = None;
        Ok(())
    }

    pub fn remember_session_error(&mut self, error: anyhow::Error) {
        self.session_identity_error = Some(format!("{error:#}"));
    }
    pub fn set_usage_scope(
        &mut self,
        scope: Option<llm::usage::Scope>,
    ) -> Option<llm::usage::Scope> {
        let protocol = match &self.kind {
            ProviderKind::ChatGpt { .. } => "chatgpt",
            ProviderKind::Local { .. } => "mlx",
            ProviderKind::Apple => llm::apple::PROVIDER,
            ProviderKind::Unconfigured { .. } => UNCONFIGURED_PROVIDER,
            ProviderKind::Endpoint { .. } => "openai-compatible",
            ProviderKind::AnthropicEndpoint { .. } | ProviderKind::AnthropicSubscription { .. } => {
                "anthropic"
            }
        };
        let protocol = if matches!(
            self.kind,
            ProviderKind::Endpoint { .. } | ProviderKind::AnthropicEndpoint { .. }
        ) {
            self.protocol.map(ApiProtocol::as_str).unwrap_or(protocol)
        } else {
            protocol
        };
        let model = match &self.kind {
            ProviderKind::Local { model_dir } => Path::new(model_dir)
                .file_name()
                .and_then(|v| v.to_str())
                .unwrap_or(SERVER_MODEL),
            _ => self.model_label(),
        };
        let label = format!("{protocol}/{model}");
        std::mem::replace(&mut self.usage_scope, scope.map(|s| s.for_model(label)))
    }
    /// Snapshot the observed counters owned by this backend's current usage scope.
    pub fn usage_scope_snapshot(&self) -> llm::usage::Groups {
        self.usage_scope
            .as_ref()
            .map(llm::usage::Scope::snapshot)
            .map(|(total, _)| total)
            .unwrap_or_default()
    }

    pub fn record_discarded_response(&self) -> Result<()> {
        if let Some(scope) = &self.usage_scope {
            scope.record_discarded_response()?;
        }
        Ok(())
    }

    pub fn with_protocol(mut self, protocol: Option<ApiProtocol>) -> Self {
        self.protocol = protocol;
        self
    }
    /// The project root a local agent provider (`agy`) runs in.
    pub fn with_workspace(mut self, root: PathBuf) -> Self {
        self.workspace = (!root.as_os_str().is_empty()).then_some(root);
        self
    }

    /// Authenticate an endpoint route with a stored provider OAuth grant instead of its API key.
    pub fn with_oauth(mut self, binding: Option<llm::oauth::Binding>) -> Self {
        if matches!(
            self.kind,
            ProviderKind::Endpoint { .. } | ProviderKind::AnthropicEndpoint { .. }
        ) {
            self.oauth = binding;
        }
        self
    }

    /// Read a key-authenticated endpoint's key at every dispatch instead of the copy made when the
    /// backend was built, so a saved, replaced or removed key applies to the next request. OAuth
    /// routes and other provider kinds keep their own credentials.
    pub fn with_credential_source(
        mut self,
        user_dir: &Path,
        base_url: &str,
        api_key_env: Option<&str>,
    ) -> Self {
        if matches!(
            self.kind,
            ProviderKind::Endpoint { .. } | ProviderKind::AnthropicEndpoint { .. }
        ) && self.oauth.is_none()
        {
            self.credential = Some(CredentialSource {
                user_dir: user_dir.to_path_buf(),
                base_url: base_url.to_owned(),
                api_key_env: api_key_env.map(str::to_owned),
            });
        }
        self
    }

    /// Let this endpoint use several API keys: `envs` name the variables, in preference order. A
    /// key that is throttled or out of quota is skipped until its cooldown ends. Needs a
    /// credential source (the pool replaces which variable it reads); without one it does nothing.
    pub fn with_key_pool(mut self, envs: impl IntoIterator<Item = String>) -> Self {
        if self.credential.is_some() {
            self.key_pool = llm::key_pool::KeyPool::new(envs);
        }
        self
    }

    /// Leave an active pool key that another request in this process already blocked.
    fn settle_key_pool(&mut self) {
        if let (Some(pool), Some(source)) = (self.key_pool.as_mut(), self.credential.as_ref()) {
            pool.settle(
                llm::key_pool::process_blocks(),
                &source.base_url,
                Instant::now(),
                |variable| source.has_key(variable),
            );
        }
    }

    /// The API key an endpoint request sends at this dispatch: re-read through the credential source
    /// when the backend has one, otherwise the key it was built with.
    pub(super) fn endpoint_api_key(&self) -> Result<Option<String>> {
        if let Some(source) = &self.credential {
            return match &self.key_pool {
                Some(pool) => source.resolve_with(Some(pool.active())),
                None => source.resolve(),
            };
        }
        Ok(match &self.kind {
            ProviderKind::Endpoint { api_key, .. }
            | ProviderKind::AnthropicEndpoint { api_key, .. } => api_key.clone(),
            _ => None,
        })
    }

    pub fn with_headers(mut self, headers: llm::model_config::RequestHeaders) -> Result<Self> {
        llm::model_config::validate_headers(&headers)?;
        ensure!(
            headers.is_empty()
                || matches!(
                    self.kind,
                    ProviderKind::Endpoint { .. } | ProviderKind::AnthropicEndpoint { .. }
                ),
            "subscription and Dial-owned local providers do not permit custom request headers"
        );
        self.headers = headers;
        Ok(self)
    }

    /// Permit plain `http` to non-local endpoint hosts.
    pub fn with_allow_insecure(mut self, allow: bool) -> Self {
        self.allow_insecure = allow;
        self
    }

    /// Mask secrets in every request sent to a hosted model and restore them in its reply
    /// (`[secrets]`). Dial-launched local models and the on-device model never leave the machine
    /// and receive the real text. Fails if the install key cannot be read or created.
    pub fn with_secrets(
        mut self,
        config: &crate::config::secrets::Config,
        user_dir: &Path,
    ) -> Result<Self> {
        self.secrets = if matches!(
            self.kind,
            ProviderKind::Local { .. } | ProviderKind::Apple | ProviderKind::Unconfigured { .. }
        ) {
            None
        } else {
            llm::secrets::Masker::from_config(config, user_dir)?.map(Arc::new)
        };
        Ok(self)
    }

    pub fn with_remote_idle_timeout(mut self, seconds: u64) -> Self {
        self.remote_idle_timeout_secs = seconds;
        self
    }

    /// Test-only: bound this backend's streamed silence after progress without touching other threads.
    #[cfg(any(test, feature = "test-support"))]
    pub fn with_test_idle_limit(mut self, limit: Duration) -> Self {
        self.idle_limit = Some(limit);
        self
    }

    /// The transport's stall limit for one request: remote routes are bounded by the remote idle
    /// timeout as well as the worker timeout, local routes only by the worker timeout. `0` is
    /// unlimited.
    pub fn response_timeout(&self, worker_timeout_secs: u64) -> u64 {
        let remote = match &self.kind {
            ProviderKind::ChatGpt { .. } | ProviderKind::AnthropicSubscription { .. } => true,
            ProviderKind::Local { .. }
            | ProviderKind::Apple
            | ProviderKind::Unconfigured { .. } => false,
            ProviderKind::Endpoint { base_url, .. }
            | ProviderKind::AnthropicEndpoint { base_url, .. } => {
                !llm::host_of(base_url).is_some_and(|host| llm::is_local_host(&host))
            }
        };
        if remote {
            match (worker_timeout_secs, self.remote_idle_timeout_secs) {
                (0, remote) => remote,
                (worker, 0) => worker,
                (worker, remote) => worker.min(remote),
            }
        } else {
            worker_timeout_secs
        }
    }

    pub fn with_local_engine(mut self, engine: llm::local_runtime::LocalEngine) -> Self {
        self.local_engine = engine;
        self
    }

    pub fn with_steering(mut self, config: &crate::config::types::Config) -> Self {
        if !matches!(self.kind, ProviderKind::Local { .. }) {
            self.steering_runtime = serde_json::json!({"state":"unsupported","reason":"this provider has no Dial-owned activation hook"});
        }
        self.steering_config = Some(config.clone());
        self
    }
    pub fn without_steering(mut self) -> Self {
        self.release();
        self.next_profile = None;
        self.steering_config = None;
        self
    }
    /// Use `retry` for this backend's requests instead of the steering configuration's `[retry]`.
    /// Bounded probes set this so their attempt limit survives [`Backend::without_steering`].
    pub fn with_retry(mut self, retry: crate::config::types::RetryConfig) -> Self {
        self.retry_override = Some(retry);
        self
    }
    pub fn steering_runtime(&self) -> serde_json::Value {
        self.steering_runtime.clone()
    }

    /// Keep the status available, but announce an unchanged bypass only once.
    fn steering_bypass(runtime: &mut serde_json::Value, reason: String) -> Option<String> {
        let state = serde_json::json!({"state":"bypassed","reason":reason,"uses":0});
        let changed = *runtime != state;
        *runtime = state;
        changed.then(|| format!("Steering bypassed: {reason}"))
    }

    pub fn with_metadata(mut self, metadata: llm::catalog::ModelMetadata) -> Self {
        self.metadata = metadata;
        self
    }

    /// Resolve the operator's unlimited output setting to a finite protocol budget.
    /// A profile's explicit output limit remains authoritative.
    pub fn output_budget(&self, requested: u32) -> u32 {
        self.resolved_model(self.profile.as_ref())
            .output_budget(requested)
    }

    /// The model's stated output maximum (profile, live metadata or exact catalog record), or
    /// `None` when no source states one.
    pub fn stated_output_limit(&self) -> Option<u32> {
        self.resolved_model(self.profile.as_ref())
            .stated_max_output_tokens
    }

    fn resolved_model(
        &self,
        profile: Option<&llm::profiles::ModelProfile>,
    ) -> llm::policy::ResolvedModel {
        let provider = profile
            .map(|profile| profile.provider.as_str())
            .unwrap_or_else(|| match &self.kind {
                ProviderKind::Local { .. } => "mlx",
                ProviderKind::Apple => llm::apple::PROVIDER,
                ProviderKind::Unconfigured { .. } => UNCONFIGURED_PROVIDER,
                ProviderKind::ChatGpt { .. } => "chatgpt",
                ProviderKind::AnthropicSubscription { .. }
                | ProviderKind::AnthropicEndpoint { .. } => "anthropic",
                ProviderKind::Endpoint { .. } => "endpoint",
            });
        llm::policy::ResolvedModel::resolve(
            provider,
            self.model_label(),
            profile,
            &self.metadata,
            self.context_capacity(),
        )
    }

    fn context_capacity(&self) -> u32 {
        self.profile
            .as_ref()
            .and_then(|p| p.context_window)
            .or_else(|| self.steering_config.as_ref().map(|c| c.context_window))
            .or_else(|| context_window_hint(&self.kind))
            .filter(|n| *n > 0)
            .unwrap_or(crate::config::types::DEFAULT_CONTEXT_WINDOW)
    }

    /// The window to send as an explicit Ollama `num_ctx` request. Only an operator-configured
    /// context limit counts; the automatic window is for budgeting and never overrides the host.
    fn explicit_context_cap(&self) -> Option<u32> {
        let config = self.steering_config.as_ref()?;
        (config.context_limit.tokens().is_some() || config.local_context_window.tokens().is_some())
            .then_some(config.context_window)
    }
    pub fn model_profile(&self) -> Option<&llm::profiles::ModelProfile> {
        self.profile.as_ref()
    }
    /// Capture pending controls before dispatch when the caller owns request-level recovery.
    pub fn request_controls(&self) -> RequestControls {
        RequestControls {
            profile: self.next_profile.clone(),
            local_hints: self.next_local_hints.clone(),
            failover: self.next_failover,
        }
    }
    /// Re-arm only the controls consumed by a rejected attempt of the same logical request.
    pub fn restore_request_controls(&mut self, controls: &RequestControls) {
        self.next_profile = controls.profile.clone();
        self.next_local_hints = controls.local_hints.clone();
        self.next_failover = controls.failover;
    }

    /// Keep auxiliary requests from inheriting or consuming controls for the main inference.
    pub fn with_isolated_request_controls<T>(&mut self, call: impl FnOnce(&mut Self) -> T) -> T {
        let controls = self.request_controls();
        self.next_profile = None;
        self.next_local_hints = None;
        self.next_failover = None;
        let model_loading = std::mem::take(&mut self.next_model_loading);
        let last_local_hints = std::mem::take(&mut self.last_local_hints);
        let result = call(self);
        self.restore_request_controls(&controls);
        self.next_model_loading = model_loading;
        self.last_local_hints = last_local_hints;
        result
    }

    /// Consumed once at the request boundary; transport retries keep the same profile.
    pub fn next_request_profile(&mut self, profile: Option<llm::profiles::ModelProfile>) {
        self.next_profile = profile;
    }
    /// Temporarily drop reasoning effort / thinking budget for the single next request (used by
    /// `wrap_up_thinking` on cloud routes so the immediate retry acts instead of deliberating
    /// again at `high`/`max`). Never mutates the persistent `self.profile`.
    pub fn lower_next_request_effort(&mut self) -> bool {
        use llm::profiles::{ReasoningApi, ReasoningEffort};
        let Some(mut profile) = self.next_profile.clone().or_else(|| self.profile.clone()) else {
            return false;
        };
        let mut changed = false;
        match profile.capabilities.reasoning {
            ReasoningApi::AnthropicBudget | ReasoningApi::GeminiBudget => {
                let clamped = profile.thinking_budget.map_or(1_024, |b| b.min(1_024));
                if profile.thinking_budget != Some(clamped) {
                    profile.thinking_budget = Some(clamped);
                    changed = true;
                }
            }
            ReasoningApi::OllamaThink => {
                if profile.thinking != Some(false) {
                    profile.thinking = Some(false);
                    changed = true;
                }
            }
            _ => {
                if let Some(budget) = profile.thinking_budget
                    && budget > 1_024
                {
                    profile.thinking_budget = Some(1_024);
                    changed = true;
                }
            }
        }
        if !profile.capabilities.reasoning_efforts.is_empty() {
            let target = [
                ReasoningEffort::Minimal,
                ReasoningEffort::Low,
                ReasoningEffort::None,
            ]
            .into_iter()
            .find(|candidate| profile.capabilities.reasoning_efforts.contains(candidate));
            if let Some(target) = target
                && profile.reasoning_effort != Some(target)
            {
                profile.reasoning_effort = Some(target);
                changed = true;
            }
        } else if profile
            .reasoning_effort
            .is_some_and(|effort| effort > ReasoningEffort::Low)
        {
            profile.reasoning_effort = Some(ReasoningEffort::Low);
            changed = true;
        }
        if changed {
            self.next_profile = Some(profile);
        }
        changed
    }
    /// The caller has a fallback model ready for failures of these classes: the next request
    /// retries them briefly and returns the error so the caller can fail over, instead of
    /// spending every `retry.max_attempts`. Consumed once at the request boundary.
    pub fn next_request_failover(&mut self, on: Option<crate::config::types::FallbackOn>) {
        self.next_failover = on;
    }
    /// Persistent local hints for every request of this backend.
    pub fn set_local_hints(&mut self, hints: llm::local_hints::LocalHints) {
        self.local_hints = hints;
    }
    /// Hints for the next request only: consumed at the request boundary (transport retries keep
    /// them) and merged over the persistent hints, the next request's value winning per field.
    pub fn next_local_hints(&mut self, hints: llm::local_hints::LocalHints) {
        self.next_local_hints = Some(hints);
    }
    /// Penalty hints for loop recovery on local routes; `None` disables retries.
    /// Reuse the agent's residency probe instead of polling the serving endpoint again.
    pub fn expect_model_load(&mut self) {
        self.next_model_loading = true;
    }

    pub fn set_loop_penalty(&mut self, hints: Option<llm::local_hints::LocalHints>) {
        self.loop_penalty = hints;
    }
    /// Re-samples the next request with the loop penalty overlaid on the hints the previous request
    /// used (penalty fields win; the request-side never-overwrite rule still keeps profile values).
    /// Returns false, without retrying, when no penalty is configured or the route is hosted.
    pub fn retry_with_loop_penalty(&mut self) -> bool {
        let Some(penalty) = self.loop_penalty.clone() else {
            return false;
        };
        if self.local_server().is_none() {
            return false;
        }
        self.next_local_hints = Some(penalty.over(&self.last_local_hints));
        self.loop_penalty_retries += 1;
        true
    }
    /// Drains the number of loop-penalty retries requested since the last call.
    pub fn take_loop_penalty_retries(&mut self) -> u32 {
        std::mem::take(&mut self.loop_penalty_retries)
    }
    /// The local server behind this backend's route, `None` for hosted routes.
    pub fn local_server(&self) -> Option<llm::local_hints::LocalServer> {
        let key = self.endpoint_api_key().ok().flatten();
        self.detect_local(
            self.next_profile
                .as_ref()
                .or(self.profile.as_ref())
                .map(|p| p.provider.as_str()),
            None,
            key.as_deref(),
        )
    }
    /// Provider id a local route is detected under: `mlx` for Dial's runtime, `ollama` for the
    /// Ollama protocol, else the profile's provider (`endpoint` without one).
    fn local_provider<'a>(&self, profile_provider: Option<&'a str>) -> &'a str {
        match &self.kind {
            ProviderKind::Local { .. } => "mlx",
            _ if self.protocol == Some(ApiProtocol::Ollama) => "ollama",
            _ => profile_provider.unwrap_or("endpoint"),
        }
    }
    fn route_model(&self) -> &str {
        match &self.kind {
            ProviderKind::Apple => llm::apple::MODEL,
            ProviderKind::Unconfigured { .. } => UNCONFIGURED_MODEL,
            ProviderKind::Local { model_dir } => model_dir.as_str(),
            ProviderKind::Endpoint { model, .. }
            | ProviderKind::AnthropicEndpoint { model, .. } => model.as_str(),
            ProviderKind::ChatGpt { model, .. }
            | ProviderKind::AnthropicSubscription { model, .. } => model.as_str(),
        }
    }
    /// The local server for a route. Only Dial's runtime and OpenAI-compatible chat endpoints on a
    /// local host qualify; every other route (hosted, Anthropic, Responses) returns `None`.
    fn detect_local(
        &self,
        profile_provider: Option<&str>,
        base_url: Option<&str>,
        token: Option<&str>,
    ) -> Option<llm::local_hints::LocalServer> {
        let provider = self.local_provider(profile_provider);
        match &self.kind {
            ProviderKind::Local { model_dir } => Some(llm::local_hints::LocalServer::detect(
                provider,
                model_dir,
                None,
                None,
                &[],
            )),
            ProviderKind::Endpoint {
                base_url: configured,
                ..
            } if matches!(
                self.protocol.unwrap_or(ApiProtocol::ChatCompletions),
                ApiProtocol::ChatCompletions | ApiProtocol::Ollama
            ) =>
            {
                let base = base_url.unwrap_or(configured.as_str());
                let local = llm::host_of(base).is_some_and(|host| llm::is_local_host(&host));
                local.then(|| {
                    llm::local_hints::LocalServer::detect(
                        provider,
                        "",
                        Some(base),
                        token,
                        &self.headers,
                    )
                })
            }
            _ => None,
        }
    }
    /// Scoped side requests restore a pending main profile even if no request boundary was reached.
    pub fn swap_request_profile(
        &mut self,
        profile: Option<llm::profiles::ModelProfile>,
    ) -> Option<llm::profiles::ModelProfile> {
        std::mem::replace(&mut self.next_profile, profile)
    }
    /// Forgets the bound Codex WebSocket chain so the next request is sent unchained.
    pub fn reset_provider_stream(&mut self) {
        llm::codex_ws::forget(self.session_id.as_deref().unwrap_or("codex-default"));
        llm::gitlab_duo_agent::forget(self.session_id.as_deref().unwrap_or(""));
        llm::agy::forget(self.session_id.as_deref().unwrap_or(""));
    }
    /// After the caller's silence watchdog has settled an attempt, avoid retrying a stuck Codex
    /// WebSocket route. This backend uses HTTP streaming until rebuilt; configuration is unchanged.
    /// Never call this for ordinary user cancellation.
    pub fn recover_stalled_stream(&mut self) -> bool {
        if !self.codex_websocket || !matches!(self.kind, ProviderKind::ChatGpt { .. }) {
            return false;
        }
        self.reset_provider_stream();
        self.codex_websocket = false;
        true
    }

    pub fn with_profile(mut self, profile: llm::profiles::ModelProfile) -> Self {
        self.profile = Some(profile);
        self
    }
    /// Whether a compaction Handoff may keep the live request prefix: only stateless, non-local
    /// chat-completions, Responses or Anthropic Messages routes. Codex/ChatGPT subscription,
    /// WebSocket, local, Gemini, Ollama and transport-shaped routes answer `false`.
    pub fn supports_live_handoff(&self) -> bool {
        if self.local_inference() {
            return false;
        }
        match &self.kind {
            ProviderKind::Endpoint { .. } => matches!(
                self.protocol.unwrap_or(ApiProtocol::ChatCompletions),
                ApiProtocol::ChatCompletions | ApiProtocol::Responses
            ),
            ProviderKind::AnthropicEndpoint { .. } => {
                self.protocol.unwrap_or(ApiProtocol::Anthropic) == ApiProtocol::Anthropic
            }
            _ => false,
        }
    }
    /// Request controls for a live-context Handoff: the bounded existing profile (or a minimal one
    /// for the route), with the runtime-only `tool_choice: none` flag set. Call only after
    /// `supports_live_handoff` returned `true`.
    pub fn compaction_handoff_profile(&self, max_tokens: u32) -> llm::profiles::ModelProfile {
        let mut profile = self
            .bounded_request_profile(None, max_tokens)
            .unwrap_or_else(|| {
                let provider = match &self.kind {
                    ProviderKind::AnthropicEndpoint { .. } => "anthropic",
                    _ => self.local_provider(None),
                };
                let mut minimal =
                    llm::profiles::ModelProfile::minimal(provider, self.route_model());
                minimal.max_tokens = (max_tokens > 0).then_some(max_tokens);
                minimal
            });
        profile.force_tool_choice_none = true;
        profile
    }
    /// Side backends copy only the one-way cache namespace hash of a source route. Credentials
    /// and the sticky session identity are never copied.
    pub fn copy_cache_namespace_from(&mut self, source: &Backend) {
        self.prompt_cache_key = source.prompt_cache_key.clone();
    }
    /// The current one-way prompt-cache namespace; `None` before one is bound.
    pub fn prompt_cache_key(&self) -> Option<&str> {
        self.prompt_cache_key.as_deref()
    }
    /// The structured-output mechanism the live endpoint enforces, detected rather than declared: a
    /// loopback/private OpenAI-compatible endpoint that answers llama.cpp's `/props`, or whose
    /// `/v1/models` names vLLM or SGLang (documented to accept `response_format` `json_schema`;
    /// unchecked against a live server), enforces `json_schema`. Hosted endpoints are never probed;
    /// both probes cache per base URL.
    pub fn endpoint_structured_output(&self) -> Option<llm::profiles::StructuredOutput> {
        let (base_url, api_key) = self.local_chat_completions_endpoint()?;
        (llm::catalog::is_llama_server(base_url, api_key, &self.headers)
            || llm::catalog::openai_runtime(base_url, api_key, &self.headers).is_some())
        .then_some(llm::profiles::StructuredOutput::JsonSchema)
    }

    /// Base URL and key of a Chat Completions endpoint on a loopback/private host, the only routes
    /// that can be an external llama.cpp server.
    fn local_chat_completions_endpoint(&self) -> Option<(&str, Option<&str>)> {
        let ProviderKind::Endpoint {
            base_url, api_key, ..
        } = &self.kind
        else {
            return None;
        };
        (self.protocol.unwrap_or(ApiProtocol::ChatCompletions) == ApiProtocol::ChatCompletions
            && llm::host_of(base_url).is_some_and(|host| llm::is_local_host(&host)))
        .then_some((base_url.as_str(), api_key.as_deref()))
    }

    /// Once per conversation, when a request offers tools to an external llama.cpp server whose
    /// `/props` (already fetched by detection; never probed here) says the model's chat template
    /// cannot render tools natively.
    fn tool_template_notice(&mut self, req: &Chat, on_notice: &mut dyn FnMut(&str)) {
        if req.tools.is_empty() || self.tool_template_noticed {
            return;
        }
        let lacking = self
            .local_chat_completions_endpoint()
            .and_then(|(base_url, _)| llm::catalog::known_llama_props(base_url))
            .is_some_and(|props| props.native_tool_template == Some(false));
        if lacking {
            self.tool_template_noticed = true;
            on_notice(LLAMA_TOOL_TEMPLATE_NOTICE);
        }
    }

    pub fn reply_cost(&self, reply: &Reply) -> Option<f64> {
        let remote = match &self.kind {
            ProviderKind::ChatGpt { .. } | ProviderKind::AnthropicSubscription { .. } => {
                return None;
            }
            ProviderKind::Local { .. }
            | ProviderKind::Apple
            | ProviderKind::Unconfigured { .. } => false,
            ProviderKind::Endpoint { base_url, .. }
            | ProviderKind::AnthropicEndpoint { base_url, .. } => {
                !llm::host_of(base_url).is_some_and(|host| llm::is_local_host(&host))
            }
        };
        if !remote
            || self
                .oauth
                .as_ref()
                .is_some_and(|binding| binding.flow().subscription)
        {
            return None;
        }
        if let Some(pricing) = self.metadata.pricing {
            return pricing.reply_cost(reply);
        }
        let model = match &self.kind {
            ProviderKind::Endpoint { model, .. }
            | ProviderKind::AnthropicEndpoint { model, .. }
            | ProviderKind::ChatGpt { model, .. }
            | ProviderKind::AnthropicSubscription { model, .. } => model,
            ProviderKind::Local { .. }
            | ProviderKind::Apple
            | ProviderKind::Unconfigured { .. } => {
                return None;
            }
        };
        let bundled = llm::catalog::model_capabilities(model)?;
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_millis()
            .try_into()
            .ok()?;
        bundled.list_price?.reply_cost(reply, now_ms)
    }

    /// Human-readable summary; never contains the API key.
    pub fn describe(&self) -> String {
        match &self.kind {
            ProviderKind::ChatGpt { model, .. } => format!(
                "{model} via ChatGPT subscription [account {}]",
                self.account_id.as_deref().unwrap_or("unavailable")
            ),
            ProviderKind::AnthropicSubscription { model, .. } => {
                format!("{model} via Claude subscription")
            }
            ProviderKind::Local { model_dir } => {
                let name = Path::new(model_dir)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(model_dir);
                format!("managed local model ({name})")
            }
            ProviderKind::Endpoint {
                base_url, model, ..
            }
            | ProviderKind::AnthropicEndpoint {
                base_url, model, ..
            } => {
                format!("{model} via {}", llm::display_url(base_url))
            }
            ProviderKind::Apple => format!("{} via FoundationModels", llm::apple::LABEL),
            ProviderKind::Unconfigured { .. } => "no model selected".to_owned(),
        }
    }

    /// Only a local server can load a LoRA adapter.
    pub fn supports_adapters(&self) -> bool {
        matches!(self.kind, ProviderKind::Local { .. })
    }

    /// An independent inference can be reissued with revised context. Provider-owned agents
    /// may already have acted or retained the original prompt in their own session.
    pub fn allows_inference_restart(&self) -> bool {
        !matches!(
            self.protocol,
            Some(
                ApiProtocol::AgyAcp
                    | ApiProtocol::DevinAgent
                    | ApiProtocol::Cursor
                    | ApiProtocol::GitlabDuoAgent
                    | ApiProtocol::FactoryDroid
            )
        )
    }

    pub fn local_inference(&self) -> bool {
        match &self.kind {
            ProviderKind::Local { .. } | ProviderKind::Apple => true,
            ProviderKind::Endpoint { base_url, .. }
            | ProviderKind::AnthropicEndpoint { base_url, .. } => {
                llm::host_of(base_url).is_some_and(|host| llm::is_local_host(&host))
            }
            _ => false,
        }
    }

    /// OAuth endpoint grants can replace the configured URL at dispatch; a loopback URL
    /// alone is not enough to promise that an auxiliary request stays on-device.
    pub fn allows_local_recovery_advisor(&self) -> bool {
        self.local_inference() && self.oauth.is_none()
    }

    /// How this route carries a cache-stable tool surface ([`llm::tool_offer`]): deferred tools on
    /// first-party Anthropic Messages (`api.anthropic.com`, API key or subscription) for a model
    /// that documents tool search, `allowed_tools` on OpenAI Responses at `api.openai.com`, and
    /// the plain callable set everywhere else. The exchange re-checks its actual URL, so a grant
    /// route or proxy never receives marks it was not chosen for.
    pub fn tool_exposure(&self) -> llm::tool_offer::Exposure {
        use llm::model_config::ApiProtocol;
        use llm::tool_offer::Exposure;
        let (base_url, model, default) = match &self.kind {
            ProviderKind::AnthropicSubscription { model, .. } => (
                llm::anthropic::BASE_URL,
                model.as_str(),
                ApiProtocol::Anthropic,
            ),
            ProviderKind::AnthropicEndpoint {
                base_url, model, ..
            } => (base_url.as_str(), model.as_str(), ApiProtocol::Anthropic),
            ProviderKind::Endpoint {
                base_url, model, ..
            } => (
                base_url.as_str(),
                model.as_str(),
                ApiProtocol::ChatCompletions,
            ),
            _ => return Exposure::Plain,
        };
        match self.protocol.unwrap_or(default) {
            ApiProtocol::Anthropic => llm::anthropic::tool_exposure(base_url, model, false),
            ApiProtocol::Responses if llm::responses::first_party(base_url) => {
                Exposure::AllowedTools
            }
            _ => Exposure::Plain,
        }
    }

    pub fn adapter_monitor(&self) -> AdapterMonitor {
        Arc::clone(&self.adapter_monitor)
    }

    pub fn model_label(&self) -> &str {
        match &self.kind {
            ProviderKind::ChatGpt { model, .. } => model,
            ProviderKind::AnthropicSubscription { model, .. } => model,
            ProviderKind::Local { .. } => SERVER_MODEL,
            ProviderKind::Apple => llm::apple::MODEL,
            ProviderKind::Unconfigured { .. } => UNCONFIGURED_MODEL,
            ProviderKind::Endpoint { model, .. }
            | ProviderKind::AnthropicEndpoint { model, .. } => model,
        }
    }
    pub fn is_managed_local(&self) -> bool {
        matches!(self.kind, ProviderKind::Local { .. })
    }

    /// Whether prefix warming can use this local route without downloading model files.
    /// This inspects only the selected route and filesystem; it never starts inference.
    pub fn local_prefix_available(&self) -> bool {
        match &self.kind {
            ProviderKind::Local { model_dir } => {
                llm::catalog::local_weights_present(Path::new(model_dir))
            }
            _ => self.local_inference(),
        }
    }

    /// Start the selected managed server, without constructing a turn or sending user text.
    pub fn prepare_local_model(&mut self, interrupt: Arc<AtomicBool>) -> Result<()> {
        let ProviderKind::Local { model_dir } = &self.kind else {
            anyhow::bail!("model preparation requires a Dial-managed local model");
        };
        let model_dir = model_dir.clone();
        let profile = self.profile.clone();
        self.ensure_local_server(
            &model_dir,
            None,
            profile.as_ref(),
            interrupt,
            &mut |_| {},
            &mut |_| true,
        )?;
        Ok(())
    }

    fn ensure_local_server(
        &mut self,
        model_dir: &str,
        adapter: Option<&Path>,
        profile: Option<&llm::profiles::ModelProfile>,
        interrupt: Arc<AtomicBool>,
        on_notice: &mut dyn FnMut(&str),
        on_event: &mut dyn FnMut(&llm::StreamEvent) -> bool,
    ) -> Result<bool> {
        *self.adapter_monitor.lock() = AdapterRuntime {
            adapter: adapter.map(Path::to_path_buf),
            phase: AdapterPhase::Loading,
        };
        let steering = self.steering_config.as_ref().and_then(|config| {
            if let Some(reason) = crate::llm::steering::local_unsupported_reason(model_dir) {
                if (config.steering.enabled || config.steering.automatic)
                    && config.steering.strength > 0.0
                {
                    let state = serde_json::json!({"state":"unsupported","reason":reason,"uses":0});
                    let changed = self.steering_runtime != state;
                    self.steering_runtime = state;
                    if config.steering.enabled && changed {
                        on_notice(&format!("Activation steering unavailable: {reason}"));
                    }
                } else {
                    self.steering_runtime = serde_json::json!({"state":"disabled","uses":0});
                }
                return None;
            }
            match crate::llm::steering::specification(config, model_dir) {
                Ok(spec) => spec,
                Err(error) => {
                    if let Some(notice) =
                        Self::steering_bypass(&mut self.steering_runtime, format!("{error:#}"))
                    {
                        on_notice(&notice);
                    }
                    None
                }
            }
        });
        let mut runtime = profile
            .as_ref()
            .and_then(|p| p.local_runtime.clone())
            .or_else(|| {
                self.steering_config
                    .as_ref()
                    .map(|config| config.local_runtime.clone())
            })
            .unwrap_or_default();
        runtime.engine = self.local_engine;
        if steering.is_some() && runtime.draft_model.is_some() {
            let reason = "steering does not support speculative inference".to_string();
            if let Some(notice) = Self::steering_bypass(&mut self.steering_runtime, reason) {
                on_notice(&notice);
            }
        }
        let needs_load = !self.server.as_ref().is_some_and(|server| {
            server.ready_for(
                model_dir,
                adapter,
                steering.as_ref(),
                &runtime,
                self.steering_config.as_ref(),
            )
        });
        if needs_load
            && !on_event(&llm::StreamEvent::Progress(llm::ModelProgress::new(
                llm::InferencePhase::Loading,
            )))
        {
            return Err(llm::Interrupted.into());
        }
        let started = {
            // Startup's 1-token warmup is not an attempt of the user's logical request.
            let _startup_accounting = llm::usage::Transport::suspend();
            server::ensure_profile_tracked(
                &mut self.server,
                server::ServerProfile {
                    python: &self.python,
                    model: model_dir,
                    adapter,
                    steering: steering.as_ref(),
                    runtime: &runtime,
                    context: self.steering_config.as_ref(),
                },
                self.startup_timeout_secs,
                Some(Arc::clone(&interrupt)),
            )
        };
        if let Err(error) = started {
            self.adapter_monitor.lock().phase = AdapterPhase::Failed;
            return Err(error);
        }
        self.adapter_monitor.lock().phase = AdapterPhase::Loaded;
        if needs_load && !on_event(&llm::StreamEvent::WaitingForResponse) {
            return Err(llm::Interrupted.into());
        }
        Ok(steering.is_some())
    }

    /// Whether this backend currently holds a running managed local model server.
    pub fn has_resident_server(&self) -> bool {
        self.server.as_ref().is_some_and(ModelServer::is_running)
    }
    /// Start the managed local server ahead of Turn 1 so weights are already warm when the user
    /// sends their message. Returns `Ok(true)` if the server is now resident, `Ok(false)` when
    /// this backend is not a Dial-managed local model or its weights are not installed.
    pub fn warm_local_server(&mut self, interrupt: Arc<AtomicBool>) -> Result<bool> {
        if !self.is_managed_local() || !self.local_prefix_available() {
            return Ok(false);
        }
        if self.has_resident_server() {
            if let Some(server) = &mut self.server {
                server.touch();
            }
            return Ok(true);
        }
        self.prepare_local_model(interrupt)?;
        Ok(self.has_resident_server())
    }

    /// Stop the managed local server if it has been idle for at least `max_idle`. Returns `true`
    /// when a resident server was unloaded.
    pub fn release_if_idle(&mut self, max_idle: Duration) -> bool {
        let idle = self
            .server
            .as_ref()
            .is_some_and(|server| server.is_running() && server.idle_for() >= max_idle);
        if idle {
            self.release();
            true
        } else {
            false
        }
    }

    /// Stop the local server (if any) to free its memory. A later `chat`
    /// starts a new one.
    pub fn release(&mut self) {
        *self.adapter_monitor.lock() = AdapterRuntime::default();
        if let Some(mut server) = self.server.take() {
            server.stop();
        }
    }

    /// Move the resident local server out without stopping it, so a rebuilt backend for the same
    /// session can adopt it instead of reloading the weights.
    pub fn take_resident_server(&mut self) -> Option<ModelServer> {
        self.server.take()
    }

    /// Adopt a server handed over by [`Self::take_resident_server`]. The next request reuses it
    /// only if it still matches the model, adapter, runtime and context this backend asks for
    /// (`ModelServer::ready_for`); otherwise it is stopped and replaced then. A backend that does
    /// not run a local server stops it now.
    pub fn adopt_resident_server(&mut self, server: ModelServer) {
        if matches!(self.kind, ProviderKind::Local { .. }) && self.server.is_none() {
            self.server = Some(server);
        }
    }

    /// One completion with default control hooks. Interactive callers use `chat_with_control`.
    pub fn chat(
        &mut self,
        adapter: Option<&Path>,
        req: &Chat,
        timeout_secs: u64,
        on_text: Option<&mut dyn FnMut(&str) -> bool>,
    ) -> Result<Reply> {
        self.chat_with_control(
            adapter,
            req,
            timeout_secs,
            on_text,
            &mut |_| {},
            Arc::new(AtomicBool::new(false)),
        )
    }

    /// At most `retry_policy.max_attempts` attempts (`retry.max_attempts`, default 10); each backoff
    /// wait is capped at `BACKOFF_CAP` (60 seconds) and `retry.max_delay_secs`.
    /// Body/stream errors are never replayed, even when no visible text arrived.
    pub fn chat_with_control(
        &mut self,
        adapter: Option<&Path>,
        req: &Chat,
        timeout_secs: u64,
        on_text: Option<&mut dyn FnMut(&str) -> bool>,
        on_notice: &mut dyn FnMut(&str),
        interrupt: Arc<AtomicBool>,
    ) -> Result<Reply> {
        self.chat_with_control_events(
            adapter,
            req,
            llm::Limits {
                timeout_secs,
                interrupt,
            },
            on_text,
            on_notice,
            &mut |_| true,
        )
    }

    /// Local vision requires a vision encoder; unknown external endpoints may attempt images.
    pub fn accepts_image_input(&self) -> bool {
        self.image_input_for(self.profile.as_ref())
    }

    fn image_input_for(&self, profile: Option<&llm::profiles::ModelProfile>) -> bool {
        let supported = self.resolved_model(profile).vision.unwrap_or(true);
        supported
            && match &self.kind {
                ProviderKind::Local { model_dir } => {
                    llm::catalog::local_model_metadata(Path::new(model_dir)).vision == Some(true)
                }
                // The system model reads text only.
                ProviderKind::Apple | ProviderKind::Unconfigured { .. } => false,
                _ => true,
            }
    }

    /// Native audio/video this route sends: the model must declare it, and only Gemini-family and
    /// Chat Completions wires carry inline media (Responses, Anthropic and the rest do not).
    fn media_input_for(
        &self,
        profile: Option<&llm::profiles::ModelProfile>,
    ) -> llm::media::MediaInput {
        let carries = matches!(
            (
                &self.kind,
                self.protocol.unwrap_or(ApiProtocol::ChatCompletions)
            ),
            (
                ProviderKind::Endpoint { .. },
                ApiProtocol::ChatCompletions | ApiProtocol::Gemini | ApiProtocol::Vertex
            )
        );
        let model = self.resolved_model(profile);
        llm::media::MediaInput {
            audio: carries && model.audio == Some(true),
            video: carries && model.video == Some(true),
        }
    }

    pub fn accepts_media_input(&self) -> llm::media::MediaInput {
        self.media_input_for(self.profile.as_ref())
    }

    pub fn chat_with_control_events(
        &mut self,
        adapter: Option<&Path>,
        req: &Chat,
        limits: llm::Limits,
        on_text: Option<&mut dyn FnMut(&str) -> bool>,
        on_notice: &mut dyn FnMut(&str),
        on_event: &mut dyn FnMut(&llm::StreamEvent) -> bool,
    ) -> Result<Reply> {
        if let ProviderKind::Unconfigured { reason } = &self.kind {
            bail!("{}", unconfigured_message(reason));
        }
        let _wire = llm::wire::Scope::enter(self.wire.clone());
        #[cfg(any(test, feature = "test-support"))]
        let _idle_limit = llm::cancel::TestIdleLimitScope::enter(self.idle_limit);
        let billing = match &self.kind {
            ProviderKind::Local { .. }
            | ProviderKind::Apple
            | ProviderKind::Unconfigured { .. } => llm::usage::Billing::Local,
            ProviderKind::ChatGpt { .. } | ProviderKind::AnthropicSubscription { .. } => {
                llm::usage::Billing::Subscription
            }
            ProviderKind::Endpoint { base_url, .. }
            | ProviderKind::AnthropicEndpoint { base_url, .. }
                if llm::host_of(base_url).is_some_and(|host| llm::is_local_host(&host)) =>
            {
                llm::usage::Billing::Local
            }
            _ if self
                .oauth
                .as_ref()
                .is_some_and(|binding| binding.flow().subscription) =>
            {
                llm::usage::Billing::Subscription
            }
            _ => llm::usage::Billing::Api,
        };
        let scope = self.usage_scope.clone();
        if let Some(scope) = &scope {
            scope.begin(billing)?;
        }
        let transport = llm::usage::Transport::enter(scope.clone());
        let requested_effort = self
            .next_profile
            .as_ref()
            .or(self.profile.as_ref())
            .and_then(|profile| {
                if profile.thinking == Some(false) {
                    Some("off".to_owned())
                } else {
                    profile
                        .reasoning_effort
                        .map(|effort| effort.as_str().to_owned())
                }
            });
        // Time to first output, restarted with each fresh attempt so backoff is not counted.
        let attempt_start = std::cell::Cell::new(std::time::Instant::now());
        let first_output = std::cell::Cell::new(None::<std::time::Duration>);
        let mark = || {
            if first_output.get().is_none() {
                first_output.set(Some(attempt_start.get().elapsed()));
            }
        };
        let mut timed_text;
        let on_text: Option<&mut dyn FnMut(&str) -> bool> = match on_text {
            Some(inner) => {
                timed_text = |text: &str| {
                    if !text.is_empty() {
                        mark();
                    }
                    inner(text)
                };
                Some(&mut timed_text)
            }
            None => None,
        };
        let mut timed_event = |event: &llm::StreamEvent| {
            match event {
                llm::StreamEvent::Retry { .. } => {
                    attempt_start.set(std::time::Instant::now());
                    first_output.set(None);
                }
                llm::StreamEvent::Reasoning(text) | llm::StreamEvent::HiddenText(text)
                    if !text.is_empty() =>
                {
                    mark()
                }
                llm::StreamEvent::ToolArguments { .. }
                | llm::StreamEvent::ToolCallComplete { .. } => mark(),
                _ => {}
            }
            on_event(event)
        };
        let on_event: &mut dyn FnMut(&llm::StreamEvent) -> bool = &mut timed_event;
        let mut result = match self.secrets.clone() {
            Some(masker) => {
                let (masked, restorer) = masker.mask_chat(req);
                restorer.run(on_text, |on_text| {
                    self.chat_with_control_events_inner(
                        adapter, &masked, limits, on_text, on_notice, on_event,
                    )
                })
            }
            None => self
                .chat_with_control_events_inner(adapter, req, limits, on_text, on_notice, on_event),
        };
        if let Ok(reply) = &mut result {
            reply.wire = self.wire.lock().latest();
            reply.billing = Some(billing);
            reply.first_output = first_output.get();
            reply.requested_effort = requested_effort;
        }
        transport.settle(result.is_ok())?;
        if let Some(scope) = scope {
            let cost = result
                .as_ref()
                .ok()
                .and_then(|reply| self.reply_cost(reply));
            scope.finish(result.as_ref().ok(), cost, billing, transport.attempts())?;
        }
        result
    }

    fn chat_with_control_events_inner(
        &mut self,
        adapter: Option<&Path>,
        req: &Chat,
        limits: llm::Limits,
        mut on_text: Option<&mut dyn FnMut(&str) -> bool>,
        on_notice: &mut dyn FnMut(&str),
        on_event: &mut dyn FnMut(&llm::StreamEvent) -> bool,
    ) -> Result<Reply> {
        let llm::Limits {
            timeout_secs,
            interrupt,
        } = limits;
        ensure!(
            self.metadata.kind.supports_chat(),
            "this is a {} model, not a chat model; select a chat model in /models or assign an embedding model to the embedding role",
            self.metadata.kind.label()
        );
        // A marked tool surface reaches only the wires that carry it; every other route gets the
        // callable set it always received. The Anthropic and Responses exchanges re-check.
        let model_loading = std::mem::take(&mut self.next_model_loading);
        let offered = llm::tool_offer::normalize(req, self.tool_exposure());
        let req = offered.as_ref();
        let mut profile = self.next_profile.take().or_else(|| self.profile.clone());
        // A gateway can serve the same model over another wire. Enforce the upstream
        // sampling restriction even for bounded side requests and explicit profile pins.
        let model = self.model_label();
        if let Some(reasoning) = self
            .metadata
            .declared_reasoning
            .and_then(|d| llm::profiles::anthropic_reasoning_api(d.mode))
            && llm::catalog::model_capabilities(model).is_none()
            && profile.is_none()
            && (self.protocol == Some(ApiProtocol::Anthropic)
                || matches!(
                    self.kind,
                    ProviderKind::AnthropicEndpoint { .. }
                        | ProviderKind::AnthropicSubscription { .. }
                ))
        {
            let mut scoped = llm::profiles::ModelProfile::minimal("anthropic", model);
            scoped.capabilities.reasoning = reasoning;
            profile = Some(scoped);
        }
        if llm::identity::Identity::new(model)
            .anthropic_catalog_id()
            .is_some_and(|id| {
                llm::catalog::bundled_model("anthropic", &id)
                    .is_some_and(|record| record.has(llm::catalog::ModelFact::NoSampling))
            })
        {
            let p = profile
                .get_or_insert_with(|| llm::profiles::ModelProfile::minimal("anthropic", model));
            p.capabilities.temperature = false;
            p.temperature = None;
            p.top_p = None;
        }
        // The detected mechanism only matters to a constrained retry that offers tools; ordinary
        // requests are never probed.
        if let Some(profile) = profile.as_mut()
            && profile.tool_repair
            && !req.tools.is_empty()
            && profile.endpoint_structured_output.is_none()
        {
            profile.endpoint_structured_output = self.endpoint_structured_output();
        }
        ensure!(
            self.resolved_model(profile.as_ref()).tools != Some(false) || req.tools.is_empty(),
            "the resolved model declares tool calls unsupported; choose a tool-capable model"
        );
        let failover = self.next_failover.take();
        let interrupted = || interrupt.load(Ordering::SeqCst);
        let timeout_secs = self.response_timeout(timeout_secs);
        let vision = self.image_input_for(profile.as_ref());
        let media = llm::media::prepare(req, self.media_input_for(profile.as_ref()), on_notice);
        let req = media.as_ref().unwrap_or(req);
        let prepared = llm::images::prepare_for_target(
            req,
            vision,
            self.snapcompact_image_detail(),
            &self.image_notices,
            on_notice,
        );
        let req = prepared.as_ref().unwrap_or(req);
        let mut resolved;
        let req = if req.max_tokens == 0 {
            resolved = req.clone();
            resolved.max_tokens = profile
                .as_ref()
                .and_then(|p| p.max_tokens)
                .filter(|n| *n > 0)
                .unwrap_or_else(|| self.output_budget(0));
            &resolved
        } else {
            req
        };
        if let Some(error) = &self.session_identity_error {
            bail!("{error}");
        }
        let chatgpt_access = match &self.kind {
            ProviderKind::ChatGpt { user_dir, .. } => Some(llm::chatgpt::scoped_account_access(
                user_dir,
                self.account_id
                    .as_deref()
                    .context("ChatGPT backend has no pinned account")?,
                Arc::clone(&interrupt),
            )?),
            _ => None,
        };
        let anthropic_token = match &self.kind {
            ProviderKind::AnthropicSubscription { user_dir, .. } => Some(
                llm::anthropic_oauth::access_token(user_dir, Arc::clone(&interrupt))?,
            ),
            _ => None,
        };
        // A grant that routes by its own identifiers (a Cloudflare gateway or Snowflake account) fixes
        // the endpoint before the configured base URL is validated, so unset template placeholders do
        // not fail a route the grant already completes.
        let grant_route = match (&self.kind, &self.oauth) {
            (
                ProviderKind::Endpoint { .. } | ProviderKind::AnthropicEndpoint { .. },
                Some(binding),
            ) => binding.access(&interrupt)?.base_url,
            _ => None,
        };
        // Key-authenticated endpoints read their key at dispatch, so a key saved, replaced or removed
        // since the backend was built applies to this request. Precedence and origin checks stay in
        // `resolve_credential`.
        self.settle_key_pool();
        let endpoint_key = self.endpoint_api_key()?;
        // Local hints ride the profile as request-scoped carriers; a hosted route never gets any.
        // Probe endpoints only for hints; managed runtimes also need the wire for template thinking.
        let merged_hints = self
            .next_local_hints
            .take()
            .unwrap_or_default()
            .over(&self.local_hints);
        let managed_template_thinking = matches!(self.kind, ProviderKind::Local { .. })
            && profile
                .as_ref()
                .and_then(|p| p.local_sampling.as_ref())
                .and_then(|sampling| sampling.chat_template_kwargs.as_ref())
                .and_then(|kwargs| kwargs.get("enable_thinking"))
                .and_then(serde_json::Value::as_bool)
                .is_some();
        let local_server = if merged_hints.is_empty() && !managed_template_thinking {
            None
        } else {
            self.detect_local(
                profile.as_ref().map(|p| p.provider.as_str()),
                grant_route.as_deref(),
                endpoint_key.as_deref(),
            )
        };
        self.last_local_hints = merged_hints.clone();
        if local_server.is_some() && profile.is_none() {
            profile = Some(llm::profiles::ModelProfile::minimal(
                self.local_provider(None),
                self.route_model(),
            ));
        }
        if let Some(profile) = profile.as_mut() {
            profile.local_hints = if local_server.is_some() {
                merged_hints
            } else {
                Default::default()
            };
            profile.local_server = local_server;
        }
        if profile.as_ref().is_none_or(|p| p.tool_dialect.is_none()) {
            self.tool_template_notice(req, on_notice);
        }
        let apple_model = llm::apple::MODEL.to_owned();
        let (url, auth, model, wire, codex_account_id) = match &self.kind {
            ProviderKind::Unconfigured { .. } => {
                unreachable!("handled above")
            }
            ProviderKind::Apple => {
                ensure!(
                    adapter.is_none(),
                    "the Apple on-device model cannot load LoRA adapters"
                );
                (
                    "apple://on-device".to_owned(),
                    None,
                    &apple_model,
                    Wire::Apple,
                    None,
                )
            }
            ProviderKind::ChatGpt { model, .. } => {
                ensure!(
                    self.protocol.is_none_or(|p| p == ApiProtocol::Responses),
                    "ChatGPT subscription requires Responses protocol"
                );
                ensure!(
                    adapter.is_none(),
                    "ChatGPT providers cannot load LoRA adapters"
                );
                let url = format!("{}/codex/responses", llm::chatgpt::BASE_URL);
                #[cfg(any(test, feature = "test-support"))]
                let url = self.chatgpt_url.clone().unwrap_or(url);
                let (account_id, token) = chatgpt_access.as_ref().unwrap();
                (
                    url,
                    Some(token.as_str()),
                    model,
                    Wire::Codex,
                    Some(account_id.as_str()),
                )
            }
            ProviderKind::AnthropicSubscription { model, .. } => {
                ensure!(
                    self.protocol.is_none_or(|p| p == ApiProtocol::Anthropic),
                    "Claude subscription requires Anthropic protocol"
                );
                ensure!(
                    adapter.is_none(),
                    "Claude subscription providers cannot load LoRA adapters"
                );
                (
                    format!("{}/messages", llm::anthropic::BASE_URL),
                    anthropic_token.as_ref().map(|t| t.as_str()),
                    model,
                    Wire::Anthropic,
                    None,
                )
            }
            ProviderKind::Local { model_dir } => {
                let wire_form = llm::messages::local_wire_form(profile.as_ref());
                let req = wire_form.chat(req)?;
                if interrupted() {
                    return Err(llm::Interrupted.into());
                }
                let model_dir = model_dir.clone();
                let steering = self.ensure_local_server(
                    &model_dir,
                    adapter,
                    profile.as_ref(),
                    Arc::clone(&interrupt),
                    on_notice,
                    on_event,
                )?;
                let server = self
                    .server
                    .as_mut()
                    .context("local model server was not started")?;
                if let Err(error) = server.begin_request() {
                    self.adapter_monitor.lock().phase = AdapterPhase::Failed;
                    return Err(server.abort_request(error));
                }
                let result = server.while_running(&interrupt, |request_interrupt| {
                    exchange(
                        llm::Endpoint {
                            headers: &[],
                            url: &llm::completions_url(server.base_url()),
                            auth: None,
                            model: server.request_model(),
                        },
                        &req,
                        timeout_secs,
                        &mut on_text,
                        llm::Control {
                            interrupt: Some(request_interrupt),
                            profile: profile.as_ref(),
                            on_event,
                        },
                    )
                });
                let result = if interrupted() {
                    Err(llm::Interrupted.into())
                } else {
                    result
                };
                let result = result.and_then(|reply| {
                    // A long generation is active time, not time spent idle after the reply.
                    server.touch();
                    server.phase("loaded").map(|()| reply)
                });
                let result = result.map_err(|error| server.abort_request(error));
                if result.is_ok() && steering {
                    let previous = self.steering_runtime["state"].clone();
                    self.steering_runtime = crate::llm::steering::runtime(server.base_url())
                        .unwrap_or_else(
                            |e| serde_json::json!({"state":"unconfirmed","reason":e.to_string()}),
                        );
                    if self.steering_runtime["state"] != previous {
                        if let Some(reason) = self.steering_runtime["reason"].as_str() {
                            on_notice(&format!(
                                "Activation steering {}: {reason}",
                                self.steering_runtime["state"]
                                    .as_str()
                                    .unwrap_or("unconfirmed")
                            ));
                        } else if self.steering_runtime["state"] == "used" {
                            on_notice(
                                "Activation steering used · evaluated profile active in this local response",
                            );
                        }
                    }
                }
                self.adapter_monitor.lock().phase = if result.is_ok() {
                    AdapterPhase::Used
                } else {
                    AdapterPhase::Failed
                };
                return result.map(|mut reply| {
                    if profile
                        .as_ref()
                        .is_some_and(|p| p.capabilities.strict_tools)
                    {
                        crate::llm::reliability::normalize_reply(&mut reply, &req.tools);
                    }
                    crate::llm::reliability::decode_reply_containers(&mut reply, &req.tools);
                    reply.wire_form = wire_form;
                    reply
                });
            }
            ProviderKind::Endpoint {
                base_url, model, ..
            } => {
                ensure!(
                    adapter.is_none(),
                    "endpoint providers cannot load LoRA adapters"
                );
                let base_url = grant_route.as_deref().unwrap_or(base_url.as_str());
                let protocol = self.protocol.unwrap_or(ApiProtocol::ChatCompletions);
                (
                    llm::transports::route_url(protocol, base_url, self.allow_insecure)?,
                    None,
                    model,
                    Wire::of(protocol),
                    None,
                )
            }
            ProviderKind::AnthropicEndpoint {
                base_url, model, ..
            } => {
                ensure!(
                    adapter.is_none(),
                    "endpoint providers cannot load LoRA adapters"
                );
                let base_url = grant_route.as_deref().unwrap_or(base_url.as_str());
                let protocol = self.protocol.unwrap_or(ApiProtocol::Anthropic);
                (
                    llm::transports::route_url(protocol, base_url, self.allow_insecure)?,
                    None,
                    model,
                    Wire::of(protocol),
                    None,
                )
            }
        };
        if let Some(profile) = &profile {
            profile.validate()?;
            ensure!(
                profile.tool_dialect.is_none() || wire == Wire::ChatCompletions,
                "tool_dialect requires a local Chat Completions route"
            );
            ensure!(
                !profile.thinking_tool_calls || wire == Wire::ChatCompletions,
                "thinking_tool_calls requires a private Chat Completions route"
            );
            ensure!(
                profile.openrouter_routing.is_none()
                    || matches!(wire, Wire::ChatCompletions | Wire::Responses),
                "OpenRouter routing requires Chat Completions or Responses protocol"
            );
            ensure!(
                profile.gemini_cache.is_none() || wire == Wire::Gemini,
                "Gemini explicit caching requires native Gemini protocol"
            );
        }
        if model_loading
            && !on_event(&llm::StreamEvent::Progress(llm::ModelProgress::new(
                llm::InferencePhase::Loading,
            )))
        {
            return Err(llm::Interrupted.into());
        }
        let model = model.to_owned();
        let retry_policy = llm::retry::Policy::new(
            &self
                .retry_override
                .clone()
                .or_else(|| {
                    self.steering_config
                        .as_ref()
                        .map(|config| config.retry.clone())
                })
                .unwrap_or_default(),
            self.retry_backoff,
        )
        .with_failover(failover);
        // An endpoint that already refused the reasoning parameter is not asked again.
        let reasoning_scope = (url.clone(), model.to_owned());
        let reasoning_stripped = false;
        if llm::reasoning_memory::process_memory()
            .remembered(&reasoning_scope.0, &reasoning_scope.1)
            && let Some(current) = profile.take()
        {
            profile = Some(llm::reasoning_memory::without_reasoning(current));
        }
        let mut state = recovery::RetryState {
            profile,
            reasoning_stripped,
            oauth_retry: recovery::OAuthRetry::NotRequested,
            active_account: self.account_id.clone(),
            tried_accounts: self.account_id.iter().cloned().collect(),
            chatgpt_renewed: false,
            skip_cooldown_for: None,
            last_failure: None,
        };
        let request_id = if self.protocol == Some(ApiProtocol::FactoryDroid) {
            Some(llm::factory_droid::new_request_id()?)
        } else {
            None
        };
        let request_started = Instant::now();
        for attempt in 1..=retry_policy.max_attempts {
            if attempt > 1
                && retry_policy
                    .remaining(request_started.elapsed())
                    .is_some_and(|left| left.is_zero())
            {
                return Err(state.elapsed_exhausted());
            }
            if interrupted() {
                return Err(llm::Interrupted.into());
            }
            if attempt > 1 && !on_event(&llm::StreamEvent::Retry { waiting: false }) {
                return Err(llm::Interrupted.into());
            }
            let mut waited_for_cooldown = false;
            let (prepared_auth, route) = loop {
                if interrupted() {
                    return Err(llm::Interrupted.into());
                }
                let prepared_auth = self.prepare_remote_auth(
                    &mut state,
                    recovery::AuthAttempt {
                        attempt,
                        interrupt: &interrupt,
                        fallback_auth: auth,
                        fallback_url: &url,
                    },
                )?;
                let route = llm::retry::CooldownRoute::new((
                    wire,
                    prepared_auth.url.as_deref().unwrap_or(url.as_str()),
                    &model,
                    prepared_auth.token(),
                ));
                if state.skip_cooldown_for.take() == Some(route) {
                    break (prepared_auth, route);
                }
                let Some(delay) = route.remaining() else {
                    break (prepared_auth, route);
                };
                retry_policy.cooldown_timeout(delay, request_started.elapsed(), timeout_secs)?;
                waited_for_cooldown = true;
                let pending = self.retry_control.begin_wait();
                on_notice(&format!(
                    "Provider route was rate limited by another request; waiting up to {:.1}s before dispatch",
                    delay.as_secs_f64()
                ));
                if !on_event(&llm::StreamEvent::Retry { waiting: true }) {
                    return Err(llm::Interrupted.into());
                }
                let delay = route.remaining().unwrap_or_default();
                retry_policy.cooldown_timeout(delay, request_started.elapsed(), timeout_secs)?;
                pending.wait(delay, &interrupt)?;
                if pending.requested() {
                    state.skip_cooldown_for = Some(route);
                }
                drop(pending);
                if !on_event(&llm::StreamEvent::Retry { waiting: false }) {
                    return Err(llm::Interrupted.into());
                }
                // Re-resolve credentials after waiting and check a deadline extended by a peer.
            };
            if interrupted() {
                return Err(llm::Interrupted.into());
            }
            let timeout_secs = if waited_for_cooldown {
                retry_policy.cooldown_timeout(
                    Duration::ZERO,
                    request_started.elapsed(),
                    timeout_secs,
                )?
            } else if attempt > 1 {
                match retry_policy.remaining(request_started.elapsed()) {
                    Some(left) => {
                        if left.is_zero() {
                            return Err(state.elapsed_exhausted());
                        }
                        let seconds = left.as_secs() + u64::from(left.subsec_nanos() != 0);
                        if timeout_secs == 0 {
                            seconds
                        } else {
                            timeout_secs.min(seconds)
                        }
                    }
                    None => timeout_secs,
                }
            } else {
                timeout_secs
            };
            // Reported with a failure: seconds tell a stalled server or dropped path from a refusal.
            let attempt_started = Instant::now();
            let auth = prepared_auth.token();
            let oauth_access = prepared_auth.oauth_access.as_ref();
            let url = prepared_auth.url.as_deref().unwrap_or(url.as_str());
            let resolved_headers = llm::model_config::resolve_validated_headers(&self.headers)?;
            // The CoreWeave project header is attached only to CoreWeave's own endpoint.
            let coreweave_project = match &self.kind {
                ProviderKind::Endpoint { base_url, .. }
                    if llm::coreweave::is_endpoint(base_url) =>
                {
                    llm::coreweave::project_from_process_env()
                }
                _ => None,
            };
            let mut headers = resolved_headers.pairs().collect::<Vec<_>>();
            headers.extend(
                coreweave_project
                    .iter()
                    .map(|project| (llm::coreweave::PROJECT_HEADER, project.as_str())),
            );
            headers.extend(oauth_access.iter().flat_map(|access| {
                access
                    .headers
                    .iter()
                    .map(|(name, value)| (name.as_str(), value.as_str()))
            }));
            // OpenCode routes by conversation and rejects Go requests without a session header.
            if llm::opencode::is_endpoint(url) {
                let opencode = llm::opencode::headers(self.session_id.as_deref(), &headers);
                headers.extend(opencode);
            }
            // Strict local templates accept only one initial system message. Decide the layout
            // once from the resolved route, without rewriting saved history; the reply reports it.
            let wire_form = if matches!(wire, Wire::ChatCompletions)
                && llm::host_of(url).is_some_and(|host| llm::is_local_host(&host))
            {
                llm::messages::local_wire_form(state.profile.as_ref())
            } else {
                llm::messages::WireForm::Canonical
            };
            let result = match wire {
                Wire::Codex => {
                    let endpoint = llm::responses::Endpoint {
                        url,
                        token: auth.unwrap(),
                        account_id: Some(
                            state
                                .active_account
                                .as_deref()
                                .or(codex_account_id)
                                .context("Codex backend has no pinned account")?,
                        ),
                        model: &model,
                        headers: &[],
                    };
                    let websocket = if self.codex_websocket {
                        llm::codex_ws::exchange(
                            endpoint,
                            req,
                            timeout_secs,
                            &mut on_text,
                            Arc::clone(&interrupt),
                            state.profile.as_ref(),
                            self.prompt_cache_key.as_deref(),
                            on_event,
                            self.session_id.as_deref().unwrap_or("codex-default"),
                        )
                    } else {
                        Ok(None)
                    };
                    match websocket {
                        Ok(Some(reply)) => Ok(reply),
                        Ok(None) => llm::responses::exchange_codex(
                            endpoint,
                            req,
                            llm::Limits {
                                timeout_secs,
                                interrupt: Arc::clone(&interrupt),
                            },
                            &mut on_text,
                            state.profile.as_ref(),
                            on_event,
                            llm::responses::CacheKeys {
                                prompt_cache_key: self.prompt_cache_key.as_deref(),
                                session_key: self.session_id.as_deref(),
                            },
                        ),
                        Err(error) => Err(error),
                    }
                }
                Wire::Anthropic => anthropic_exchange(
                    llm::Endpoint {
                        headers: &headers,
                        url,
                        auth,
                        model: &model,
                    },
                    req,
                    timeout_secs,
                    &mut on_text,
                    Arc::clone(&interrupt),
                    state.profile.as_ref(),
                    on_event,
                ),
                Wire::Responses => llm::responses::exchange_api(
                    llm::Endpoint {
                        headers: &headers,
                        url,
                        auth,
                        model: &model,
                    },
                    req,
                    llm::Limits {
                        timeout_secs,
                        interrupt: Arc::clone(&interrupt),
                    },
                    &mut on_text,
                    state.profile.as_ref(),
                    self.prompt_cache_key.as_deref(),
                    on_event,
                ),
                Wire::Gemini | Wire::Ollama => {
                    let endpoint = llm::Endpoint {
                        headers: &headers,
                        url,
                        auth,
                        model: &model,
                    };
                    if wire == Wire::Gemini {
                        llm::gemini::exchange(
                            endpoint,
                            req,
                            timeout_secs,
                            &mut on_text,
                            Arc::clone(&interrupt),
                            state.profile.as_ref(),
                            on_event,
                        )
                    } else {
                        llm::ollama::exchange(
                            endpoint,
                            req,
                            timeout_secs,
                            &mut on_text,
                            Arc::clone(&interrupt),
                            state.profile.as_ref(),
                            self.explicit_context_cap(),
                            on_event,
                        )
                    }
                }
                Wire::Apple => llm::apple::chat(
                    req,
                    state.profile.as_ref(),
                    timeout_secs,
                    &interrupt,
                    &mut on_text,
                    on_event,
                ),
                Wire::Transport => llm::transports::exchange(
                    &llm::transports::Route {
                        protocol: self.protocol.unwrap_or(ApiProtocol::ChatCompletions),
                        base_url: url,
                        model: &model,
                        auth,
                        session_id: self.session_id.as_deref(),
                        request_id: request_id.as_deref(),
                        headers: &headers,
                        account_id: oauth_access
                            .as_ref()
                            .and_then(|access| access.account_id.as_deref()),
                        project_id: oauth_access
                            .as_ref()
                            .and_then(|access| access.project_id.as_deref()),
                        allow_insecure: self.allow_insecure,
                        cwd: self.workspace.as_deref(),
                    },
                    req,
                    timeout_secs,
                    self.agy_approval.as_ref(),
                    Arc::clone(&interrupt),
                    state.profile.as_ref(),
                    llm::transports::StreamCallbacks {
                        on_text: &mut on_text,
                        on_event,
                    },
                ),
                Wire::ChatCompletions => {
                    let req = wire_form.chat(req)?;
                    exchange(
                        llm::Endpoint {
                            headers: &headers,
                            url,
                            auth,
                            model: &model,
                        },
                        &req,
                        timeout_secs,
                        &mut on_text,
                        llm::Control {
                            interrupt: Some(Arc::clone(&interrupt)),
                            profile: state.profile.as_ref(),
                            on_event,
                        },
                    )
                }
            };
            let result = result.map_err(|error| resolved_headers.redact(error));
            drop(resolved_headers);
            if interrupted() {
                return Err(llm::Interrupted.into());
            }
            let error = match result {
                Ok(mut reply) => {
                    if state.reasoning_stripped {
                        llm::reasoning_memory::process_memory()
                            .remember(&reasoning_scope.0, &reasoning_scope.1);
                    }
                    if state
                        .profile
                        .as_ref()
                        .is_some_and(|p| p.capabilities.strict_tools)
                    {
                        crate::llm::reliability::normalize_reply(&mut reply, &req.tools);
                    }
                    crate::llm::reliability::decode_reply_containers(&mut reply, &req.tools);
                    reply.wire_form = wire_form;
                    return Ok(reply);
                }
                Err(error) => error,
            };
            self.recover_remote_attempt(
                &mut state,
                recovery::FailedAttempt {
                    error,
                    req,
                    url,
                    model: &model,
                    attempt,
                    route,
                    retry_policy: &retry_policy,
                    attempt_started,
                    request_started,
                    interrupt: &interrupt,
                },
                on_notice,
                on_event,
            )?;
        }
        unreachable!("bounded retries return on the final attempt")
    }
}

pub(super) fn exchange(
    endpoint: llm::Endpoint<'_>,
    req: &Chat,
    timeout_secs: u64,
    on_text: &mut Option<&mut dyn FnMut(&str) -> bool>,
    control: llm::Control<'_>,
) -> Result<Reply> {
    match on_text {
        Some(callback) => {
            llm::chat_stream_at_controlled(endpoint, req, timeout_secs, &mut **callback, control)
        }
        None => llm::chat_at_controlled(endpoint, req, timeout_secs, control),
    }
}

fn anthropic_exchange(
    endpoint: llm::Endpoint<'_>,
    req: &Chat,
    timeout_secs: u64,
    on_text: &mut Option<&mut dyn FnMut(&str) -> bool>,
    interrupt: Arc<AtomicBool>,
    profile: Option<&llm::profiles::ModelProfile>,
    on_event: &mut dyn FnMut(&llm::StreamEvent) -> bool,
) -> Result<Reply> {
    anthropic_exchange_shaped(
        endpoint,
        req,
        timeout_secs,
        on_text,
        interrupt,
        profile,
        on_event,
        None,
    )
}

/// Anthropic Messages with an optional body hook for proxies (Vertex, Copilot, GitLab, Factory).
#[allow(clippy::too_many_arguments)]
pub(super) fn anthropic_exchange_shaped(
    endpoint: llm::Endpoint<'_>,
    req: &Chat,
    timeout_secs: u64,
    on_text: &mut Option<&mut dyn FnMut(&str) -> bool>,
    interrupt: Arc<AtomicBool>,
    profile: Option<&llm::profiles::ModelProfile>,
    on_event: &mut dyn FnMut(&llm::StreamEvent) -> bool,
    shape: Option<llm::transports::AnthropicShape<'_>>,
) -> Result<Reply> {
    let llm::Endpoint {
        url,
        auth: api_key,
        model,
        headers,
    } = endpoint;
    if let Some(key) = api_key {
        ensure!(
            !key.is_empty() && key.bytes().all(|b| b.is_ascii_graphic()),
            "api key is empty or contains characters that are not allowed in an HTTP header"
        );
    }
    let claude_code_oauth = api_key.is_some_and(llm::anthropic::subscription_token);
    let replay_scope = llm::model_config::native_replay_scope(
        "anthropic-compaction",
        url,
        Some(model),
        None,
        api_key,
        headers,
    );
    validate_anthropic_compaction_scope(req, &replay_scope, model)?;
    let origin = llm::host_of(url);
    let req = &*anthropic_replayable_history(req, origin.as_deref());
    // Deferred tools only where this exact URL and model support them; otherwise the plain set.
    // A request without deferred tools references none, so it is sent plain.
    let mut deferring = llm::anthropic::tool_exposure(url, model, shape.is_some())
        == llm::tool_offer::Exposure::Deferred
        && req
            .tools
            .iter()
            .any(|tool| llm::tool_offer::mark_of(tool).deferred);
    let mut offered = llm::tool_offer::normalize(
        req,
        if deferring {
            llm::tool_offer::Exposure::Deferred
        } else {
            llm::tool_offer::Exposure::Plain
        },
    );
    deferring &= offered
        .tools
        .iter()
        .any(|tool| llm::tool_offer::mark_of(tool).deferred);
    let streaming = on_text.is_some();
    let build_body = |req: &Chat| -> Result<serde_json::Value> {
        let mut body = anthropic_request_body(model, req, claude_code_oauth, profile)?;
        body["stream"] = serde_json::json!(streaming);
        // Fine-grained inputs prevent large code parameters from looking like idle streams.
        // Keep the definitions identical on nonstreaming/cache-warm requests too; only `stream`
        // selects SSE. Proxies retain their existing wire contract.
        if shape.is_none()
            && llm::anthropic::first_party(url)
            && let Some(tools) = body
                .get_mut("tools")
                .and_then(serde_json::Value::as_array_mut)
        {
            for tool in tools {
                tool["eager_input_streaming"] = serde_json::json!(true);
            }
        }
        if llm::host_of(url).as_deref() == Some("api.anthropic.com") {
            request_thinking_summaries(model, &mut body);
        }
        if !streaming && llm::usage::transport_purpose() == Some(llm::usage::Purpose::CacheWarm) {
            prewarm_body(&mut body);
        }
        Ok(body)
    };
    let mut body = build_body(&offered)?;
    // Cache markers depend on the rung the endpoint last accepted, so each attempt rebuilds them.
    let official_oauth =
        claude_code_oauth && llm::host_of(url).as_deref() == Some("api.anthropic.com");
    let ttl_applies = llm::anthropic_cache::ttl_applies(profile, official_oauth);
    let mut cache_level = llm::anthropic_cache::latched(url, model);
    let use_proxy = !llm::host_of(url).is_some_and(|host| llm::is_local_host(&host));
    // Native Anthropic endpoints have no managed local worker to wait for,
    // even when reached through a loopback proxy. Bound first-event silence too.
    let patience = streaming.then(|| llm::Patience::for_stream(timeout_secs, false));
    let native_compaction = req
        .messages
        .iter()
        .any(|m| m["dial_anthropic_compaction"].is_object());
    let key_scope = api_key.map(anthropic_key_scope);
    let mut fast = profile.is_some_and(|p| p.request_tiers.anthropic_fast(&p.provider))
        && !key_scope
            .as_ref()
            .is_some_and(|scope| FAST_MODE_REJECTED.lock().contains(scope));
    // The 1M-context beta is API-key only; subscription OAuth never advertises it.
    let context_1m = !claude_code_oauth
        && api_key.is_some()
        && profile.is_some_and(|p| p.request_tiers.extended_context);
    let mut response = loop {
        let mut request = llm::agent_with(
            timeout_secs,
            use_proxy,
            Some(interrupt.clone()),
            patience.clone(),
        )
        .post(url)
        .header("anthropic-version", "2023-06-01");
        if streaming {
            request = request.header("Accept", "text/event-stream");
        }
        let mut auth_headers = api_key
            .map(|key| llm::anthropic::auth_headers(url, key))
            .transpose()?
            .unwrap_or_default();
        let mut betas: Vec<&str> = Vec::new();
        if native_compaction {
            betas.push("compact-2026-09-04");
        }
        if fast {
            betas.push("fast-mode-2026-02-01");
        }
        if context_1m {
            betas.push("context-1m-2025-08-07");
        }
        if !betas.is_empty() {
            if let Some((_, beta)) = auth_headers
                .iter_mut()
                .find(|(name, _)| name.eq_ignore_ascii_case("anthropic-beta"))
            {
                for extra in &betas {
                    beta.push(',');
                    beta.push_str(extra);
                }
            } else {
                auth_headers.push(("anthropic-beta", betas.join(",")));
            }
        }
        for (name, value) in auth_headers {
            request = request.header(name, value);
        }
        ensure!(
            !claude_code_oauth || headers.is_empty(),
            "Claude subscription does not permit custom request headers"
        );
        for (name, value) in headers {
            request = request.header(*name, llm::model_config::private_header_value(value)?);
        }
        // Mutations happen on a per-attempt copy, so a speed retry never re-attests a sent body.
        let mut wire = body.clone();
        llm::anthropic_cache::apply(&mut wire, profile, official_oauth, cache_level);
        if let Some(shape) = shape {
            shape(&mut wire)?;
        }
        if fast {
            wire["speed"] = serde_json::json!("fast");
        }
        if claude_code_oauth {
            // Attest after all body mutations, so the fingerprint covers the wire payload.
            attest_claude_code_body(&mut wire)?;
        }
        llm::usage::transport_attempt()?;
        // Compact JSON: ureq's send_json pretty-prints and the indentation is billed as prompt tokens.
        let bytes = serde_json::to_vec(&wire)?;
        llm::wire::record_value(&bytes, &wire, "http");
        let mut response = request
            .header("Content-Type", "application/json")
            .send(&bytes)
            .map_err(|error| llm::transport_error(error, url, api_key))?;
        let status = response.status().as_u16();
        if (200..300).contains(&status) {
            break response;
        }
        let retry_after = llm::retry::server_delay(response.headers());
        let bytes = llm::read_bounded(response.body_mut().as_reader(), llm::ERROR_EXCERPT_BYTES)
            .context("reading Anthropic error response")?;
        if fast && fast_mode_rejected(status, &bytes.data) {
            // This account refused fast mode: remember it for the process and resend once without it.
            if let Some(scope) = &key_scope {
                FAST_MODE_REJECTED.lock().insert(scope.clone());
            }
            fast = false;
            continue;
        }
        // The endpoint refused deferred tools or tool references: remember it for the process
        // and resend the plain callable set once, as routes without deferral always send.
        if deferring && llm::anthropic::deferral_rejected(status, &bytes.data) {
            llm::anthropic::refuse_deferral(url, model);
            deferring = false;
            offered = std::borrow::Cow::Owned(
                llm::tool_offer::normalize(&offered, llm::tool_offer::Exposure::Plain).into_owned(),
            );
            body = build_body(&offered)?;
            continue;
        }
        // The endpoint refused cache markers: latch the next narrower rung and resend once.
        if let Some(narrower) = cache_level.narrower(ttl_applies)
            && llm::anthropic_cache::refused(status, &bytes.data)
        {
            llm::anthropic_cache::latch(url, model, narrower);
            cache_level = narrower;
            continue;
        }
        // Classify from the real body (quota wording turns 401/403 into QuotaExhausted); only the
        // displayed excerpt is replaced, so no echoed request or credential reaches the user.
        if matches!(status, 401 | 403) {
            let mut error = llm::http_error(status, &bytes, api_key, retry_after);
            if let Some(http) = error.downcast_mut::<llm::HttpError>() {
                http.excerpt = "check ANTHROPIC_API_KEY or sign in through /providers".into();
            }
            return Err(error);
        }
        return Err(llm::http_error(status, &bytes, api_key, retry_after));
    };
    let is_sse = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.to_ascii_lowercase().contains("text/event-stream"));
    if is_sse {
        let mut accumulator = if claude_code_oauth {
            llm::anthropic::Accumulator::for_claude_code()
        } else {
            llm::anthropic::Accumulator::default()
        };
        let mut forward = |piece: &str| match on_text {
            Some(callback) => callback(piece),
            None => true,
        };
        let patience = patience.unwrap_or_else(|| llm::Patience::for_stream(timeout_secs, false));
        let mut progress = llm::anthropic::ReplyProgress::default();
        llm::stream::read_events_with_progress(
            response.body_mut().as_reader(),
            llm::MAX_STREAM_BYTES,
            llm::stream::MAX_LINE_BYTES,
            patience,
            |data| progress.advances(data),
            |data| accumulator.feed(data, &mut forward, on_event),
        )
        .map_err(|error| {
            if error.downcast_ref::<llm::stream::StalledStream>().is_some() {
                anyhow::Error::new(llm::stream::IncompleteStream("incomplete Anthropic stream"))
                    .context(progress.stall_detail())
            } else {
                llm::response_error(error, api_key)
            }
        })?;
        let mut reply = accumulator
            .finish()
            .map_err(|error| llm::response_error(error, api_key))?;
        reply.cache_warm_tier = llm::anthropic_cache::tier(profile, official_oauth, cache_level);
        if claude_code_oauth {
            for call in &mut reply.tool_calls {
                if let Some(name) = call.name.strip_prefix('_') {
                    call.name = name.to_owned();
                }
            }
        }
        reply.provider_origin = origin;
        return Ok(reply);
    }
    let mut bytes = Vec::new();
    response
        .body_mut()
        .as_reader()
        .take((llm::MAX_RESPONSE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .context("reading Anthropic response")?;
    ensure!(
        bytes.len() <= llm::MAX_RESPONSE_BYTES,
        "Anthropic response exceeds {} bytes",
        llm::MAX_RESPONSE_BYTES
    );
    let mut reply =
        anthropic_reply(&serde_json::from_slice(&bytes).context("invalid Anthropic response")?)?;
    reply.cache_warm_tier = llm::anthropic_cache::tier(profile, official_oauth, cache_level);
    if claude_code_oauth {
        for call in &mut reply.tool_calls {
            if let Some(name) = call.name.strip_prefix('_') {
                call.name = name.to_owned();
            }
        }
    }
    if !reply.reasoning.is_empty()
        && !on_event(&llm::StreamEvent::Reasoning(reply.reasoning.clone()))
    {
        return Err(llm::Interrupted.into());
    }
    if !reply.text.is_empty()
        && let Some(callback) = on_text
        && !callback(&reply.text)
    {
        return Err(llm::Interrupted.into());
    }
    reply.provider_origin = origin;
    Ok(reply)
}

/// Opaque Anthropic content (signed thinking, server tool blocks) replays only to the host that
/// produced it. Several providers speak the Anthropic protocol; their signatures are not valid on
/// each other's APIs, so a turn from another origin is sent as its portable text and tool calls.
/// Messages stored before origins were recorded keep replaying natively, as before.
fn anthropic_replayable_history<'a>(
    req: &'a Chat,
    origin: Option<&str>,
) -> std::borrow::Cow<'a, Chat> {
    let foreign = |message: &serde_json::Value| {
        message["dial_provider_content"].is_array()
            && message["dial_provider_origin"]
                .as_str()
                .is_some_and(|stored| Some(stored) != origin)
    };
    if !req.messages.iter().any(foreign) {
        return std::borrow::Cow::Borrowed(req);
    }
    let mut portable = req.clone();
    for message in &mut portable.messages {
        if foreign(message)
            && let Some(object) = message.as_object_mut()
        {
            object.remove("dial_provider_content");
            object.remove("dial_provider_origin");
        }
    }
    std::borrow::Cow::Owned(portable)
}

#[cfg(test)]
fn anthropic_request(model: &str, req: &Chat) -> Result<serde_json::Value> {
    anthropic_request_variant(model, req, false)
}

/// Native blocks retain their order (including signed thinking and tool use). The portable
/// assistant text is the concatenation of its text blocks, not a replacement for each one.
fn repair_anthropic_text(blocks: &mut Vec<serde_json::Value>, message: &serde_json::Value) {
    let missing = |b: &serde_json::Value| b["type"] == "text" && b["text"].is_null();
    let Some(first) = blocks.iter().position(missing) else {
        return;
    };
    let portable = match message["content"].as_str() {
        Some(text) => text,
        None if message["content"].is_null() && message["tool_calls"].is_array() => "",
        _ => return,
    };
    let visible = |blocks: &[serde_json::Value]| -> String {
        blocks
            .iter()
            .filter(|b| b["type"] == "text")
            .filter_map(|b| b["text"].as_str())
            .collect()
    };
    let (before, rest) = blocks.split_at(first);
    let Some(gap) = portable
        .strip_prefix(&visible(before))
        .and_then(|s| s.strip_suffix(&visible(&rest[1..])))
    else {
        return; // Inconsistent copies: let wire validation identify the block, don't guess.
    };
    if gap.is_empty() {
        blocks.retain(|b| !missing(b));
    } else if !rest[1..].iter().any(missing) {
        blocks[first]["text"] = serde_json::json!(gap);
    }
}

fn anthropic_request_variant(
    model: &str,
    req: &Chat,
    claude_code_oauth: bool,
) -> Result<serde_json::Value> {
    use serde_json::{Value, json};
    const CLAUDE_CODE_SYSTEM: &str = "You are Claude Code, Anthropic's official CLI for Claude.";
    let tool_names: std::collections::HashSet<&str> = req
        .tools
        .iter()
        .filter_map(|tool| tool["function"]["name"].as_str())
        .collect();
    let mut system = Vec::new();
    let mut messages = Vec::new();
    for message in &req.messages {
        let before = messages.len();
        match message["role"].as_str().unwrap_or_default() {
            "assistant" if message["dial_anthropic_compaction"].is_object() => {
                let replay = message["dial_anthropic_compaction"]["history"]
                    .as_array()
                    .context("invalid stored Anthropic compaction history")?;
                // The retained tail is the Messages wire form, where plain text stays a string.
                ensure!(
                    replay.iter().all(|m| {
                        matches!(m["role"].as_str(), Some("user" | "assistant"))
                            && (m["content"].is_array()
                                || m["content"].as_str().is_some_and(|text| !text.is_empty()))
                    }),
                    "invalid stored Anthropic native compaction messages"
                );
                messages.extend_from_slice(replay);
            }
            // Responses native replay uses Dial wrappers, not Anthropic content blocks. Old
            // sessions may contain both protocols; fall through to shared text/tool calls for
            // foreign replay data, while keeping Claude's opaque signed blocks unchanged.
            "assistant"
                if message["dial_provider_content"]
                    .as_array()
                    .is_some_and(|blocks| {
                        !blocks.is_empty()
                            && blocks.iter().all(|block| {
                                matches!(
                                    block["type"].as_str(),
                                    Some(
                                        "text"
                                            | "tool_use"
                                            | "server_tool_use"
                                            | "thinking"
                                            | "redacted_thinking"
                                            | "web_search_tool_result"
                                            | "web_fetch_tool_result"
                                            | "code_execution_tool_result"
                                    )
                                )
                            })
                    }) =>
            {
                let mut content = message["dial_provider_content"].as_array().unwrap().clone();
                repair_anthropic_text(&mut content, message);
                if content.is_empty() {
                    continue;
                }
                if claude_code_oauth {
                    for block in &mut content {
                        if block["type"] == "tool_use"
                            && let Some(name) =
                                block["name"].as_str().filter(|name| !name.starts_with('_'))
                        {
                            block["name"] = json!(format!("_{name}"));
                        }
                    }
                }
                messages.push(json!({"role":"assistant","content":content}));
            }
            "system" | "developer" => {
                if let Some(text) = message["content"].as_str() {
                    // Request-local guidance must not enter the cached system prefix.
                    if message["dial_transient"] == true {
                        messages.push(json!({"role":"user","content":text}));
                    } else {
                        system.push((llm::prompt::band(message), text.to_owned()));
                    }
                }
            }
            "tool" => {
                // A result that made deferred tools visible returns their `tool_reference`
                // blocks, which the API expands inline; only `Exposure::Deferred` keeps them.
                let references = llm::tool_offer::references(message);
                let content = if !references.is_empty()
                    && references.iter().all(|name| tool_names.contains(name))
                {
                    Value::Array(
                        references
                            .iter()
                            .map(|name| {
                                let name = if claude_code_oauth {
                                    format!("_{name}")
                                } else {
                                    (*name).to_owned()
                                };
                                json!({"type":"tool_reference","tool_name":name})
                            })
                            .collect(),
                    )
                } else {
                    message["content"].clone()
                };
                let mut block = json!({
                    "type":"tool_result","tool_use_id":message["tool_call_id"],"content":content
                });
                if message["is_error"] == true {
                    block["is_error"] = json!(true);
                }
                // Results of one parallel batch share a single user message: one message per
                // result teaches Claude to stop issuing parallel tool calls.
                let batch = messages.last_mut().filter(|last: &&mut Value| {
                    message["dial_transient"] != true
                        && last["role"] == "user"
                        && last["content"].as_array().is_some_and(|blocks| {
                            blocks.iter().all(|block| block["type"] == "tool_result")
                        })
                });
                match batch.and_then(|last| last["content"].as_array_mut()) {
                    Some(blocks) => blocks.push(block),
                    None => messages.push(json!({"role":"user","content":[block]})),
                }
            }
            "assistant" if message["tool_calls"].is_array() => {
                let mut content = Vec::new();
                if let Some(text) = message["content"].as_str().filter(|text| !text.is_empty()) {
                    content.push(json!({"type":"text","text":text}));
                }
                for call in message["tool_calls"].as_array().into_iter().flatten() {
                    let raw = &call["function"]["arguments"];
                    let parsed: Value = match raw {
                        Value::String(text) => {
                            serde_json::from_str(text).unwrap_or_else(|_| json!({}))
                        }
                        value => value.clone(),
                    };
                    let input = if parsed.is_object() {
                        parsed
                    } else {
                        json!({})
                    };
                    let name = call["function"]["name"].as_str().unwrap_or_default();
                    content.push(json!({"type":"tool_use","id":call["id"],"name":if claude_code_oauth{format!("_{name}")}else{name.to_owned()},"input":input}));
                }
                messages.push(json!({"role":"assistant","content":content}));
            }
            role @ ("user" | "assistant") => {
                let content = llm::images::anthropic_content(&message["content"]);
                // The Messages API rejects empty text blocks and null content.
                if !content.is_null() && !content.as_str().is_some_and(str::is_empty) {
                    messages.push(json!({"role":role,"content":content}));
                }
            }
            _ => {}
        }
        if message["dial_transient"] == true {
            for converted in &mut messages[before..] {
                converted["dial_transient"] = json!(true);
            }
        }
    }
    // Compacted wire history and user content arrays bypass native assistant replay. Check
    // the assembled messages too, without modifying the transcript or exposing its contents.
    for (i, message) in messages.iter().enumerate() {
        for (j, block) in message["content"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            ensure!(
                block["type"] != "text" || block["text"].is_string(),
                "Cannot reconstruct text at messages[{i}].content[{j}]. Start a new chat; the saved transcript is unchanged."
            );
            if block["type"] == "tool_result" {
                for (k, part) in block["content"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .enumerate()
                {
                    ensure!(
                        part["type"] != "text" || part["text"].is_string(),
                        "Cannot reconstruct text at messages[{i}].content[{j}].content[{k}]. Start a new chat; the saved transcript is unchanged."
                    );
                }
            }
        }
    }
    let mut body = json!({"model":model,"max_tokens":req.max_tokens,"messages":messages});
    // One system block per prompt band, in band order, so a change in a later band leaves the
    // earlier blocks byte-identical. `anthropic_cache::apply` anchors the system breakpoint on the
    // last Frozen/Stable block and strips the band tags. Subscription requests keep the billing
    // header and Claude Code identity as their own leading blocks.
    let mut blocks: Vec<(Option<llm::prompt::Band>, String)> = Vec::new();
    for (band, text) in system {
        let band = Some(band);
        match blocks.last_mut() {
            Some((last, joined)) if *last == band => {
                joined.push_str("\n\n");
                joined.push_str(&text);
            }
            _ => blocks.push((band, text)),
        }
    }
    if claude_code_oauth {
        let first_user_message = req
            .messages
            .iter()
            .find(|message| message["role"] == "user")
            .map(|message| {
                if let Some(text) = message["content"].as_str() {
                    text.to_owned()
                } else {
                    message["content"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|block| block["text"].as_str())
                        .collect::<String>()
                }
            })
            .unwrap_or_default();
        // Untagged: the billing block must keep `text` as its first serialized key for the
        // attestation anchor, and both blocks precede every band.
        blocks.insert(0, (None, claude_billing_header(&first_user_message)));
        blocks.insert(1, (None, CLAUDE_CODE_SYSTEM.into()));
    }
    match blocks.as_slice() {
        [] => {}
        // A single cacheable band keeps the plain-string form an unbanded prompt always had.
        [(Some(llm::prompt::Band::Frozen | llm::prompt::Band::Stable), text)] => {
            body["system"] = json!(text);
        }
        _ => {
            body["system"] = json!(
                blocks
                    .iter()
                    .map(|(band, text)| {
                        let mut block = json!({"type":"text","text":text});
                        if let Some(band) = band {
                            block[llm::anthropic_cache::BAND_TAG] = json!(band);
                        }
                        block
                    })
                    .collect::<Vec<_>>()
            );
        }
    }
    if !req.tools.is_empty() {
        body["tools"] = Value::Array(
            req.tools
                .iter()
                .filter_map(|tool| {
                    let function = &tool["function"];
                    function["name"].as_str().map(|name| {
                        let name = if claude_code_oauth {
                            format!("_{name}")
                        } else {
                            name.to_owned()
                        };
                        let mut parameters = function["parameters"].clone();
                        rehydrate_stripped_combinators(&mut parameters);
                        if let Some(root) = parameters.as_object_mut() {
                            // Messages rejects combinators at the schema root. Keep the
                            // property schema on the wire; dispatch still validates actions.
                            for key in ["oneOf", "allOf", "anyOf"] {
                                root.remove(key);
                            }
                        }
                        let mut schema = json!({"name":name,"input_schema":parameters});
                        if let Some(description) = function["description"].as_str() {
                            schema["description"] = json!(description);
                        }
                        // Only `Exposure::Deferred` leaves marks on a Messages request.
                        if llm::tool_offer::mark_of(tool).deferred {
                            schema["defer_loading"] = json!(true);
                        }
                        schema
                    })
                })
                .collect(),
        );
    }
    Ok(body)
}

/// Before stripping root `oneOf`/`anyOf`/`allOf` for Anthropic Messages, fill any factored
/// empty-object (`{}`) property definitions in `parameters["properties"]` with a widened schema
/// derived from the combinator branches so types, enums, and descriptions survive on the wire.
fn rehydrate_stripped_combinators(parameters: &mut serde_json::Value) {
    let Some(root) = parameters.as_object() else {
        return;
    };
    let branches: Vec<serde_json::Value> = ["oneOf", "anyOf", "allOf"]
        .iter()
        .filter_map(|key| root.get(*key).and_then(serde_json::Value::as_array))
        .flatten()
        .cloned()
        .collect();
    if branches.is_empty() {
        return;
    }
    let Some(properties) = parameters
        .get_mut("properties")
        .and_then(serde_json::Value::as_object_mut)
    else {
        return;
    };
    for (key, value) in properties.iter_mut() {
        let needs_fill = value.as_object().is_some_and(|obj| {
            obj.is_empty() || (!obj.contains_key("type") && !obj.contains_key("enum"))
        });
        if !needs_fill {
            continue;
        }
        let candidates: Vec<&serde_json::Value> = branches
            .iter()
            .filter_map(|branch| branch.pointer(&format!("/properties/{key}")))
            .filter(|prop| prop.as_object().is_some_and(|obj| !obj.is_empty()))
            .collect();
        if candidates.is_empty() {
            continue;
        }
        let widened = widen_combinator_property(&candidates);
        if widened.as_object().is_some_and(|obj| !obj.is_empty()) {
            *value = widened;
        }
    }
}

fn widen_combinator_property(candidates: &[&serde_json::Value]) -> serde_json::Value {
    let mut out = serde_json::Map::new();
    let first_type = candidates.first().and_then(|c| c.get("type"));
    let same_type = first_type.is_some() && candidates.iter().all(|c| c.get("type") == first_type);
    if same_type && let Some(kind) = first_type {
        if kind == "array" {
            let item_candidates: Vec<&serde_json::Value> =
                candidates.iter().filter_map(|c| c.get("items")).collect();
            if item_candidates.len() == candidates.len() {
                let widened_items = widen_combinator_property(&item_candidates);
                if widened_items
                    .as_object()
                    .is_some_and(|obj| obj.contains_key("type") || obj.contains_key("enum"))
                {
                    out.insert("type".into(), kind.clone());
                    out.insert("items".into(), widened_items);
                }
            }
        } else {
            out.insert("type".into(), kind.clone());
        }
    }
    if candidates.iter().all(|c| {
        c.get("enum")
            .and_then(serde_json::Value::as_array)
            .is_some()
    }) {
        let mut united = Vec::new();
        for c in candidates {
            if let Some(items) = c.get("enum").and_then(serde_json::Value::as_array) {
                for item in items {
                    if !united.contains(item) {
                        united.push(item.clone());
                    }
                }
            }
        }
        if !united.is_empty() {
            out.insert("enum".into(), serde_json::Value::Array(united));
        }
    }
    let mut descs: Vec<&str> = Vec::new();
    for c in candidates {
        if let Some(desc) = c
            .get("description")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            && !descs
                .iter()
                .any(|existing| *existing == desc || existing.contains(desc))
        {
            descs.push(desc);
        }
    }
    if !descs.is_empty() {
        let mut combined = String::new();
        for desc in descs {
            if combined.is_empty() {
                combined.push_str(desc);
            } else if combined.len() + 3 + desc.len() <= 220 {
                combined.push_str(" | ");
                combined.push_str(desc);
            }
        }
        out.insert("description".into(), serde_json::Value::String(combined));
    }
    serde_json::Value::Object(out)
}

fn validate_anthropic_compaction_scope(req: &Chat, scope: &str, model: &str) -> Result<()> {
    for message in &req.messages {
        ensure!(
            message["dial_compaction_model"].is_null(),
            "Responses compaction state cannot be replayed through Anthropic; start a clean chat or explicitly compact to a portable summary"
        );
        if let Some(native) = message["dial_anthropic_compaction"].as_object() {
            ensure!(
                native.get("scope").and_then(serde_json::Value::as_str) == Some(scope)
                    && native.get("model").and_then(serde_json::Value::as_str) == Some(model),
                "Anthropic compaction state belongs to another model/account/endpoint; start a clean chat"
            );
        }
    }
    Ok(())
}

/// Key scopes (SHA-256 hex of the API key, never the key) whose account refused `speed:"fast"`.
static FAST_MODE_REJECTED: std::sync::LazyLock<
    parking_lot::Mutex<std::collections::HashSet<String>>,
> = std::sync::LazyLock::new(|| parking_lot::Mutex::new(std::collections::HashSet::new()));

fn anthropic_key_scope(key: &str) -> String {
    format!(
        "{:x}",
        <sha2::Sha256 as sha2::Digest>::digest(key.as_bytes())
    )
}

/// Fast-mode rejection: a 400 `invalid_request_error` that names the `speed`
/// parameter as not supported, or a 429 rate-limit error about fast-mode entitlement.
fn fast_mode_rejected(status: u16, body: &[u8]) -> bool {
    let text = String::from_utf8_lossy(body).to_ascii_lowercase();
    match status {
        400 => {
            text.contains("invalid_request_error")
                && text.contains("not support")
                && text
                    .split(|c: char| !(c.is_alphanumeric() || c == '_'))
                    .any(|word| word == "speed")
        }
        429 => text.contains("rate_limit_error") && text.contains("fast mode"),
        _ => false,
    }
}

/// Secret-free effective native Messages controls, built by the actual transport body builder.
pub fn anthropic_request_controls(
    model: &str,
    req: &Chat,
    profile: Option<&llm::profiles::ModelProfile>,
) -> Result<serde_json::Value> {
    let body = anthropic_request_body(model, req, false, profile)?;
    let mut controls = serde_json::json!({"model":model});
    for key in [
        "thinking",
        "output_config",
        "max_tokens",
        "temperature",
        "top_p",
    ] {
        if let Some(value) = body.get(key) {
            controls[key] = value.clone();
        }
    }
    Ok(controls)
}

fn anthropic_request_body(
    model: &str,
    req: &Chat,
    oauth: bool,
    profile: Option<&llm::profiles::ModelProfile>,
) -> Result<serde_json::Value> {
    let mut body = anthropic_request_variant(model, req, oauth)?;
    // Claude thinks by default: a profile that leaves `thinking` unset gets the catalog's mode for
    // this exact model (adaptive where documented, otherwise a bounded budget). `thinking = false`
    // or an unknown model keeps the provider default. Thinking excludes temperature and top_p.
    let default_thinking = profile
        .is_none_or(|p| p.thinking.is_none() && p.top_p.is_none())
        .then(|| {
            llm::profiles::default_anthropic_thinking(model).or_else(|| {
                profile.map(|p| p.capabilities.reasoning).filter(|api| {
                    matches!(
                        api,
                        llm::profiles::ReasoningApi::AnthropicAdaptive
                            | llm::profiles::ReasoningApi::AnthropicBudget
                    )
                })
            })
        })
        .flatten()
        .and_then(|api| match api {
            llm::profiles::ReasoningApi::AnthropicAdaptive => {
                Some(serde_json::json!({"type":"adaptive"}))
            }
            _ => llm::profiles::default_thinking_budget(req.max_tokens)
                .map(|budget| serde_json::json!({"type":"enabled","budget_tokens":budget})),
        });
    if let Some(thinking) = &default_thinking {
        body["thinking"] = thinking.clone();
    }
    if let Some(profile) = profile {
        profile.validate_request(req, true)?;
        if profile.capabilities.temperature
            && profile.thinking != Some(true)
            && default_thinking.is_none()
        {
            body["temperature"] = serde_json::json!(profile.temperature.unwrap_or(req.temperature));
        }
        if let Some(p) = profile.top_p {
            body["top_p"] = serde_json::json!(p);
        }
        if let Some(thinking) = profile.thinking {
            body["thinking"] = if !thinking {
                serde_json::json!({"type":"disabled"})
            } else if profile.capabilities.reasoning
                == llm::profiles::ReasoningApi::AnthropicAdaptive
            {
                serde_json::json!({"type":"adaptive"})
            } else {
                serde_json::json!({"type":"enabled","budget_tokens":profile.thinking_budget})
            };
        }
        if let Some(effort) = profile.reasoning_effort {
            body["output_config"] = serde_json::json!({"effort":effort.as_str()});
        }
        if !req.tools.is_empty()
            && let Some(parallel) = profile.capabilities.parallel_tool_calls
        {
            body["tool_choice"] =
                serde_json::json!({"type":"auto","disable_parallel_tool_use":!parallel});
        }
        if profile.force_tool_choice_none && !req.tools.is_empty() {
            body["tool_choice"] = serde_json::json!({"type":"none"});
        }
        if profile.capabilities.strict_tools {
            for tool in body
                .get_mut("tools")
                .and_then(serde_json::Value::as_array_mut)
                .into_iter()
                .flatten()
            {
                if let Some(parameters) = crate::llm::reliability::strict_tool_parameters(
                    tool["name"].as_str().unwrap_or_default(),
                    &tool["input_schema"],
                ) {
                    tool["input_schema"] = parameters;
                    tool["strict"] = serde_json::json!(true);
                }
            }
        }
    }
    apply_anthropic_model_facts(model, &mut body);
    Ok(body)
}

/// Rewrites controls the exact model's catalog record documents as rejected: sampling parameters
/// where they were removed, and a disabled-thinking request where `{type: "disabled"}` is refused.
/// Thinking off then becomes `between_tools`, or no `thinking` with low effort, per the record.
fn apply_anthropic_model_facts(model: &str, body: &mut serde_json::Value) {
    use llm::catalog::ModelFact;
    let Some(record) = llm::catalog::bundled_model("anthropic", model) else {
        return;
    };
    let Some(object) = body.as_object_mut() else {
        return;
    };
    if record.has(ModelFact::NoSampling) {
        for key in ["temperature", "top_p", "top_k"] {
            object.remove(key);
        }
    }
    let disabled = object
        .get("thinking")
        .is_some_and(|thinking| thinking["type"] == "disabled");
    if !disabled {
        return;
    }
    let effort = object
        .get("output_config")
        .and_then(|config| config["effort"].as_str())
        .map(str::to_owned);
    // `between_tools` and capped disabled thinking are accepted only at effort `high` or below.
    let cap_effort = |object: &mut serde_json::Map<String, serde_json::Value>| {
        if matches!(effort.as_deref(), Some("xhigh" | "max")) {
            object["output_config"]["effort"] = serde_json::json!("high");
        }
    };
    if record.has(ModelFact::ThinkingAlwaysOn) {
        object.remove("thinking");
        if effort.is_none() {
            let config = object
                .entry("output_config")
                .or_insert_with(|| serde_json::json!({}));
            config["effort"] = serde_json::json!("low");
        }
    } else if record.has(ModelFact::ThinkingOffBetweenTools) {
        object.insert(
            "thinking".into(),
            serde_json::json!({"type":"between_tools"}),
        );
        cap_effort(object);
    } else if record.has(ModelFact::ThinkingOffUpToHigh) {
        cap_effort(object);
    }
}

/// A cache-warming replay uses the documented pre-warm form: `max_tokens: 0` runs prefill only,
/// reading (and refreshing) the cached prefix and generating nothing. The replay is built exactly
/// like the live request, so `thinking`, effort and tools match its prefix. Budget thinking
/// (`type: "enabled"`) is rejected with `max_tokens: 0` and is dropped; such a replay can refresh
/// only the tools and system entries. Streaming is also rejected, so callers replay unstreamed.
fn prewarm_body(body: &mut serde_json::Value) {
    body["max_tokens"] = serde_json::json!(0);
    if let Some(object) = body.as_object_mut()
        && object
            .get("thinking")
            .is_some_and(|thinking| thinking["type"] == "enabled")
    {
        object.remove("thinking");
    }
}

/// First-party Messages: ask for readable thinking summaries where the exact model omits thinking
/// text by default, so a long thinking phase streams progress instead of empty blocks.
fn request_thinking_summaries(model: &str, body: &mut serde_json::Value) {
    let summarized = llm::catalog::bundled_model("anthropic", model)
        .is_some_and(|record| record.has(llm::catalog::ModelFact::SummarizedThinking));
    if summarized
        && let Some(thinking) = body
            .get_mut("thinking")
            .and_then(serde_json::Value::as_object_mut)
        && thinking.get("type").and_then(serde_json::Value::as_str) == Some("adaptive")
    {
        thinking
            .entry("display")
            .or_insert_with(|| serde_json::json!("summarized"));
    }
}

use super::anthropic::{
    BILLING_SALT, CCH_PLACEHOLDER, CCH_SEED, CLAUDE_BILLING_PREFIX, CLAUDE_CODE_VERSION,
};

fn claude_billing_header(first_user_message: &str) -> String {
    use sha2::Digest;
    let chars: Vec<u16> = first_user_message.encode_utf16().collect();
    let key: String = [4, 7, 20]
        .into_iter()
        .map(|index| {
            chars
                .get(index)
                .and_then(|unit| char::from_u32(u32::from(*unit)))
                .unwrap_or('\u{fffd}')
        })
        .collect();
    let suffix = format!(
        "{:x}",
        sha2::Sha256::digest(format!("{BILLING_SALT}{key}{CLAUDE_CODE_VERSION}").as_bytes())
    );
    format!(
        "{CLAUDE_BILLING_PREFIX} cc_version={CLAUDE_CODE_VERSION}.{}; cc_entrypoint=cli; {CCH_PLACEHOLDER};",
        &suffix[..3]
    )
}

fn xxhash64(bytes: &[u8], seed: u64) -> u64 {
    const P1: u64 = 0x9e3779b185ebca87;
    const P2: u64 = 0xc2b2ae3d27d4eb4f;
    const P3: u64 = 0x165667b19e3779f9;
    const P4: u64 = 0x85ebca77c2b2ae63;
    const P5: u64 = 0x27d4eb2f165667c5;
    fn round(acc: u64, input: u64) -> u64 {
        acc.wrapping_add(input.wrapping_mul(P2))
            .rotate_left(31)
            .wrapping_mul(P1)
    }
    let mut offset = 0;
    let mut hash;
    if bytes.len() >= 32 {
        let mut v1 = seed.wrapping_add(P1).wrapping_add(P2);
        let mut v2 = seed.wrapping_add(P2);
        let mut v3 = seed;
        let mut v4 = seed.wrapping_sub(P1);
        while offset <= bytes.len() - 32 {
            v1 = round(
                v1,
                u64::from_le_bytes(bytes[offset..offset + 8].try_into().unwrap()),
            );
            v2 = round(
                v2,
                u64::from_le_bytes(bytes[offset + 8..offset + 16].try_into().unwrap()),
            );
            v3 = round(
                v3,
                u64::from_le_bytes(bytes[offset + 16..offset + 24].try_into().unwrap()),
            );
            v4 = round(
                v4,
                u64::from_le_bytes(bytes[offset + 24..offset + 32].try_into().unwrap()),
            );
            offset += 32;
        }
        hash = v1
            .rotate_left(1)
            .wrapping_add(v2.rotate_left(7))
            .wrapping_add(v3.rotate_left(12))
            .wrapping_add(v4.rotate_left(18));
        for value in [v1, v2, v3, v4] {
            let merged = round(0, value);
            hash = (hash ^ merged).wrapping_mul(P1).wrapping_add(P4);
        }
    } else {
        hash = seed.wrapping_add(P5);
    }
    hash = hash.wrapping_add(bytes.len() as u64);
    while offset + 8 <= bytes.len() {
        hash = (hash
            ^ round(
                0,
                u64::from_le_bytes(bytes[offset..offset + 8].try_into().unwrap()),
            ))
        .rotate_left(27)
        .wrapping_mul(P1)
        .wrapping_add(P4);
        offset += 8;
    }
    if offset + 4 <= bytes.len() {
        hash = (hash
            ^ (u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap()) as u64)
                .wrapping_mul(P1))
        .rotate_left(23)
        .wrapping_mul(P2)
        .wrapping_add(P3);
        offset += 4;
    }
    while offset < bytes.len() {
        hash = (hash ^ (bytes[offset] as u64).wrapping_mul(P5))
            .rotate_left(11)
            .wrapping_mul(P1);
        offset += 1;
    }
    hash ^= hash >> 33;
    hash = hash.wrapping_mul(P2);
    hash ^= hash >> 29;
    hash = hash.wrapping_mul(P3);
    hash ^ (hash >> 32)
}

fn attest_claude_code_body(body: &mut serde_json::Value) -> Result<()> {
    let mut bytes = serde_json::to_vec(body)?;
    let marker = format!("\"system\":[{{\"text\":\"{CLAUDE_BILLING_PREFIX}");
    let Some(start) = bytes
        .windows(marker.len())
        .position(|window| window == marker.as_bytes())
    else {
        return Ok(());
    };
    let search_start = start + marker.len();
    let search_end = (search_start + 150).min(bytes.len());
    let Some(relative) = bytes[search_start..search_end]
        .windows(CCH_PLACEHOLDER.len())
        .position(|window| window == CCH_PLACEHOLDER.as_bytes())
    else {
        bail!("Claude billing attestation placeholder is not anchored to the system header");
    };
    let index = search_start + relative + "cch=".len();
    let attestation = format!("{:05x}", xxhash64(&bytes, CCH_SEED) & 0xfffff);
    bytes[index..index + 5].copy_from_slice(attestation.as_bytes());
    *body = serde_json::from_slice(&bytes).context("encoding Claude billing attestation")?;
    Ok(())
}

/// Anthropic prompt-cache writes from a Messages `usage` object: `(total, 5m, 1h)`. The split is
/// `usage.cache_creation.ephemeral_{5m,1h}_input_tokens`; a bucket the provider did not report is
/// `None`, never zero. The total is `cache_creation_input_tokens`, or the sum of the reported
/// buckets when only the split is present.
pub(super) fn anthropic_cache_writes(
    usage: &serde_json::Value,
) -> (Option<u64>, Option<u64>, Option<u64>) {
    let split = usage.get("cache_creation").filter(|v| v.is_object());
    let five_minute = split.and_then(|s| s["ephemeral_5m_input_tokens"].as_u64());
    let one_hour = split.and_then(|s| s["ephemeral_1h_input_tokens"].as_u64());
    let total = usage["cache_creation_input_tokens"].as_u64().or_else(|| {
        (five_minute.is_some() || one_hour.is_some()).then(|| {
            five_minute
                .unwrap_or(0)
                .saturating_add(one_hour.unwrap_or(0))
        })
    });
    (total, five_minute, one_hour)
}

pub(super) fn anthropic_usage_snapshot(usage: &serde_json::Value) -> llm::usage::Snapshot {
    let cache_read = usage["cache_read_input_tokens"].as_u64();
    let cache_write = anthropic_cache_writes(usage).0;
    llm::usage::Snapshot {
        input: usage["input_tokens"].as_u64().and_then(|input| {
            input
                .checked_add(cache_read.unwrap_or(0))?
                .checked_add(cache_write.unwrap_or(0))
        }),
        output: usage["output_tokens"].as_u64(),
        cache_read,
        cache_write,
        ..Default::default()
    }
}

pub(super) fn anthropic_reply(value: &serde_json::Value) -> Result<Reply> {
    use serde_json::Value;
    let (cache_writes, cache_writes_5m, cache_writes_1h) =
        anthropic_cache_writes(value.get("usage").unwrap_or(&Value::Null));
    let usage = anthropic_usage_snapshot(&value["usage"]);
    let mut text = String::new();
    let mut reasoning = String::new();
    let mut tool_calls = Vec::new();
    let content = value["content"]
        .as_array()
        .context("Anthropic response content is not an array")?;
    ensure!(
        content.len() <= 128,
        "Anthropic response carries too many content blocks"
    );
    for block in content {
        match block["type"].as_str().unwrap_or_default() {
            "text" => text.push_str(block["text"].as_str().unwrap_or_default()),
            "thinking" => reasoning.push_str(block["thinking"].as_str().unwrap_or_default()),
            "tool_use" => tool_calls.push(crate::llm::ToolCall {
                id: block["id"].as_str().unwrap_or_default().to_owned(),
                name: block["name"].as_str().unwrap_or_default().to_owned(),
                arguments: match &block["input"] {
                    input @ (Value::Object(_) | Value::String(_)) => input.clone(),
                    _ => Value::Null,
                },
                malformed_arguments: !block["input"].is_object(),
            }),
            _ => {}
        }
    }
    let mut ids = std::collections::BTreeSet::new();
    for call in &tool_calls {
        ensure!(
            !call.id.is_empty() && ids.insert(&call.id),
            "Anthropic tool call has missing or duplicate id"
        );
    }
    let reason = value["stop_reason"].as_str().unwrap_or("stop");
    // `refusal` and `pause_turn` stay distinct finish reasons (see `Reply::provider_stop`); only the
    // classifier's bounded category label is kept, never its explanation text.
    let refusal_category = (reason == "refusal")
        .then(|| {
            value
                .pointer("/stop_details/category")
                .and_then(Value::as_str)
        })
        .flatten()
        .filter(|category| {
            !category.is_empty()
                && category.len() <= 64
                && category
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        })
        .map(str::to_owned);
    Ok(Reply {
        text,
        tool_calls,
        finish_reason: match reason {
            "tool_use" => "tool_calls",
            "end_turn" | "stop_sequence" => "stop",
            "max_tokens" | "model_context_window_exceeded" => "length",
            other => other,
        }
        .into(),
        prompt_tokens: usage.input,
        completion_tokens: usage.output,
        reasoning,
        cached_prompt_tokens: value
            .pointer("/usage/cache_read_input_tokens")
            .and_then(Value::as_u64),
        cache_creation_tokens: cache_writes,
        cache_creation_5m_tokens: cache_writes_5m,
        cache_creation_1h_tokens: cache_writes_1h,
        provider_content: value["content"].as_array().cloned().unwrap_or_default(),
        refusal_category,
        ..Default::default()
    })
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod real_server;

#[cfg(test)]
mod chatgpt_tests;
