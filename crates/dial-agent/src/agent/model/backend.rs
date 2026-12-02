//! Model backend construction: the resident `Runtime`, provider backends and session-scoped auth and memory authority.

use crate::agent::*;

/// Holds the model backend between runs so a local server stays resident.
pub struct Runtime {
    pub(in crate::agent) backend: Option<Backend>,
}

impl Runtime {
    pub fn new() -> Self {
        Self { backend: None }
    }

    pub fn backend(&mut self, config: &Config) -> Result<&mut Backend> {
        if self.backend.is_none() {
            self.backend = Some(make_backend(config)?);
        }
        self.backend.as_mut().context("backend missing")
    }
    pub fn usage(&mut self, config: &Config) -> Result<llm::usage::Groups> {
        Ok(self.backend(config)?.usage_scope_snapshot())
    }

    /// Move the resident backend out; a later `backend()` rebuilds it on demand.
    pub fn take_backend(&mut self, config: &Config) -> Result<Backend> {
        if let Some(backend) = self.backend.take() {
            return Ok(backend);
        }
        make_backend(config)
    }

    pub fn release(&mut self) {
        if let Some(backend) = self.backend.as_mut() {
            backend.release();
        }
        self.backend = None;
    }
}

impl Default for Runtime {
    fn default() -> Self {
        Self::new()
    }
}

/// `requested` output tokens (0 = provider-resolved) as `backend` will send them, capped by the
/// active profile's explicit `max_tokens`. Role and side requests use this so a profile limit
/// also bounds a caller's fixed budget.
pub(crate) fn profile_capped_output(backend: &Backend, requested: u32) -> u32 {
    let output = backend.output_budget(requested);
    backend
        .model_profile()
        .and_then(|profile| profile.max_tokens)
        .filter(|limit| *limit > 0)
        .map_or(output, |limit| output.min(limit))
}

/// A missing or ambiguous on-disk checkpoint can be repaired in the model picker. Other
/// initialization errors (authorization, settings, session state) must not be suppressed.
#[derive(Debug, thiserror::Error)]
#[error("{0:#}")]
pub struct LocalWeightsUnavailable(anyhow::Error);

