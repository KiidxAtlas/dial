//! Native compaction transport. Native success requires real provider state, never a text fallback.
use super::{Backend, ProviderKind, anthropic_url, attest_claude_code_body, endpoint_url};
use crate::{
    config::compaction::NativeCompactionCapability,
    llm::{self, Chat, Reply},
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

pub struct NativeCompactionReply {
    pub summary: String,
    pub prefix: Vec<Value>,
    pub reply: Reply,
    pub retained_messages: usize,
    pub notices: Vec<String>,
}

/// One native compaction request: the chat snapshot and how its summary is shaped.
#[derive(Clone, Copy)]
pub struct NativeCompactionRequest<'a> {
    pub request: &'a Chat,
    pub capability: Option<NativeCompactionCapability>,
    pub streaming_v2: bool,
    pub retained_user_budget: u32,
    pub first_kept: usize,
    pub instructions: &'a str,
}

/// A one-request, untrusted user note. Never eligible for native retained conversation.
pub(in crate::llm) fn supplemental_context(message: &Value) -> Option<&str> {
    (message["dial_compaction_context"] == true
        && message["dial_transient"] == true
        && message["role"] == "user")
        .then(|| message["content"].as_str())
        .flatten()
}
impl Backend {
    /// Preserve the controls selected for the actual projected request during native maintenance.
    pub fn compaction_profile(&self) -> Option<&llm::profiles::ModelProfile> {
        self.next_profile.as_ref().or(self.profile.as_ref())
    }
    /// Apply the summary budget only where the transport accepts output-token overrides.
    /// Keep explicit profile settings intact so unsupported user overrides still fail validation.
    pub fn compaction_summary_profile(
        &self,
        max_tokens: u32,
    ) -> Option<llm::profiles::ModelProfile> {
        self.bounded_request_profile(None, max_tokens)
    }

    /// Request controls for a summary written over the live request prefix (Soft or Handoff).
    /// OpenAI-protocol routes force `tool_choice: none` (`compaction_handoff_profile`). Anthropic
    /// Messages keeps the live turn's own `tool_choice`: a different `tool_choice` invalidates the
    /// cached messages, which are the prefix this request exists to read. The appended instruction
    /// asks for no tool call, and a reply that calls one is rejected like any unusable summary.
    /// Call only after `supports_live_handoff` returned `true`.
    pub fn live_summary_profile(&self, max_tokens: u32) -> llm::profiles::ModelProfile {
        let mut profile = self.compaction_handoff_profile(max_tokens);
        if self.compaction_anthropic_family() {
            profile.force_tool_choice_none = false;
        }
        profile
    }

