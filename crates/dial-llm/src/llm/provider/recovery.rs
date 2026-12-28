//! Remote-attempt authentication and recovery, in the same order as dispatch: reasoning compatibility, one token
//! refresh, key/account failover, auth diagnostics, then policy-controlled cancellable backoff.
use super::{ApiProtocol, Backend, ProviderKind, llm};
use anyhow::{Context, Result, ensure};
use std::{
    collections::BTreeSet,
    sync::{Arc, atomic::AtomicBool},
    time::Instant,
};

pub(super) struct RetryState {
    pub profile: Option<llm::profiles::ModelProfile>,
    pub auto_strict: bool,
    pub reasoning_stripped: bool,
    /// Tool-schema changes this endpoint and model needs.
    pub schema_fit: llm::schema_fit::Attempt,
    oauth_retry: OAuthRetry,
    pub active_account: Option<String>,
    tried_accounts: BTreeSet<String>,
    /// The ChatGPT sign-in was renewed once for this request after a plan or credential refusal.
    chatgpt_renewed: bool,
    /// An explicit retry-now skips the shared deadline only for this request's next dispatch.
    pub skip_cooldown_for: Option<llm::retry::CooldownRoute>,
    last_failure: Option<llm::errors::ErrorClass>,
    /// Start of the elapsed-time budget: first dispatch until an attempt fails, then that first
    /// failure. Time spent streaming a reply that later drops is not retry time.
    budget_started: Instant,
}

impl RetryState {
    /// Time charged against `retry.max_elapsed_secs` so far.
    pub(super) fn budget_elapsed(&self) -> std::time::Duration {
        self.budget_started.elapsed()
    }

    pub(super) fn elapsed_exhausted(&self) -> anyhow::Error {
        llm::errors::Classified::new(
            self.last_failure
                .clone()
                .unwrap_or(llm::errors::ErrorClass::Transient),
            "provider retry elapsed-time budget exhausted",
        )
        .into()
    }
}

pub(super) struct FailedAttempt<'a> {
    pub error: anyhow::Error,
    pub req: &'a llm::Chat,
    pub url: &'a str,
    pub model: &'a str,
    pub attempt: usize,
    pub route: llm::retry::CooldownRoute,
    pub retry_policy: &'a llm::retry::Policy,
    pub attempt_started: Instant,
    pub interrupt: &'a Arc<AtomicBool>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OAuthRetry {
    NotRequested,
    Pending,
    Refreshed,
}

pub(super) struct AuthAttempt<'a> {
    pub attempt: usize,
    pub interrupt: &'a Arc<AtomicBool>,
    pub fallback_auth: Option<&'a str>,
    pub fallback_url: &'a str,
}

pub(super) struct PreparedAuth<'a> {
    fallback_auth: Option<&'a str>,
    endpoint_key: Option<String>,
    refreshed_access: Option<llm::auth::SecretToken>,
    pub oauth_access: Option<llm::oauth::Access>,
    pub url: Option<String>,
}

impl PreparedAuth<'_> {
    pub(super) fn token(&self) -> Option<&str> {
        self.oauth_access
            .as_ref()
            .map(|access| access.token.as_str())
            .or_else(|| self.refreshed_access.as_ref().map(|token| token.as_str()))
            .or(self.endpoint_key.as_deref())
            .or(self.fallback_auth)
    }
}

enum AccountFailover {
    Unavailable,
    IdentityConflict,
    Rebound,
}

#[derive(Default)]
pub(super) struct SubscriptionAccess {
    pub account: Option<String>,
    token: Option<llm::auth::SecretToken>,
}

impl SubscriptionAccess {
    pub(super) fn token(&self) -> Option<&str> {
        self.token.as_ref().map(llm::auth::SecretToken::as_str)
    }
}