pub fn make_backend(config: &Config) -> Result<Backend> {
    config.require_model()?;
    let provider = config.provider.as_deref().unwrap_or_default();
    ensure!(
        !config
            .providers
            .get(&config.selection().provider)
            .is_some_and(llm::model_config::ProviderSpec::is_reset),
        "provider is not set up; configure it in /providers before using its models"
    );
    let method = config
        .providers
        .get(provider)
        .map(|spec| spec.auth)
        .unwrap_or_default();
    // A custom Anthropic endpoint never inherits the canonical subscription's credentials.
    let custom_anthropic = provider == "anthropic"
        && config
            .endpoint
            .as_ref()
            .is_some_and(|e| e.base_url != llm::anthropic::BASE_URL);
    ensure!(
        !custom_anthropic || method != llm::model_config::AuthMethod::OAuth,
        "Claude subscription requires its official endpoint; select API-key authentication for a custom endpoint"
    );
    let signed_route = !custom_anthropic && llm::oauth::selected_auth(&config.user_dir, provider, method)
        .context("Cannot select authentication; repair sign-in in /providers or explicitly select API key")?;
    let subscription_auth = if signed_route && matches!(provider, "anthropic" | "chatgpt") {
        crate::config::paths::subscription_auth_dir(&config.user_dir)?
    } else {
        config.user_dir.clone()
    };
    let requested_account = config
        .endpoint
        .as_ref()
        .and_then(|e| e.account_id.as_deref());
    ensure!(
        requested_account.is_none() || config.provider.as_deref() == Some("chatgpt"),
        "account_id is supported only for ChatGPT; Anthropic has one account"
    );
    let account_id = if config.provider.as_deref() == Some("chatgpt") {
        if let Some(id) = requested_account {
            ensure!(
                config.chatgpt_pinned_accounts.contains(id),
                "ChatGPT account_id is not authorized by private global policy"
            );
        }
        let id = llm::chatgpt::resolve_account(&subscription_auth, requested_account)?;
        ensure!(
            config
                .chatgpt_allowed_accounts
                .as_ref()
                .is_none_or(|ids| ids.contains(&id)),
            "ChatGPT account is restricted by private global policy"
        );
        Some(id)
    } else {
        None
    };
    let oauth = signed_route
        .then(|| llm::oauth::Binding::selected(&config.user_dir, provider))
        .flatten();
    // A bundled model its provider serves over another wire (OpenCode's Claude models over
    // Messages, GPT models over Responses) takes that protocol, but only on the provider's
    // bundled API-key route; an operator-set endpoint or protocol is kept.
    let model_protocol = match (&config.provider, &config.endpoint) {
        (Some(provider), Some(endpoint)) if oauth.is_none() => llm::catalog::model_protocol(
            provider,
            &endpoint.base_url,
            endpoint.protocol,
            &config.model,
        ),
        _ => None,
    };
    let kind = match (&config.provider, &config.endpoint) {
        (Some(provider), _) if provider == crate::llm::chatgpt::PROVIDER => {
            if let Some(endpoint) = &config.endpoint {
                ensure!(
                    endpoint.base_url == crate::llm::chatgpt::BASE_URL
                        && endpoint.api_key_env.is_none()
                        && endpoint
                            .protocol
                            .is_none_or(|p| p == llm::model_config::ApiProtocol::Responses),
                    "ChatGPT subscription uses its official Responses endpoint and OAuth credentials only"
                );
            }
            ProviderKind::ChatGpt {
                model: config.model.clone(),
                user_dir: subscription_auth.clone(),
            }
        }
        (Some(provider), Some(endpoint))
            if provider == "anthropic"
                && endpoint.base_url == crate::llm::anthropic::BASE_URL
                && signed_route =>
        {
            ensure!(
                endpoint
                    .protocol
                    .is_none_or(|p| p == llm::model_config::ApiProtocol::Anthropic),
                "Claude subscription requires the Anthropic protocol"
            );
            ProviderKind::AnthropicSubscription {
                model: config.model.clone(),
                user_dir: subscription_auth.clone(),
            }
        }
        (Some(provider), Some(endpoint)) if provider == "anthropic" => {
            ProviderKind::AnthropicEndpoint {
                base_url: endpoint.base_url.clone(),
                model: config.model.clone(),
                api_key: crate::llm::catalog::resolve_credential(
                    &config.user_dir,
                    &endpoint.base_url,
                    endpoint.api_key_env.as_deref(),
                )?,
            }
        }
        (Some(provider), _) if provider == crate::llm::apple::PROVIDER => ProviderKind::Apple,
        (_, None) => ProviderKind::Local {
            model_dir: crate::llm::catalog::resolve_local_model(&config.model)
                .map_err(LocalWeightsUnavailable)?,
        },
        (_, Some(endpoint)) => ProviderKind::Endpoint {
            base_url: endpoint.base_url.clone(),
            model: config.model.clone(),
            // A stored provider OAuth grant authenticates per request instead of an API key.
            api_key: if oauth.is_some() {
                None
            } else {
                crate::llm::catalog::resolve_credential(
                    &config.user_dir,
                    &endpoint.base_url,
                    endpoint.api_key_env.as_deref(),
                )?
            },
        },
    };
    let model_protocol = model_protocol.filter(|_| matches!(kind, ProviderKind::Endpoint { .. }));
    let layout = Layout {
        project_root: config.project_root.clone(),
        project_dir: config.project_root.join(".dial"),
        user_dir: config.user_dir.clone(),
        state_dir: config.state_dir.clone(),
    };
    let mut metadata_selection = config.selection();
    if metadata_selection.headers.is_none() {
        metadata_selection.headers = Some(config.request_headers().to_vec());
    }
    let metadata = llm::catalog::model_metadata(&layout, &metadata_selection);
    use llm::model_config::ApiProtocol;
    use llm::profiles::ReasoningApi;
    let protocol = model_protocol
        .or_else(|| config.endpoint.as_ref().and_then(|e| e.protocol))
        .or_else(|| oauth.as_ref().map(|binding| binding.flow().protocol))
        .or_else(|| config.provider.as_deref().map(ApiProtocol::builtin));
    let mut backend = Backend::new(
        kind,
        config.python.clone(),
        config.worker_timeout_secs.min(600),
    )
    .with_remote_idle_timeout(config.remote_model_idle_timeout_secs)
    .with_codex_websocket(config.codex_websocket)
    .with_protocol(protocol)
    .with_oauth(oauth)
    .with_headers(metadata_selection.headers.take().unwrap_or_default())?
    .with_allow_insecure(config.endpoint.as_ref().is_some_and(|e| e.allow_insecure))
    .with_metadata(metadata)
    .with_local_engine(config.local_engine())
    .with_steering(config)
    .with_secrets(&config.secrets, &config.user_dir)?
    .with_workspace(config.project_root.clone());
    if let Some(endpoint) = &config.endpoint {
        backend = backend.with_credential_source(
            &config.user_dir,
            &endpoint.base_url,
            endpoint.api_key_env.as_deref(),
        );
        // A provider may declare further keys; they pool with the endpoint's own variable.
        if let Some(spec) = config
            .provider
            .as_ref()
            .and_then(|id| config.providers.get(id))
            .filter(|spec| !spec.api_key_envs.is_empty())
        {
            backend = backend.with_key_pool(
                endpoint
                    .api_key_env
                    .iter()
                    .chain(spec.api_key_envs.iter())
                    .cloned(),
            );
        }
    }
    if let Some(id) = account_id {
        backend = backend.with_account(id);
    }
    if let Some(profile) = config.active_model_profile() {
        if signed_route && provider == "google-antigravity" {
            // Refresh the signed account's model-variant list before using a saved effort.
            if let Some(profile) = crate::config::thinking::reasoning_profile(config)? {
                backend = backend.with_profile(profile);
            }
        } else {
            backend = backend.with_profile(profile.clone());
        }
    } else if matches!(
        protocol,
        Some(ApiProtocol::Gemini | ApiProtocol::CloudCodeAssist | ApiProtocol::Antigravity)
    ) && let Some(mut profile) = crate::config::thinking::reasoning_profile(config)?
        && (matches!(
            profile.capabilities.reasoning,
            ReasoningApi::GeminiBudget | ReasoningApi::GeminiLevel
        ) || (signed_route
            && provider == "google-antigravity"
            && profile.capabilities.reasoning == ReasoningApi::AntigravityModelVariant))
    {
        // Request the model's thought summaries without overriding its default effort.
        // Model variants keep selecting effort through their wire IDs.
        profile.reasoning_effort = None;
        backend = backend.with_profile(profile);
    } else if config.provider.as_deref() == Some(llm::chatgpt::PROVIDER)
        && let Some(profile) = llm::chatgpt::scoped_model_profile(
            &subscription_auth,
            backend.account_id(),
            &config.model,
        )?
    {
        backend = backend.with_profile(profile);
    }
    if let Some(namespace) = &config.provider_cache_namespace {
        backend = backend.with_cache_namespace(namespace, config)?;
    }
    Ok(backend)
}

