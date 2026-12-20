use super::*;
use crate::config::settings_store::write_private;
use crate::config::types::EndpointConfig;
use tempfile::TempDir;

const KEY_ENV: &str = "DIAL_BACKEND_AUTH_TEST_UNUSED_KEY";
const OPENAI_URL: &str = "https://api.openai.com/v1";

#[test]
fn reset_provider_cannot_reconnect_from_an_old_explicit_endpoint() {
    for id in ["docker-model-runner", "mlx-serve"] {
        let mut fixture = Fixture::new(id, "http://127.0.0.1:1/v1");
        fixture.config.providers.insert(
            id.into(),
            llm::model_config::ProviderSpec {
                enabled: false,
                ..Default::default()
            },
        );
        let error = make_backend(&fixture.config)
            .err()
            .expect("reset provider must require setup before backend construction");
        assert!(error.to_string().contains("not set up"), "{error}");
    }
}

#[test]
fn retired_github_models_is_refused_but_a_custom_endpoint_under_its_id_still_builds() {
    // (endpoint, refused): the bare id and the retired host fail with the reason; an endpoint the
    // user configured elsewhere under the old id is theirs and still builds.
    for (base_url, refused) in [
        (None, true),
        (Some("https://models.github.ai/inference"), true),
        (Some("https://gateway.example.invalid/v1"), false),
    ] {
        let mut fixture = Fixture::new("github-models", base_url.unwrap_or(OPENAI_URL));
        match base_url {
            Some(url) => fixture.save_key(url),
            None => fixture.config.endpoint = None,
        }
        match make_backend(&fixture.config) {
            Ok(_) => assert!(!refused, "{base_url:?} must be refused"),
            Err(error) => {
                assert!(refused, "{base_url:?}: {error:#}");
                assert!(error.to_string().contains("retired"), "{error:#}");
            }
        }
    }
}

#[test]
fn saved_github_models_selection_still_loads_and_reports_retirement() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    std::fs::create_dir(&project).unwrap();
    let layout =
        crate::config::paths::Layout::with_user_dir(&project, root.path().join("home")).unwrap();
    let config = Config::from_table(
        &layout,
        toml::from_str("provider = 'github-models'\nmodel = 'openai/gpt-4.1'\n").unwrap(),
    )
    .expect("a saved selection of a retired provider must not break config loading");
    assert_eq!(config.provider.as_deref(), Some("github-models"));
    let error = make_backend(&config).err().expect("retired provider");
    assert!(error.to_string().contains("retired"), "{error:#}");
}
struct Fixture {
    _root: TempDir,
    config: Config,
}

impl Fixture {
    fn new(provider: &str, base_url: &str) -> Self {
        // Never consult an operator's shared subscription store or credential variable.
        assert!(std::env::var_os(crate::config::paths::SUBSCRIPTION_AUTH_HOME).is_none());
        assert!(std::env::var_os(KEY_ENV).is_none());
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("project");
        std::fs::create_dir(&project).unwrap();
        let config = Config {
            provider: Some(provider.into()),
            model: "fixture-model".into(),
            user_dir: root.path().join("private"),
            state_dir: root.path().join("state"),
            project_root: project,
            endpoint: Some(EndpointConfig {
                base_url: base_url.into(),
                api_key_env: Some(KEY_ENV.into()),
                headers: None,
                protocol: None,
                account_id: None,
                allow_insecure: false,
            }),
            ..Default::default()
        };
        crate::platform::atomic::private_dir(&config.user_dir).unwrap();
        Self {
            _root: root,
            config,
        }
    }

    fn save_key(&self, base_url: &str) {
        llm::catalog::save_credential(&self.config.user_dir, base_url, "fixture-api-key").unwrap();
    }

    fn claude_sign_in(&self) {
        write_private(
            &llm::anthropic_oauth::credential_path(&self.config.user_dir),
            &serde_json::to_vec(&json!({"tokens": {
                "access_token": "fixture-access-token",
                "refresh_token": "fixture-refresh-token",
                "expires_at": 4102444800_u64
            }}))
            .unwrap(),
        )
        .unwrap();
    }
}

fn uses_claude_subscription(backend: &Backend) -> bool {
    matches!(
        backend.test_provider_kind(),
        ProviderKind::AnthropicSubscription { .. }
    )
}

#[test]
fn canonical_anthropic_subscription_precedes_saved_key() {
    let fixture = Fixture::new("anthropic", llm::anthropic::BASE_URL);
    fixture.save_key(llm::anthropic::BASE_URL);
    fixture.claude_sign_in();
    assert!(uses_claude_subscription(
        &make_backend(&fixture.config).unwrap()
    ));
    assert_eq!(
        llm::catalog::credential_token(&fixture.config.user_dir, llm::anthropic::BASE_URL)
            .unwrap()
            .as_deref(),
        Some("fixture-api-key")
    );
}