impl Backend {
    pub(super) fn subscription_access(
        &self,
        interrupt: &Arc<AtomicBool>,
    ) -> Result<SubscriptionAccess> {
        let (account, token) = match &self.kind {
            ProviderKind::ChatGpt { user_dir, .. } => {
                let (account, token) = llm::chatgpt::scoped_account_access(
                    user_dir,
                    self.account_id()
                        .context("ChatGPT backend has no pinned account")?,
                    Arc::clone(interrupt),
                )?;
                (Some(account), token)
            }
            ProviderKind::AnthropicSubscription { user_dir, .. } => (
                None,
                llm::anthropic_oauth::access_token(user_dir, Arc::clone(interrupt))?,
            ),
            _ => return Ok(SubscriptionAccess::default()),
        };
        Ok(SubscriptionAccess {
            account,
            token: Some(token),
        })
    }

    pub(super) fn retry_policy(&self) -> llm::retry::Policy {
        let config = self
            .retry_override
            .as_ref()
            .or_else(|| self.steering_config.as_ref().map(|config| &config.retry));
        llm::retry::Policy::new(config.unwrap_or(&Default::default()), self.retry_backoff)
    }

    pub(super) fn retry_state(&self, profile: Option<llm::profiles::ModelProfile>) -> RetryState {
        RetryState {
            profile,
            auto_strict: false,
            reasoning_stripped: false,
            schema_fit: Default::default(),
            oauth_retry: OAuthRetry::NotRequested,
            active_account: self.account_id.clone(),
            tried_accounts: self.account_id.iter().cloned().collect(),
            chatgpt_renewed: false,
            skip_cooldown_for: None,
            last_failure: None,
            budget_started: Instant::now(),
        }
    }