pub fn make_session_backend(config: &Config, session: &Session) -> Result<Backend> {
    let mut scoped = config.clone();
    if config.provider.as_deref() == Some("chatgpt")
        && let Some(id) =
            session.control_state()["provider_identity"]["selection"]["account_id"].as_str()
    {
        ensure!(
            config
                .chatgpt_allowed_accounts
                .as_ref()
                .is_none_or(|ids| ids.contains(id)),
            "ChatGPT account is restricted by private global policy"
        );
        scoped = config.with_account_id(id);
        scoped.chatgpt_pinned_accounts.insert(id.to_owned());
    }
    make_backend(&scoped).map(|backend| backend.with_session_id(session.id().to_owned()))
}

/// A backend with no usable model: the shell runs, and every model request fails with `reason`
/// and a pointer to `/model`. Used when the user skips first-run setup or the configured model
/// cannot be built.
pub fn unconfigured_backend(config: &Config, reason: &str) -> Backend {
    Backend::new(
        ProviderKind::Unconfigured {
            reason: reason.to_owned(),
        },
        config.python.clone(),
        config.worker_timeout_secs.min(600),
    )
}

pub(in crate::agent) fn session_auth_config(
    config: &Config,
    backend: &Backend,
    session: &mut Session,
) -> Result<Config> {
    let mut state = session.control_state();
    let scoped = session_auth_control(config, backend, session.id(), &mut state)?;
    session.set_control_state(state)?;
    Ok(scoped)
}