#[test]
fn canonical_anthropic_subscription_ignores_explicit_api_key_env() {
    let fixture = Fixture::new("anthropic", llm::anthropic::BASE_URL);
    fixture.claude_sign_in();
    // The explicit variable is absent and there is no saved key: resolving API credentials fails.
    assert!(
        llm::catalog::resolve_credential(
            &fixture.config.user_dir,
            llm::anthropic::BASE_URL,
            Some(KEY_ENV),
        )
        .is_err()
    );
    assert!(uses_claude_subscription(
        &make_backend(&fixture.config).unwrap()
    ));
}

#[test]
fn anthropic_signout_restores_saved_api_key_route() {
    let fixture = Fixture::new("anthropic", llm::anthropic::BASE_URL);
    fixture.save_key(llm::anthropic::BASE_URL);
    fixture.claude_sign_in();
    assert!(uses_claude_subscription(
        &make_backend(&fixture.config).unwrap()
    ));
    llm::anthropic_oauth::sign_out(&fixture.config.user_dir).unwrap();
    assert!(!uses_claude_subscription(
        &make_backend(&fixture.config).unwrap()
    ));
    assert_eq!(
        llm::catalog::resolve_credential(
            &fixture.config.user_dir,
            llm::anthropic::BASE_URL,
            Some(KEY_ENV)
        )
        .unwrap()
        .as_deref(),
        Some("fixture-api-key")
    );
}

#[test]
fn custom_anthropic_endpoint_uses_key_despite_canonical_subscription() {
    let url = "https://anthropic-proxy.example.invalid/v1";
    let fixture = Fixture::new("anthropic", url);
    fixture.save_key(url);
    fixture.claude_sign_in();
    let backend = make_backend(&fixture.config).unwrap();
    assert!(!uses_claude_subscription(&backend));
    assert!(
        matches!(backend.test_provider_kind(), ProviderKind::AnthropicEndpoint { base_url, api_key, .. }
        if base_url == url && api_key.as_deref() == Some("fixture-api-key"))
    );
    assert!(llm::anthropic_oauth::signed_in_checked(&fixture.config.user_dir).unwrap());
}

#[test]
fn corrupt_anthropic_subscription_does_not_fall_back_to_saved_key() {
    let fixture = Fixture::new("anthropic", llm::anthropic::BASE_URL);
    fixture.save_key(llm::anthropic::BASE_URL);
    write_private(
        &llm::anthropic_oauth::credential_path(&fixture.config.user_dir),
        b"not valid JSON",
    )
    .unwrap();
    assert!(make_backend(&fixture.config).is_err());
}

#[test]
fn openai_key_route_is_separate_from_signed_in_chatgpt() {
    let fixture = Fixture::new("openai", OPENAI_URL);
    fixture.save_key(OPENAI_URL);
    llm::chatgpt::test_account(&fixture.config.user_dir, false);
    let backend = make_backend(&fixture.config).unwrap();
    assert!(backend.account_id().is_none());
    assert!(
        matches!(backend.test_provider_kind(), ProviderKind::Endpoint { base_url, api_key, .. }
        if base_url == OPENAI_URL && api_key.as_deref() == Some("fixture-api-key"))
    );
    assert!(llm::chatgpt::resolve_account(&fixture.config.user_dir, None).is_ok());
}

#[test]
fn opus_to_gpt_accepts_only_the_active_discovered_account() {
    use crate::llm::model_config::ModelSelection;
    let mut fixture = Fixture::new("anthropic", llm::anthropic::BASE_URL);
    fixture.config.model = "claude-opus-4-6".into();
    fixture.claude_sign_in();
    llm::chatgpt::test_account(&fixture.config.user_dir, false);
    let config = &fixture.config;
    let backend = make_backend(config).unwrap();
    assert!(uses_claude_subscription(&backend));
    let version = crate::config::types::Version {
        id: 0,
        parent: None,
        kind: "config".into(),
        harness: config.harness.clone(),
        adapter: None,
        status: "active".into(),
    };
    let mut agent =
        Agent::hermetic(config, backend, &version, &config.project_root, None, None).unwrap();
    let mut gpt = ModelSelection {
        provider: "chatgpt".into(),
        model: "gpt-5".into(),
        base_url: Some(llm::chatgpt::BASE_URL.into()),
        account_id: Some("oaiapp_test".into()),
        ..Default::default()
    };
    agent.switch_model(&gpt, None).unwrap();
    assert_eq!(
        agent.backend.as_ref().unwrap().account_id(),
        Some("oaiapp_test")
    );
    agent.effective_config().validate().unwrap();
    agent.reset_thinking().unwrap();
    agent.switch_model(&config.selection(), None).unwrap();
    assert!(uses_claude_subscription(agent.backend.as_ref().unwrap()));
    assert!(config.chatgpt_pinned_accounts.is_empty());
    gpt.account_id = Some("other".into());
    assert!(agent.switch_model(&gpt, None).is_err());
    assert!(uses_claude_subscription(agent.backend.as_ref().unwrap()));
    let mut restricted = config.clone();
    restricted.chatgpt_allowed_accounts = Some(Default::default());
    gpt.account_id = Some("oaiapp_test".into());
    assert!(
        crate::agent::modes::switch::switched_config(&restricted, &gpt, None)
            .and_then(|next| make_backend(&next))
            .is_err()
    );
}