    /// Internal auxiliary budgets must not become unsupported subscription overrides.
    /// Explicit profile controls remain intact so transport validation still reports them.
    pub fn bounded_request_profile(
        &self,
        selected: Option<&llm::profiles::ModelProfile>,
        max_tokens: u32,
    ) -> Option<llm::profiles::ModelProfile> {
        let mut profile = selected.or(self.compaction_profile()).cloned()?;
        if max_tokens > 0 && !matches!(self.kind, ProviderKind::ChatGpt { .. }) {
            profile.max_tokens = Some(
                profile
                    .max_tokens
                    .filter(|cap| *cap > 0)
                    .map_or(max_tokens, |cap| cap.min(max_tokens)),
            );
        }
        Some(profile)
    }
    /// Expand exactly the same verified image packets as ordinary generation, before selecting a cut.
    pub fn prepare_compaction_request(
        &self,
        request: &Chat,
        notice: &mut dyn FnMut(&str),
    ) -> Option<Chat> {
        let media = llm::media::prepare(
            request,
            self.media_input_for(self.compaction_profile()),
            notice,
        );
        let request = media.as_ref().unwrap_or(request);
        llm::images::prepare_for_target(
            request,
            self.image_input_for(self.compaction_profile()),
            self.snapcompact_image_detail(),
            &self.image_notices,
            notice,
        )
        .or(media)
    }
    pub fn compaction_anthropic_family(&self) -> bool {
        matches!(
            self.compaction_snapcompact_family(),
            crate::config::snapcompact::SnapcompactFamily::Anthropic
        )
    }
    /// The declared wire family controls image hints; model lineage controls typography.
    pub fn compaction_snapcompact_family(&self) -> crate::config::snapcompact::SnapcompactFamily {
        use crate::config::snapcompact::SnapcompactFamily as Family;
        use llm::model_config::ApiProtocol;
        let protocol = match self.kind {
            ProviderKind::ChatGpt { .. } => ApiProtocol::Responses,
            ProviderKind::AnthropicSubscription { .. } => ApiProtocol::Anthropic,
            ProviderKind::Endpoint { .. } | ProviderKind::AnthropicEndpoint { .. } => {
                self.protocol.unwrap_or(
                    if matches!(self.kind, ProviderKind::AnthropicEndpoint { .. }) {
                        ApiProtocol::Anthropic
                    } else {
                        ApiProtocol::ChatCompletions
                    },
                )
            }
            _ => return Family::Unknown,
        };
        match protocol {
            ApiProtocol::Anthropic | ApiProtocol::VertexAnthropic | ApiProtocol::Bedrock => {
                Family::Anthropic
            }
            ApiProtocol::Gemini | ApiProtocol::Vertex => Family::Google,
            ApiProtocol::ChatCompletions | ApiProtocol::Responses | ApiProtocol::AzureResponses => {
                Family::OpenAi
            }
            _ => Family::Unknown,
        }
    }
    pub(super) fn snapcompact_image_detail(&self) -> crate::config::snapcompact::ImageDetail {
        crate::config::snapcompact::ImageDetail::Auto
            .resolved_for_model(self.route_model(), self.compaction_snapcompact_family())
    }
    /// Resolve actual transport identity without sending a model request. Cache routing is not authority.
    pub fn validate_compaction_request(
        &self,
        request: &Chat,
        interrupt: Arc<AtomicBool>,
    ) -> Result<()> {
        if !request.messages.iter().any(|m| {
            !m["dial_compaction_model"].is_null()
                || !m["dial_anthropic_compaction"].is_null()
                || m["dial_provider_content"].as_array().is_some_and(|items| {
                    items
                        .iter()
                        .any(|item| item["type"] == "dial_response_item")
                })
        }) {
            return Ok(());
        }
        self.require_session_identity()?;
        let codex = match &self.kind {
            ProviderKind::ChatGpt { user_dir, .. } => Some(llm::chatgpt::scoped_account_access(
                user_dir,
                self.account_id
                    .as_deref()
                    .context("ChatGPT backend has no pinned account")?,
                interrupt.clone(),
            )?),
            _ => None,
        };
        let oauth = match &self.kind {
            ProviderKind::AnthropicSubscription { user_dir, .. } => {
                Some(llm::anthropic_oauth::access_token(user_dir, interrupt)?)
            }
            _ => None,
        };
        let headers = llm::model_config::resolve_validated_headers(&self.headers)?;
        let pairs: Vec<_> = headers.pairs().collect();
        let endpoint_key = self.endpoint_api_key()?;
        let (url, model, token, account, anthropic) = match &self.kind {
            ProviderKind::ChatGpt { model, .. } => (
                format!("{}/codex/responses", llm::chatgpt::BASE_URL),
                model.as_str(),
                codex.as_ref().map(|a| a.1.as_str()),
                codex.as_ref().map(|a| a.0.as_str()),
                false,
            ),
            ProviderKind::AnthropicSubscription { model, .. } => (
                format!("{}/messages", llm::anthropic::BASE_URL),
                model.as_str(),
                oauth.as_ref().map(llm::auth::SecretToken::as_str),
                None,
                true,
            ),
            ProviderKind::Endpoint {
                base_url, model, ..
            }
            | ProviderKind::AnthropicEndpoint {
                base_url, model, ..
            } => {
                let protocol = self.protocol.unwrap_or(
                    if matches!(self.kind, ProviderKind::AnthropicEndpoint { .. }) {
                        llm::model_config::ApiProtocol::Anthropic
                    } else {
                        llm::model_config::ApiProtocol::ChatCompletions
                    },
                );
                ensure!(
                    matches!(
                        protocol,
                        llm::model_config::ApiProtocol::Responses
                            | llm::model_config::ApiProtocol::Anthropic
                    ),
                    "native history cannot be replayed through this protocol; compact the immutable archive to portable history"
                );
                let anthropic = protocol == llm::model_config::ApiProtocol::Anthropic;
                let url = if anthropic {
                    anthropic_url(base_url, self.allow_insecure)?
                } else {
                    endpoint_url(base_url, self.allow_insecure)?
                        .trim_end_matches("/chat/completions")
                        .to_owned()
                        + "/responses"
                };
                (
                    url,
                    model.as_str(),
                    endpoint_key.as_deref(),
                    None,
                    anthropic,
                )
            }
            ProviderKind::Local { .. }
            | ProviderKind::Apple
            | ProviderKind::Unconfigured { .. } => {
                bail!("native history cannot be replayed through a local provider")
            }
        };
        if anthropic {
            let scope = llm::model_config::native_replay_scope(
                "anthropic-compaction",
                &url,
                Some(model),
                None,
                token,
                &pairs,
            );
            return super::validate_anthropic_compaction_scope(request, &scope, model)
                .map_err(|error| headers.redact(error));
        }
        let scope = llm::model_config::native_replay_scope(
            "responses",
            &url,
            None,
            account,
            Some(token.unwrap_or("")),
            &pairs,
        );
        for message in &request.messages {
            ensure!(
                message["dial_anthropic_compaction"].is_null(),
                "Anthropic native state cannot be replayed through Responses"
            );
            ensure!(
                message["dial_compaction_model"]
                    .as_str()
                    .is_none_or(|owner| owner == model),
                "native compaction belongs to another model"
            );
            for item in message["dial_provider_content"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|item| item["type"] == "dial_response_item")
            {
                ensure!(
                    item["scope"].as_str() == Some(scope.as_str()),
                    "native history belongs to another live credential, account, endpoint, or header scope; no compaction committed"
                );
            }
        }
        Ok(())
    }
    /// Native compaction the provider documents for this exact route:
    /// - first-party Anthropic Messages (`api.anthropic.com`, API key or subscription) whose
    ///   bundled catalog record documents on-demand compaction,
    /// - first-party OpenAI Responses (`api.openai.com`, `ApiProtocol::Responses`), and
    /// - ChatGPT subscription (Codex Responses, streaming V2).
    ///
    /// Proxies and other hosts never qualify.
    pub fn documented_native_compaction(&self) -> Option<NativeCompactionCapability> {
        match &self.kind {
            ProviderKind::ChatGpt { .. } => Some(NativeCompactionCapability::ResponsesV2),
            ProviderKind::AnthropicSubscription { model, .. } => {
                llm::catalog::bundled_model("anthropic", model)
                    .is_some_and(|record| record.has(llm::catalog::ModelFact::NativeCompaction))
                    .then_some(NativeCompactionCapability::Anthropic)
            }
            ProviderKind::Endpoint {
                base_url, model, ..
            }
            | ProviderKind::AnthropicEndpoint {
                base_url, model, ..
            } => {
                let host = llm::host_of(base_url);
                let anthropic = self.protocol == Some(llm::model_config::ApiProtocol::Anthropic)
                    || (self.protocol.is_none()
                        && matches!(self.kind, ProviderKind::AnthropicEndpoint { .. }));
                if anthropic && host.as_deref() == Some("api.anthropic.com") {
                    return llm::catalog::bundled_model("anthropic", model)
                        .is_some_and(|record| record.has(llm::catalog::ModelFact::NativeCompaction))
                        .then_some(NativeCompactionCapability::Anthropic);
                }
                if self.protocol == Some(llm::model_config::ApiProtocol::Responses)
                    && host.as_deref() == Some("api.openai.com")
                {
                    return Some(NativeCompactionCapability::ResponsesV1);
                }
                None
            }
            _ => None,
        }
    }
    /// The native compaction capability to use: the configured `compaction.native_models` match,
    /// or, when that map declares no models at all, the route's documented capability.
    pub fn native_compaction_capability(
        &self,
        configured: Option<NativeCompactionCapability>,
        models_declared: bool,
    ) -> Option<NativeCompactionCapability> {
        configured.or_else(|| {
            (!models_declared)
                .then(|| self.documented_native_compaction())
                .flatten()
        })
    }
    /// Metadata/explicit-route capability, not a speculative request to discover support.
    pub fn supports_native_compaction(
        &self,
        capability: Option<NativeCompactionCapability>,
        streaming_v2: bool,
    ) -> bool {
        use NativeCompactionCapability::*;
        match &self.kind {
            ProviderKind::ChatGpt { .. } => {
                streaming_v2 && matches!(capability, Some(ResponsesV2 | ResponsesV1V2))
            }
            ProviderKind::AnthropicSubscription { .. } => capability == Some(Anthropic),
            ProviderKind::Endpoint { .. } | ProviderKind::AnthropicEndpoint { .. } => {
                let protocol = self.protocol.unwrap_or(
                    if matches!(self.kind, ProviderKind::AnthropicEndpoint { .. }) {
                        llm::model_config::ApiProtocol::Anthropic
                    } else {
                        llm::model_config::ApiProtocol::ChatCompletions
                    },
                );
                match protocol {
                    llm::model_config::ApiProtocol::Responses => {
                        matches!(capability, Some(ResponsesV1 | ResponsesV1V2))
                            || (streaming_v2 && capability == Some(ResponsesV2))
                    }
                    llm::model_config::ApiProtocol::Anthropic => capability == Some(Anthropic),
                    _ => false,
                }
            }
            ProviderKind::Local { .. }
            | ProviderKind::Apple
            | ProviderKind::Unconfigured { .. } => false,
        }
    }
    pub fn compact_native(
        &mut self,
        native: NativeCompactionRequest<'_>,
        timeout_secs: u64,
        interrupt: Arc<AtomicBool>,
    ) -> Result<NativeCompactionReply> {
        self.require_session_identity()?;
        ensure!(
            self.supports_native_compaction(native.capability, native.streaming_v2),
            "the active model/route has no declared native compaction support"
        );
        let billing = if matches!(
            self.kind,
            ProviderKind::ChatGpt { .. } | ProviderKind::AnthropicSubscription { .. }
        ) {
            llm::usage::Billing::Subscription
        } else {
            llm::usage::Billing::Api
        };
        let scope = self
            .usage_scope
            .as_ref()
            .map(|scope| scope.worker().for_purpose(llm::usage::Purpose::Compaction));
        if let Some(scope) = &scope {
            scope.begin(billing)?;
        }
        let transport = llm::usage::Transport::enter(scope.clone());
        let (masked, restorer) = match self.secrets.clone() {
            Some(masker) => {
                let (masked, restorer) = masker.mask_chat(native.request);
                (Some(masked), Some(restorer))
            }
            None => (None, None),
        };
        let request = masked.as_ref().unwrap_or(native.request);
        let result = self
            .compact_native_inner(
                NativeCompactionRequest { request, ..native },
                timeout_secs,
                interrupt,
            )
            .map_err(|cause| {
                if transport.attempts() > 0 && cause.downcast_ref::<llm::Interrupted>().is_none() {
                    NativeCompactionFailure { cause }.into()
                } else {
                    cause
                }
            });
        let result = result.map(|mut done| {
            if let Some(restorer) = &restorer {
                restorer.restore_reply(&mut done.reply);
                restorer.restore_text(&mut done.summary);
                for item in &mut done.prefix {
                    restorer.restore_value(item);
                }
            }
            done
        });
        transport.settle(result.is_ok())?;
        if let Some(scope) = scope {
            scope.finish(
                result.as_ref().ok().map(|r| &r.reply),
                result.as_ref().ok().and_then(|r| self.reply_cost(&r.reply)),
                billing,
                transport.attempts(),
            )?;
        }
        result
    }
    fn compact_native_inner(
        &mut self,
        native: NativeCompactionRequest<'_>,
        timeout_secs: u64,
        interrupt: Arc<AtomicBool>,
    ) -> Result<NativeCompactionReply> {
        let NativeCompactionRequest {
            request,
            capability,
            streaming_v2,
            retained_user_budget,
            first_kept,
            instructions,
        } = native;
        use NativeCompactionCapability::*;
        let timeout = self.response_timeout(timeout_secs);
        let timeout = if timeout == 0 { 300 } else { timeout.min(300) };
        let mut notices = Vec::new();
        let media = llm::media::prepare(
            request,
            self.media_input_for(self.compaction_profile()),
            &mut |text| notices.push(text.to_owned()),
        );
        let request = media.as_ref().unwrap_or(request);
        let prepared = llm::images::prepare_for_target(
            request,
            self.image_input_for(self.compaction_profile()),
            self.snapcompact_image_detail(),
            &self.image_notices,
            &mut |text| notices.push(text.to_owned()),
        );
        let request = prepared.as_ref().unwrap_or(request);
        let (base_url, model, anthropic) = match &self.kind {
            ProviderKind::ChatGpt { model, .. } => (
                format!("{}/codex/responses", llm::chatgpt::BASE_URL),
                model.clone(),
                false,
            ),
            ProviderKind::AnthropicSubscription { model, .. } => (
                format!("{}/messages", llm::anthropic::BASE_URL),
                model.clone(),
                true,
            ),
            ProviderKind::Endpoint {
                base_url, model, ..
            }
            | ProviderKind::AnthropicEndpoint {
                base_url, model, ..
            } => {
                let anthropic = self.protocol == Some(llm::model_config::ApiProtocol::Anthropic)
                    || (self.protocol.is_none()
                        && matches!(self.kind, ProviderKind::AnthropicEndpoint { .. }));
                let url = if anthropic {
                    anthropic_url(base_url, self.allow_insecure)?
                } else {
                    endpoint_url(base_url, self.allow_insecure)?
                        .trim_end_matches("/chat/completions")
                        .to_owned()
                        + "/responses"
                };
                (url, model.clone(), anthropic)
            }
            ProviderKind::Local { .. }
            | ProviderKind::Apple
            | ProviderKind::Unconfigured { .. } => {
                bail!("local providers have no native compaction route")
            }
        };
        let initial_codex = match &self.kind {
            ProviderKind::ChatGpt { user_dir, .. } => Some(llm::chatgpt::scoped_account_access(
                user_dir,
                self.account_id
                    .as_deref()
                    .context("ChatGPT backend has no pinned account")?,
                interrupt.clone(),
            )?),
            _ => None,
        };
        let initial_oauth = match &self.kind {
            ProviderKind::AnthropicSubscription { user_dir, .. } => Some(
                llm::anthropic_oauth::access_token(user_dir, interrupt.clone())?,
            ),
            _ => None,
        };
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
        );
        let mut tried_accounts = std::collections::BTreeSet::new();
        if let Some(id) = self.account_id.clone() {
            tried_accounts.insert(id);
        }
        let mut state = super::recovery::RetryState {
            profile: self.compaction_profile().cloned(),
            reasoning_stripped: false,
            oauth_retry: super::recovery::OAuthRetry::NotRequested,
            active_account: self.account_id.clone(),
            tried_accounts,
            chatgpt_renewed: false,
            skip_cooldown_for: None,
            last_failure: None,
        };
        let request_started = std::time::Instant::now();
        for attempt in 1..=retry_policy.max_attempts {
            if interrupt.load(Ordering::SeqCst) {
                return Err(llm::Interrupted.into());
            }
            let fallback_auth = initial_codex
                .as_ref()
                .map(|a| a.1.as_str())
                .or_else(|| initial_oauth.as_ref().map(|a| a.as_str()));
            let prepared_auth = self.prepare_remote_auth(
                &mut state,
                super::recovery::AuthAttempt {
                    attempt,
                    interrupt: &interrupt,
                    fallback_auth,
                    fallback_url: &base_url,
                },
            )?;
            let url = prepared_auth.url.as_deref().unwrap_or(base_url.as_str());
            let token = prepared_auth.token();
            let route = llm::retry::CooldownRoute::new((
                if anthropic {
                    "native_compact_anthropic"
                } else {
                    "native_compact_responses"
                },
                url,
                model.as_str(),
                token,
            ));
            let headers = llm::model_config::resolve_validated_headers(&self.headers)?;
            let pairs: Vec<_> = headers.pairs().collect();
            let account = state
                .active_account
                .as_deref()
                .or_else(|| initial_codex.as_ref().map(|a| a.0.as_str()));
            let attempt_started = std::time::Instant::now();
            let result = if anthropic {
                anthropic_compact(
                    llm::Endpoint {
                        url,
                        auth: token,
                        model: &model,
                        headers: &pairs,
                    },
                    request,
                    first_kept,
                    instructions,
                    timeout,
                    interrupt.clone(),
                    state.profile.as_ref(),
                )
            } else {
                let endpoint = llm::responses::Endpoint {
                    url,
                    token: token.unwrap_or(""),
                    model: &model,
                    account_id: account,
                    headers: &pairs,
                };
                let v2 = streaming_v2 && matches!(capability, Some(ResponsesV2 | ResponsesV1V2));
                let v1 =
                    account.is_none() && matches!(capability, Some(ResponsesV1 | ResponsesV1V2));
                if v2 {
                    match llm::responses::compact(
                        endpoint,
                        request,
                        llm::responses::CompactOptions {
                            instructions,
                            v2: true,
                            retained_budget: retained_user_budget,
                        },
                        timeout,
                        interrupt.clone(),
                        state.profile.as_ref(),
                        self.prompt_cache_key.as_deref(),
                    ) {
                        Ok(reply) => Ok(reply),
                        Err(error) if interrupt.load(Ordering::SeqCst) || !v1 => Err(error),
                        Err(_) => llm::responses::compact(
                            endpoint,
                            request,
                            llm::responses::CompactOptions {
                                instructions,
                                v2: false,
                                retained_budget: retained_user_budget,
                            },
                            timeout,
                            interrupt.clone(),
                            state.profile.as_ref(),
                            self.prompt_cache_key.as_deref(),
                        ),
                    }
                } else {
                    ensure!(v1, "no declared V1 fallback exists for this native route");
                    llm::responses::compact(
                        endpoint,
                        request,
                        llm::responses::CompactOptions {
                            instructions,
                            v2: false,
                            retained_budget: retained_user_budget,
                        },
                        timeout,
                        interrupt.clone(),
                        state.profile.as_ref(),
                        self.prompt_cache_key.as_deref(),
                    )
                }
            };
            let result = result.map_err(|error| headers.redact(error));
            drop(headers);
            if interrupt.load(Ordering::SeqCst) {
                return Err(llm::Interrupted.into());
            }
            match result {
                Ok(mut reply) => {
                    reply.notices = notices;
                    return Ok(reply);
                }
                Err(error) => {
                    let url_owned = url.to_owned();
                    drop(prepared_auth);
                    self.recover_remote_attempt(
                        &mut state,
                        super::recovery::FailedAttempt {
                            error,
                            req: request,
                            url: &url_owned,
                            model: &model,
                            attempt,
                            route,
                            retry_policy: &retry_policy,
                            attempt_started,
                            request_started,
                            interrupt: &interrupt,
                        },
                        &mut |text| notices.push(text.to_owned()),
                        &mut |_| true,
                    )?;
                }
            }
        }
        unreachable!("bounded retries return on the final attempt")
    }
    /// Custom summary endpoints are authenticated against their OWN URL, never the origin model.
    pub fn compact_remote_summary(
        &mut self,
        endpoint: &str,
        user_dir: &Path,
        request: &Chat,
        timeout_secs: u64,
        interrupt: Arc<AtomicBool>,
    ) -> Result<Reply> {
        let uri = url::Url::parse(endpoint).context("invalid remote compaction endpoint")?;
        endpoint_url(endpoint, self.allow_insecure)?;
        let token = llm::catalog::resolve_credential(user_dir, endpoint, None)?;
        let (masked, restorer) = match self.secrets.clone() {
            Some(masker) => {
                let (masked, restorer) = masker.mask_chat(request);
                (Some(masked), Some(restorer))
            }
            None => (None, None),
        };
        let request = masked.as_ref().unwrap_or(request);
        let chat = uri
            .path()
            .trim_end_matches('/')
            .ends_with("/chat/completions");
        let body = remote_summary_body(self.model_label(), request, chat);
        let billing = if llm::host_of(endpoint).is_some_and(|h| llm::is_local_host(&h)) {
            llm::usage::Billing::Local
        } else {
            llm::usage::Billing::Api
        };
        let scope = self.usage_scope.as_ref().map(|scope| {
            scope
                .worker()
                .for_purpose(llm::usage::Purpose::Compaction)
                .for_model(format!("remote-compaction/{}", llm::display_url(endpoint)))
        });
        if let Some(scope) = &scope {
            scope.begin(billing)?;
        }
        let transport = llm::usage::Transport::enter(scope.clone());
        let result = (|| -> Result<Reply> {
            let timeout = if timeout_secs == 0 {
                300
            } else {
                timeout_secs.min(300)
            };
            let data = post_json(endpoint, token.as_deref(), &body, timeout, interrupt, &[])?;
            let text = if chat {
                &data["choices"][0]["message"]["content"]
            } else {
                &data["summary"]
            };
            let summary = text
                .as_str()
                .map(str::to_owned)
                .or_else(|| {
                    text.as_array().map(|blocks| {
                        blocks
                            .iter()
                            .filter_map(|b| b["text"].as_str())
                            .collect::<String>()
                    })
                })
                .context("remote compaction response has no summary text")?;
            ensure!(
                !summary.trim().is_empty(),
                "remote compaction response has an empty summary"
            );
            ensure!(
                !chat || data["choices"][0]["finish_reason"] != "length",
                "remote compaction summary was truncated"
            );
            ensure!(
                !chat
                    || data["choices"][0]["message"]["tool_calls"]
                        .as_array()
                        .is_none_or(Vec::is_empty),
                "remote compaction returned tool calls instead of a complete summary"
            );
            let mut summary = summary;
            if let Some(restorer) = &restorer {
                restorer.restore_text(&mut summary);
            }
            Ok(Reply {
                text: summary,
                finish_reason: "stop".into(),
                prompt_tokens: data["usage"]["prompt_tokens"].as_u64(),
                completion_tokens: data["usage"]["completion_tokens"].as_u64(),
                ..Reply::default()
            })
        })();
        if let Some(scope) = scope {
            scope.finish(result.as_ref().ok(), None, billing, transport.attempts())?;
        }
        result
    }
}
pub(in crate::llm) fn post_json(
    url: &str,
    token: Option<&str>,
    body: &Value,
    timeout: u64,
    interrupt: Arc<AtomicBool>,
    headers: &[(&str, &str)],
) -> Result<Value> {
    let mut response = llm::send_with_headers(
        url,
        token,
        body,
        timeout,
        None,
        Some(interrupt.clone()),
        headers,
    )?;
    llm::check_http_status(&mut response, token, None)?;
    let bytes = llm::read_bounded(response.body_mut().as_reader(), llm::MAX_RESPONSE_BYTES)?;
    ensure!(
        !bytes.truncated,
        "compaction response exceeds the response byte limit"
    );
    if interrupt.load(Ordering::SeqCst) {
        return Err(llm::Interrupted.into());
    }
    serde_json::from_slice(&bytes.data).context("invalid compaction response JSON")
}
fn anthropic_compact(
    endpoint: llm::Endpoint<'_>,
    request: &Chat,
    first_kept: usize,
    instructions: &str,
    timeout: u64,
    interrupt: Arc<AtomicBool>,
    profile: Option<&llm::profiles::ModelProfile>,
) -> Result<NativeCompactionReply> {
    let oauth = endpoint
        .auth
        .is_some_and(llm::anthropic::subscription_token);
    let scope = llm::model_config::native_replay_scope(
        "anthropic-compaction",
        endpoint.url,
        Some(endpoint.model),
        None,
        endpoint.auth,
        endpoint.headers,
    );
    super::validate_anthropic_compaction_scope(request, &scope, endpoint.model)?;
    let mut prefix = request.clone();
    prefix.messages = request.messages[..first_kept]
        .iter()
        .filter(|m| m["dial_transient"] != true && m["dial_portable_rules"] != true)
        .cloned()
        .collect();
    // Summarize the exact wire prefix, retaining the same controls and unchanged wire tail.
    let mut body = super::anthropic_request_body(endpoint.model, &prefix, oauth, profile)?;
    let mut snapshot = request.clone();
    snapshot
        .messages
        .retain(|m| m["dial_transient"] != true && m["dial_portable_rules"] != true);
    let full = super::anthropic_request_body(endpoint.model, &snapshot, oauth, profile)?;
    let wire = full["messages"]
        .as_array()
        .context("Anthropic compaction request has no wire history")?;
    let prefix_wire = body["messages"]
        .as_array()
        .context("Anthropic compaction request has no history")?;
    let mut prefix_len = prefix_wire.len();
    ensure!(
        prefix_len <= wire.len(),
        "Anthropic compaction wire prefix is inconsistent"
    );
    // Consecutive source users/tool-result users merge on the wire: never silently drop a merged tail.
    if prefix_len > 0 && prefix_wire.last() != wire.get(prefix_len - 1) {
        prefix_len -= 1;
    }
    while prefix_len > 0
        && prefix_len < wire.len()
        && (wire[prefix_len]["role"] != "user"
            || wire[prefix_len]["content"]
                .as_array()
                .is_some_and(|parts| parts.iter().any(|part| part["type"] == "tool_result")))
    {
        prefix_len -= 1;
    }
    ensure!(
        prefix_len > 0,
        "Anthropic native compaction cannot preserve a complete retained wire group"
    );
    let tail = wire[prefix_len..].to_vec();
    body["messages"] = json!(&wire[..prefix_len]);
    // Derive the retained wire tail without transient data, then add hook data only to the
    // summarized prefix. Consecutive user content stays one Anthropic wire message.
    let notes: Vec<_> = request
        .messages
        .iter()
        .filter_map(supplemental_context)
        .map(|text| json!({"type":"text","text":text}))
        .collect();
    if !notes.is_empty() {
        let messages = body["messages"].as_array_mut().unwrap();
        if messages
            .first()
            .is_some_and(|message| message["role"] == "user")
        {
            let mut content = notes;
            match &messages[0]["content"] {
                Value::String(text) => content.push(json!({"type":"text","text":text})),
                Value::Array(parts) => content.extend(parts.iter().cloned()),
                _ => bail!("Anthropic user content is not text or an array"),
            }
            messages[0]["content"] = json!(content);
        } else {
            messages.insert(0, json!({"role":"user","content":notes}));
        }
    }
    let retained_messages = tail.len();
    body["compaction"] = json!({"type":"summarize","instructions":instructions});
    body["stream"] = json!(false);
    body.as_object_mut().unwrap().remove("temperature");
    body.as_object_mut().unwrap().remove("top_p");
    // Without breakpoints the request reads no cache at all, so the whole summarized prefix
    // would bill at the full input rate. Use the same markers as live turns, at the rung this
    // endpoint and model last accepted.
    let official_oauth =
        oauth && llm::host_of(endpoint.url).as_deref() == Some("api.anthropic.com");
    llm::anthropic_cache::apply(
        &mut body,
        profile,
        official_oauth,
        llm::anthropic_cache::latched(endpoint.url, endpoint.model),
    );
    if oauth {
        attest_claude_code_body(&mut body)?;
    }
    // `auth_headers` carries `anthropic-version`; a keyless request sends it alone.
    let mut headers = match endpoint.auth {
        Some(token) => llm::anthropic::auth_headers(endpoint.url, token)?,
        None => vec![llm::anthropic::version_header()],
    };
    let mut beta = headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("anthropic-beta"))
        .map(|(_, v)| v.clone())
        .unwrap_or_default();
    if !beta.is_empty() {
        beta.push(',');
    }
    beta.push_str("compact-2026-09-04");
    headers.retain(|(name, _)| !name.eq_ignore_ascii_case("anthropic-beta"));
    headers.push(("anthropic-beta", beta));
    headers.extend(
        endpoint
            .headers
            .iter()
            .map(|(name, value)| (*name, (*value).to_owned())),
    );
    let pairs = headers
        .iter()
        .map(|(k, v)| (*k, v.as_str()))
        .collect::<Vec<_>>();
    let data = post_json(endpoint.url, None, &body, timeout, interrupt, &pairs)
        .map_err(|error| llm::response_error(error, endpoint.auth))?;
    ensure!(
        data["stop_reason"] == "compaction",
        "Anthropic native compaction did not return compaction stop reason"
    );
    let blocks = data["content"]
        .as_array()
        .context("Anthropic compaction response has no content")?;
    ensure!(
        blocks.len() == 1 && blocks[0]["type"] == "compaction",
        "Anthropic native compaction returned non-compaction output"
    );
    let summary = blocks[0]["content"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .context("Anthropic compaction returned an empty summary")?
        .to_owned();
    ensure!(
        blocks[0]["signature"]
            .as_str()
            .is_some_and(|s| !s.is_empty()),
        "Anthropic compaction returned no signed summary"
    );
    let mut history = vec![json!({"role":"assistant","content":blocks})];
    history.extend(tail);
    let (cache_writes, cache_writes_5m, cache_writes_1h) =
        crate::llm::provider::anthropic_cache_writes(&data["usage"]);
    let reply = Reply {
        text: summary.clone(),
        finish_reason: "compaction".into(),
        prompt_tokens: data["usage"]["input_tokens"].as_u64().map(|n| {
            n.saturating_add(
                data["usage"]["cache_read_input_tokens"]
                    .as_u64()
                    .unwrap_or(0),
            )
            .saturating_add(cache_writes.unwrap_or(0))
        }),
        completion_tokens: data["usage"]["output_tokens"].as_u64(),
        cached_prompt_tokens: data["usage"]["cache_read_input_tokens"].as_u64(),
        cache_creation_tokens: cache_writes,
        cache_creation_5m_tokens: cache_writes_5m,
        cache_creation_1h_tokens: cache_writes_1h,
        ..Reply::default()
    };
    Ok(NativeCompactionReply {
        summary: summary.clone(),
        prefix: vec![
            json!({"role":"assistant","content":summary,"dial_anthropic_compaction":{"scope":scope,"model":endpoint.model,"history":history}}),
        ],
        reply,
        retained_messages,
        notices: Vec::new(),
    })
}

/// Only an attempted native transport can disable a native route; local preparation errors cannot.
#[derive(Debug)]
pub struct NativeCompactionFailure {
    pub cause: anyhow::Error,
}
impl std::fmt::Display for NativeCompactionFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "native compaction failed: {}", self.cause)
    }
}
impl std::error::Error for NativeCompactionFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.cause.as_ref())
    }
}

#[cfg(test)]
mod tests;

fn remote_summary_body(model: &str, request: &Chat, chat_completions: bool) -> Value {
    if chat_completions {
        let mut messages = request.messages.clone();
        for message in &mut messages {
            llm::messages::strip_wire_bookkeeping(message);
        }
        return json!({"model":model,"messages":messages,"stream":false,"max_tokens":request.max_tokens});
    }
    let system = request
        .messages
        .iter()
        .filter(|m| m["role"] == "system")
        .filter_map(|m| m["content"].as_str())
        .collect::<Vec<_>>()
        .join("\n\n");
    let prompt = request
        .messages
        .iter()
        .filter(|m| m["role"] != "system")
        .filter_map(|m| m["content"].as_str())
        .collect::<Vec<_>>()
        .join("\n\n");
    json!({"systemPrompt":system,"prompt":prompt,"maxTokens":request.max_tokens})
}