pub(in crate::agent) fn session_auth_control(
    config: &Config,
    backend: &Backend,
    session_id: &str,
    state: &mut Value,
) -> Result<Config> {
    let mut scoped = config.clone();
    if let Some(id) = backend.account_id() {
        scoped = config.with_account_id(id);
        scoped.chatgpt_pinned_accounts.insert(id.to_owned());
    }
    if !state.is_object() {
        *state = json!({});
    }
    scoped.provider_cache_namespace = Some(format!(
        "{}:history:{}",
        session_id,
        state["provider_identity"]["history_generation"]
            .as_u64()
            .unwrap_or(0)
    ));
    let saved = state["provider_identity"]["role_accounts"].clone();
    let mut roles = serde_json::Map::new();
    for (role, selection) in &mut scoped.model_roles {
        if selection.provider != "chatgpt" {
            continue;
        }
        let old = saved.get(role).unwrap_or(&Value::Null);
        let remembered = (old["provider"] == selection.provider && old["model"] == selection.model)
            .then(|| old["account_id"].as_str())
            .flatten();
        let implicit =
            selection.account_id.is_none() && (remembered.is_none() || old["implicit"] == true);
        let id = llm::chatgpt::resolve_account(
            &config.user_dir,
            remembered
                .or(selection.account_id.as_deref())
                .or(backend.account_id()),
        )?;
        ensure!(
            config
                .chatgpt_allowed_accounts
                .as_ref()
                .is_none_or(|ids| ids.contains(&id)),
            "ChatGPT role account is restricted by private global policy"
        );
        ensure!(
            implicit
                || backend.account_id() == Some(id.as_str())
                || config.chatgpt_pinned_accounts.contains(&id),
            "ChatGPT role account is not authorized by private global policy"
        );
        selection.account_id = Some(id.clone());
        scoped.chatgpt_pinned_accounts.insert(id);
        let mut identity = serde_json::to_value(&*selection)?;
        identity["implicit"] = json!(implicit);
        roles.insert(role.clone(), identity);
    }
    state["provider_identity"]["role_accounts"] = Value::Object(roles);
    Ok(scoped)
}
pub(in crate::agent) fn memory_authority(
    session: &Session,
    task_depth: usize,
) -> crate::storage::memory_backend::MemoryAuthority {
    let history_generation = session.context_history_generation();
    crate::storage::memory_backend::MemoryAuthority {
        session_id: session.id().to_owned(),
        branch_id: format!("{}:history:{history_generation}", session.id()),
        revision: session.memory_revision().unwrap_or("root").to_owned(),
        task_depth,
    }
}

pub(in crate::agent) fn memory_authority_matches(
    session: &Session,
    authority: &crate::storage::memory_backend::MemoryAuthority,
    task_depth: usize,
) -> bool {
    if authority.session_id != session.id()
        || authority.revision != session.memory_revision().unwrap_or("root")
        || authority.task_depth != task_depth
    {
        return false;
    }
    let Some(generation) = authority
        .branch_id
        .strip_prefix(session.id())
        .and_then(|tail| tail.strip_prefix(":history:"))
    else {
        return false;
    };
    !generation.is_empty()
        && generation.bytes().all(|byte| byte.is_ascii_digit())
        && (generation.len() == 1 || !generation.starts_with('0'))
        && generation.parse::<u64>().ok() == Some(session.context_history_generation())
}

#[cfg(test)]
mod tests;