#[test]
fn chatgpt_never_falls_back_to_openai_key_when_subscription_is_missing_or_signed_out() {
    let mut fixture = Fixture::new("chatgpt", llm::chatgpt::BASE_URL);
    fixture.config.endpoint.as_mut().unwrap().api_key_env = None;
    fixture.save_key(OPENAI_URL);
    assert!(make_backend(&fixture.config).is_err());

    llm::chatgpt::test_account(&fixture.config.user_dir, false);
    let backend = make_backend(&fixture.config).unwrap();
    assert_eq!(backend.account_id(), Some("oaiapp_test"));
    // A signed-out remembered account is distinct from a missing account store.
    let path = llm::chatgpt::credential_path(&fixture.config.user_dir);
    let mut state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    state["accounts"]["oaiapp_test"]["tokens"] = Value::Null;
    write_private(&path, &serde_json::to_vec(&state).unwrap()).unwrap();
    assert!(make_backend(&fixture.config).is_err());
    assert_eq!(
        llm::catalog::credential_token(&fixture.config.user_dir, OPENAI_URL)
            .unwrap()
            .as_deref(),
        Some("fixture-api-key")
    );
}

fn select_auth(fixture: &mut Fixture, method: llm::model_config::AuthMethod) {
    fixture.config.providers.insert(
        fixture.config.provider.clone().unwrap(),
        llm::model_config::ProviderSpec {
            base_url: fixture.config.endpoint.as_ref().unwrap().base_url.clone(),
            auth: method,
            ..Default::default()
        },
    );
}

#[test]
fn explicit_api_key_keeps_subscription_signed_in_and_bypasses_corrupt_state() {
    let mut fixture = Fixture::new("anthropic", llm::anthropic::BASE_URL);
    fixture.save_key(llm::anthropic::BASE_URL);
    fixture.claude_sign_in();
    select_auth(&mut fixture, llm::model_config::AuthMethod::ApiKey);
    let assert_key_route = || {
        let backend = make_backend(&fixture.config).unwrap();
        assert!(
            matches!(backend.test_provider_kind(), ProviderKind::AnthropicEndpoint { api_key, .. }
            if api_key.as_deref() == Some("fixture-api-key"))
        );
    };
    assert_key_route();
    assert!(llm::anthropic_oauth::signed_in_checked(&fixture.config.user_dir).unwrap());
    write_private(
        &llm::anthropic_oauth::credential_path(&fixture.config.user_dir),
        b"corrupt-sign-in",
    )
    .unwrap();
    assert_key_route();
}

#[test]
fn explicit_subscription_stays_selected_after_signout_despite_saved_key() {
    let mut fixture = Fixture::new("anthropic", llm::anthropic::BASE_URL);
    fixture.save_key(llm::anthropic::BASE_URL);
    fixture.claude_sign_in();
    select_auth(&mut fixture, llm::model_config::AuthMethod::OAuth);
    assert!(uses_claude_subscription(
        &make_backend(&fixture.config).unwrap()
    ));
    llm::anthropic_oauth::sign_out(&fixture.config.user_dir).unwrap();
    // The subscription backend will report missing credentials at dispatch, not bill the API key.
    assert!(uses_claude_subscription(
        &make_backend(&fixture.config).unwrap()
    ));
    assert_eq!(
        llm::catalog::credential_token(&fixture.config.user_dir, llm::anthropic::BASE_URL)
            .unwrap()
            .as_deref(),
        Some("fixture-api-key")
    );
}