    pub(super) fn prepare_remote_auth<'a>(
        &mut self,
        state: &mut RetryState,
        attempt: AuthAttempt<'a>,
    ) -> Result<PreparedAuth<'a>> {
        let AuthAttempt {
            attempt,
            interrupt,
            fallback_auth,
            fallback_url,
        } = attempt;
        let refreshed_access = if attempt > 1 {
            match &self.kind {
                ProviderKind::ChatGpt { user_dir, .. } => Some(
                    llm::chatgpt::scoped_account_access(
                        user_dir,
                        state
                            .active_account
                            .as_deref()
                            .context("ChatGPT backend has no pinned account")?,
                        Arc::clone(interrupt),
                    )?
                    .1,
                ),
                // Claude subscription tokens expire within hours and a retry can wait minutes:
                // read the stored sign-in again (it refreshes near expiry) rather than resending
                // the first attempt's token.
                ProviderKind::AnthropicSubscription { user_dir, .. } => Some(
                    llm::anthropic_oauth::access_token(user_dir, Arc::clone(interrupt))?,
                ),
                _ => None,
            }
        } else {
            None
        };
        // Re-read the endpoint key before dispatch, including after any shared cooldown.
        self.settle_key_pool();
        let endpoint_key = self.endpoint_api_key()?;
        let oauth_access = match &self.oauth {
            Some(binding) if state.oauth_retry == OAuthRetry::Pending => {
                state.oauth_retry = OAuthRetry::Refreshed;
                Some(binding.refreshed_access(interrupt)?)
            }
            Some(binding) => Some(binding.access(interrupt)?),
            None => None,
        };
        let prepared = PreparedAuth {
            fallback_auth,
            refreshed_access,
            endpoint_key,
            oauth_access,
            url: None,
        };
        let oauth_url = match prepared
            .oauth_access
            .as_ref()
            .and_then(|access| access.base_url.as_deref())
        {
            Some(base) => Some(llm::transports::route_url(
                self.protocol.unwrap_or(ApiProtocol::ChatCompletions),
                base,
                self.allow_insecure,
            )?),
            None => None,
        };
        let url = oauth_url.as_deref().unwrap_or(fallback_url);
        if let Some(binding) = &self.oauth {
            binding.ensure_route(
                oauth_url.is_some(),
                url,
                self.protocol.unwrap_or(ApiProtocol::ChatCompletions),
            )?;
        }
        Ok(PreparedAuth {
            url: oauth_url,
            ..prepared
        })
    }

    /// Apply what `url` and `model` last accepted to `state` and to later schema reports.
    pub(super) fn load_schema_fit(&mut self, state: &mut RetryState, url: &str, model: &str) {
        let user_dir = self
            .steering_config
            .as_ref()
            .map(|config| config.user_dir.as_path())
            .or_else(|| {
                self.credential
                    .as_ref()
                    .map(|source| source.user_dir.as_path())
            });
        state.schema_fit = llm::schema_fit::Attempt::load(user_dir, url, model);
        self.adopt_schema_fit(state);
    }

    fn adopt_schema_fit(&mut self, state: &mut RetryState) {
        self.schema_changes = state.schema_fit.describe();
        if state.schema_fit.is_basic()
            && let Some(profile) = state.profile.as_mut()
        {
            profile.capabilities.strict_tools = false;
        }
    }

    pub(super) fn recover_remote_attempt(
        &mut self,
        state: &mut RetryState,
        failure: FailedAttempt<'_>,
        on_notice: &mut dyn FnMut(&str),
        on_event: &mut dyn FnMut(&llm::StreamEvent) -> bool,
    ) -> Result<()> {
        let FailedAttempt {
            error,
            req,
            url,
            model,
            attempt,
            route,
            retry_policy,
            attempt_started,
            interrupt,
        } = failure;
        let class = llm::errors::classify(&error);
        if state.last_failure.replace(class.clone()).is_none() {
            state.budget_started = Instant::now();
        }
        let hinted = error
            .downcast_ref::<llm::HttpError>()
            .and_then(|http| http.retry_after);
        if let Some(delay) = retry_policy.throttle_cooldown(&class, hinted) {
            route.record(delay);
        }
        if retry_policy
            .remaining(state.budget_elapsed())
            .is_some_and(|left| left.is_zero())
        {
            return Err(error.context(
                "provider retry elapsed-time budget exhausted; the request was not replayed",
            ));
        }
        if state.auto_strict
            && attempt < retry_policy.attempts(&class)
            && error.downcast_ref::<llm::HttpError>().is_some_and(|http| {
                if !matches!(http.status, 400 | 422) {
                    return false;
                }
                let message = http.excerpt.to_ascii_lowercase();
                message
                    .split(|c: char| !c.is_ascii_alphanumeric())
                    .any(|word| word == "strict")
                    && [
                        "unsupported",
                        "not supported",
                        "unknown field",
                        "not permitted",
                        "unrecognized",
                        "does not support",
                    ]
                    .iter()
                    .any(|reason| message.contains(reason))
            })
            && let Some(profile) = state.profile.as_mut()
        {
            profile.capabilities.strict_tools = false;
            state.auto_strict = false;
            self.local_strict_rejected = true;
            on_notice("Local server rejected strict tools; retrying with native tools");
            return Ok(());
        }
        // Not limited by the failover attempt cap: the same model can usually take the request.
        let sent_tools = self.wire.lock().tools();
        if attempt < retry_policy.max_attempts
            && let Some(notice) = state.schema_fit.advance(&error, req, sent_tools.as_deref())
        {
            self.adopt_schema_fit(state);
            self.schema_omission_noticed |= !state.schema_fit.omitted(req).is_empty();
            on_notice(&notice);
            return Ok(());
        }
        if !state.reasoning_stripped
            && attempt < retry_policy.attempts(&class)
            && llm::reasoning_memory::rejects_reasoning(&error)
            && state
                .profile
                .as_ref()
                .is_some_and(|p| p.reasoning_effort.is_some() || p.thinking == Some(false))
            && let Some(current) = state.profile.take()
        {
            state.profile = Some(llm::reasoning_memory::without_reasoning(current));
            state.reasoning_stripped = true;
            on_notice(
                "Provider rejected the reasoning parameter; retrying without it and remembering this for the session",
            );
            return Ok(());
        }
        if self.oauth.is_some()
            && state.oauth_retry == OAuthRetry::NotRequested
            && attempt < retry_policy.attempts(&class)
            && error
                .downcast_ref::<llm::HttpError>()
                .is_some_and(|http| matches!(http.status, 401 | 403))
        {
            state.oauth_retry = OAuthRetry::Pending;
            on_notice(
                "Provider rejected the OAuth access token; refreshing the sign-in and retrying",
            );
            return Ok(());
        }
        if attempt < retry_policy.attempts(&class)
            && let Some(cooldown) =
                llm::key_pool::cooldown(&class, hinted, std::time::SystemTime::now())
            && let (Some(pool), Some(source)) = (self.key_pool.as_mut(), self.credential.as_ref())
            && pool
                .rotate(
                    llm::key_pool::process_blocks(),
                    &source.base_url,
                    Instant::now(),
                    cooldown,
                    |variable| source.has_key(variable),
                )
                .is_some()
        {
            on_notice(
                "API key was rate limited or out of quota; retrying with the next configured key",
            );
            return Ok(());
        }
        // OAuth accounts: a rate limit, quota exhaustion, or rejected credential cools that
        // account down and moves this session to the next stored one. ChatGPT keeps its own
        // failover below, with its session-binding guards.
        if attempt < retry_policy.attempts(&class)
            && retry_policy.rotate_accounts
            && !matches!(self.kind, ProviderKind::ChatGpt { .. })
            && let Some(binding) = self.oauth.as_mut()
            && binding.rotate(&class, hinted)
        {
            on_notice(
                "OAuth account was rate limited, out of quota, or rejected; retrying with another signed-in account",
            );
            return Ok(());
        }
        // ChatGPT access tokens record the plan they were issued for and are kept until near
        // expiry, so after an upgrade the server keeps refusing with the old plan. Renew once per
        // request: a rejected credential always retries with the new token; a quota or plan
        // refusal retries only when the renewed token names a different plan.
        if attempt < retry_policy.attempts(&class)
            && !state.chatgpt_renewed
            && matches!(
                class,
                llm::errors::ErrorClass::Auth | llm::errors::ErrorClass::QuotaExhausted { .. }
            )
            && let ProviderKind::ChatGpt { user_dir, .. } = &self.kind
            && let Some(account) = state.active_account.as_deref()
        {
            state.chatgpt_renewed = true;
            if let Some(renewal) = self.renew_chatgpt(user_dir, account, interrupt) {
                if renewal.plan_changed() {
                    on_notice(&format!(
                        "ChatGPT plan changed to {}; renewed the sign-in and retrying",
                        renewal.after.as_deref().unwrap_or("another plan")
                    ));
                    return Ok(());
                }
                if matches!(class, llm::errors::ErrorClass::Auth) {
                    on_notice(
                        "ChatGPT rejected the access token; renewed the sign-in and retrying",
                    );
                    return Ok(());
                }
            }
        }
        if attempt < retry_policy.attempts(&class)
            && retry_policy.rotate_accounts
            && matches!(
                class,
                llm::errors::ErrorClass::Auth | llm::errors::ErrorClass::QuotaExhausted { .. }
            )
        {
            match self.failover_chatgpt_account(state, req, model)? {
                AccountFailover::Unavailable => {}
                AccountFailover::IdentityConflict => return Err(error.context(
                    "ChatGPT account failover refused: this request has a session/cache identity or native replay history; explicitly select another allowed account and start a clean chat (or rebind portable history) before retrying",
                )),
                AccountFailover::Rebound => {
                    on_notice("ChatGPT credential was rejected or quota exhausted; retrying with another signed-in account");
                    return Ok(());
                }
            }
        }
        if let Some(http) = error
            .downcast_ref::<llm::HttpError>()
            .filter(|_| matches!(class, llm::errors::ErrorClass::Auth))
            .filter(|http| matches!(http.status, 401 | 403))
        {
            let status = http.status;
            let key = match llm::host_of(url).as_deref() {
                Some("api.openai.com") => Some("OPENAI_API_KEY"),
                Some("api.anthropic.com") => Some("ANTHROPIC_API_KEY"),
                Some("openrouter.ai") => Some("OPENROUTER_API_KEY"),
                Some("api.groq.com") => Some("GROQ_API_KEY"),
                Some("api.mistral.ai") => Some("MISTRAL_API_KEY"),
                Some("api.deepseek.com") => Some("DEEPSEEK_API_KEY"),
                Some("api.x.ai") => Some("XAI_API_KEY"),
                _ => None,
            };
            // The provider error usually carries the repair advice already; say it once, and add
            // only the specific variable it does not name.
            let advised = http.excerpt.contains("/providers");
            let mut repair = Vec::new();
            if let Some(key) = key.filter(|key| !http.excerpt.contains(key)) {
                repair.push(format!("check {key}"));
            } else if !advised {
                repair.push("check the endpoint's configured API key".to_owned());
            }
            if !advised {
                repair.push("sign in through /providers".to_owned());
            }
            let context = if repair.is_empty() {
                format!("provider authentication failed (HTTP {status})")
            } else {
                format!(
                    "provider authentication failed (HTTP {status}); {}",
                    repair.join(" or ")
                )
            };
            return Err(error.context(context));
        }
        // `x-should-retry: false`: resending this request cannot succeed. Credential rotation above
        // has already had its chance; the unchanged class still lets the caller fall back.
        if error
            .downcast_ref::<llm::HttpError>()
            .is_some_and(|http| http.retry_refused)
        {
            return Err(error.context(
                "the provider marked this failure as not retryable (x-should-retry: false); the request was not resent",
            ));
        }
        // A failure before any response (reset, refused, broken pipe) is transient and uses the
        // ordinary backoff; `decide` keeps the flag only for caller compatibility.
        let connection = error.chain().any(|cause| {
            cause
                .downcast_ref::<llm::TransportError>()
                .is_some_and(|transport| transport.connection)
        });
        let (delay, reason, delay_source) = match llm::retry::decide(
            &class,
            hinted,
            attempt,
            connection,
            retry_policy,
        ) {
            llm::retry::Decision::Retry {
                delay,
                reason,
                delay_source,
            } => {
                if error
                    .downcast_ref::<llm::stream::IncompleteStream>()
                    .is_some()
                    || error
                        .downcast_ref::<llm::anthropic::IncompleteStream>()
                        .is_some()
                {
                    on_notice(
                        "Provider stream disconnected or was incomplete; discarding the partial reply and retrying. No partial tool calls will execute.",
                    );
                }
                (delay, reason, delay_source)
            }
            llm::retry::Decision::Stop(Some(message)) => return Err(error.context(message)),
            llm::retry::Decision::Stop(None) => return Err(error),
        };
        // Waiting out this budget cannot produce a useful retry or help a ready fallback.
        if retry_policy
            .remaining(state.budget_elapsed())
            .is_some_and(|left| delay >= left)
        {
            return Err(error.context(
                "provider retry delay exceeds the remaining elapsed-time budget; the request was not replayed",
            ));
        }
        let cause = format!("{error:#}");
        let cause = cause.lines().next().unwrap_or("").trim();
        let cause: String = if cause.chars().count() > 160 {
            cause
                .chars()
                .take(159)
                .chain(std::iter::once('…'))
                .collect()
        } else {
            cause.to_owned()
        };
        // How long the failed attempt ran, so a full silence limit and a quick refusal read differently.
        let cause = format!(
            "{cause} (after {:.1}s)",
            attempt_started.elapsed().as_secs_f64()
        );
        on_notice(&format!(
            "{reason} ({delay_source}): {cause}; retrying in {:.1}s (attempt {}/{})",
            delay.as_secs_f64(),
            attempt + 1,
            retry_policy.attempts(&class)
        ));
        let pending = self.retry_control.begin_wait();
        if !on_event(&llm::StreamEvent::Retry { waiting: true }) {
            return Err(llm::Interrupted.into());
        }
        let bounded_wait = retry_policy
            .remaining(state.budget_elapsed())
            .map_or(delay, |left| delay.min(left));
        pending.wait(bounded_wait, interrupt)?;
        if pending.requested() {
            state.skip_cooldown_for = Some(route);
        }
        if retry_policy
            .remaining(state.budget_elapsed())
            .is_some_and(|left| left.is_zero())
        {
            return Err(error.context(
                "provider retry elapsed-time budget exhausted; the request was not replayed",
            ));
        }
        Ok(())
    }
    /// Renew the ChatGPT sign-in now; `None` when the renewal failed or is not permitted yet.
    fn renew_chatgpt(
        &self,
        user_dir: &std::path::Path,
        account: &str,
        interrupt: &Arc<AtomicBool>,
    ) -> Option<llm::chatgpt::Renewal> {
        #[cfg(any(test, feature = "test-support"))]
        let renewed = llm::chatgpt::renew_access_at(
            user_dir,
            Some(account),
            Arc::clone(interrupt),
            self.chatgpt_token_url.as_deref()?,
        );
        #[cfg(not(any(test, feature = "test-support")))]
        let renewed = llm::chatgpt::renew_access(user_dir, Some(account), Arc::clone(interrupt));
        renewed.ok().flatten()
    }
    fn failover_chatgpt_account(
        &mut self,
        state: &mut RetryState,
        req: &llm::Chat,
        model: &str,
    ) -> Result<AccountFailover> {
        let ProviderKind::ChatGpt { user_dir, .. } = &self.kind else {
            return Ok(AccountFailover::Unavailable);
        };
        let allowed = self
            .steering_config
            .as_ref()
            .and_then(|config| config.chatgpt_allowed_accounts.as_ref());
        if let Some(candidate) = llm::chatgpt::accounts(user_dir)?
            .into_iter()
            .find(|account| {
                account.signed_in
                    && !state.tried_accounts.contains(&account.client_id)
                    && allowed.is_none_or(|set| set.contains(&account.client_id))
            })
        {
            // A request does not own the persistent session/role binding. Changing only
            // its auth would stamp B-owned history into an A-bound conversation. An
            // operator must explicitly select/rebind a clean session instead.
            if self.session_bound
                || self.prompt_cache_key.is_some()
                || llm::responses::has_native_history(req)
            {
                return Ok(AccountFailover::IdentityConflict);
            }
            // The request was prepared using this profile. Failover must not silently
            // change capabilities, image handling or token budgets halfway through it.
            if self
                .steering_config
                .as_ref()
                .and_then(|config| config.active_model_profile())
                .is_none()
            {
                let candidate_profile = llm::chatgpt::scoped_model_profile(
                    user_dir,
                    Some(&candidate.client_id),
                    model,
                )?;
                ensure!(
                    serde_json::to_value(&candidate_profile)?
                        == serde_json::to_value(&self.profile)?,
                    "ChatGPT account failover requires a different model profile; explicitly select the account and rebuild the backend before retrying"
                );
            }
            state.tried_accounts.insert(candidate.client_id.clone());
            state.active_account = Some(candidate.client_id);
            // Unbound portable requests have no external identity to reconcile. Pin
            // the backend as well as this attempt, even if the next attempt fails:
            // the next request must not revert to the rejected account.
            self.account_id = state.active_account.clone();
            return Ok(AccountFailover::Rebound);
        }
        Ok(AccountFailover::Unavailable)
    }
}