#[test]
fn generic_oauth_and_api_key_can_be_selected_independently() {
    let flow = llm::oauth::flow("kimi-code").unwrap();
    let mut fixture = Fixture::new(flow.id, flow.base_url);
    fixture.save_key(flow.base_url);
    let path = fixture.config.user_dir.join("oauth-kimi-code.json");
    write_private(
        &path,
        &serde_json::to_vec(&llm::oauth::Credentials {
            access: "fixture-oauth-access".into(),
            expires_at_ms: u64::MAX,
            ..Default::default()
        })
        .unwrap(),
    )
    .unwrap();
    select_auth(&mut fixture, llm::model_config::AuthMethod::ApiKey);
    let backend = make_backend(&fixture.config).unwrap();
    assert!(
        matches!(backend.test_provider_kind(), ProviderKind::Endpoint { api_key, .. }
        if api_key.as_deref() == Some("fixture-api-key"))
    );
    assert!(llm::oauth::signed_in(&fixture.config.user_dir, flow.id));
    select_auth(&mut fixture, llm::model_config::AuthMethod::OAuth);
    let assert_signin_route = |config| {
        let backend = make_backend(config).unwrap();
        assert!(matches!(
            backend.test_provider_kind(),
            ProviderKind::Endpoint { api_key: None, .. }
        ));
    };
    assert_signin_route(&fixture.config);
    llm::oauth::sign_out(&fixture.config.user_dir, flow.id).unwrap();
    assert_signin_route(&fixture.config);
    select_auth(&mut fixture, llm::model_config::AuthMethod::ApiKey);
    write_private(&path, b"corrupt-sign-in").unwrap();
    assert!(make_backend(&fixture.config).is_ok());
}

#[test]
fn explicit_subscription_refuses_custom_anthropic_endpoint() {
    let mut fixture = Fixture::new("anthropic", "https://proxy.example/v1");
    fixture.save_key("https://proxy.example/v1");
    select_auth(&mut fixture, llm::model_config::AuthMethod::OAuth);
    assert!(make_backend(&fixture.config).is_err());
}

#[test]
fn bundled_model_wire_applies_only_on_the_bundled_route() {
    use llm::model_config::ApiProtocol;
    const ZEN: &str = "https://opencode.ai/zen/v1";
    let protocol = |base: &str, protocol: Option<ApiProtocol>, model: &str| {
        let mut fixture = Fixture::new("opencode-zen", base);
        fixture.save_key(base);
        fixture.config.model = model.into();
        fixture.config.endpoint.as_mut().unwrap().protocol = protocol;
        make_backend(&fixture.config).unwrap().test_protocol()
    };
    let chat = Some(ApiProtocol::ChatCompletions);
    assert_eq!(
        protocol(ZEN, chat, "claude-opus-4-8"),
        Some(ApiProtocol::Anthropic)
    );
    assert_eq!(protocol(ZEN, None, "gpt-5.5"), Some(ApiProtocol::Responses));
    assert_eq!(protocol(ZEN, chat, "glm-5.2"), chat);
    assert_eq!(
        protocol(ZEN, Some(ApiProtocol::Responses), "claude-opus-4-8"),
        Some(ApiProtocol::Responses)
    );
    assert_eq!(
        protocol("https://proxy.example/v1", chat, "claude-opus-4-8"),
        chat
    );
}

#[test]
fn gemini_requests_and_streams_thought_summaries_without_a_saved_profile() {
    use std::sync::{Arc, atomic::AtomicBool};
    const SSE: &str = concat!(
        "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"Summary.\",\"thought\":true}]}}]}\n\n",
        "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"Answer.\"}]},\"finishReason\":\"STOP\"}]}\n\n",
    );
    let server = llm::fake::serve(vec![llm::fake::Script::Sse(SSE.into())]);
    let mut fixture = Fixture::new("gemini", &server.url);
    fixture.save_key(&server.url);
    fixture.config.model = "gemini-2.5-flash".into();
    assert!(fixture.config.active_model_profile().is_none());
    let mut backend = make_backend(&fixture.config).unwrap();
    let chat = llm::Chat {
        messages: vec![json!({"role":"user","content":"Solve the example"})],
        tools: vec![],
        temperature: 0.2,
        max_tokens: 4096,
        seed: None,
    };
    let mut thinking = String::new();
    let reply = backend
        .chat_with_control_events(
            None,
            &chat,
            llm::Limits {
                timeout_secs: 5,
                interrupt: Arc::new(AtomicBool::new(false)),
            },
            None,
            &mut |_| {},
            &mut |event| {
                if let llm::StreamEvent::Reasoning(delta) = event {
                    thinking.push_str(delta);
                }
                true
            },
        )
        .unwrap();
    let body = llm::fake::body(&server.requests().remove(0));
    assert_eq!(
        body["generationConfig"]["thinkingConfig"],
        json!({"includeThoughts":true})
    );
    assert_eq!(thinking, "Summary.");
    assert_eq!(reply.reasoning, "Summary.");
    assert_eq!(reply.text, "Answer.");

    fixture.config.model = "gemini-2.0-flash".into();
    assert!(
        make_backend(&fixture.config)
            .unwrap()
            .model_profile()
            .is_none()
    );
    fixture.config.model = "gemini-2.5-flash".into();
    fixture.config.endpoint.as_mut().unwrap().protocol =
        Some(llm::model_config::ApiProtocol::ChatCompletions);
    assert!(
        make_backend(&fixture.config)
            .unwrap()
            .model_profile()
            .is_none()
    );
}
