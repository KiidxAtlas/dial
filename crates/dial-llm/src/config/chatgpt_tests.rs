use super::*;

fn resolve(text: &str) -> Result<Config> {
    let project = tempfile::tempdir()?;
    let home = tempfile::tempdir()?;
    let layout = Layout::with_user_dir(project.path(), home.path().to_owned())?;
    Config::from_table(&layout, toml::from_str(text)?)
}

#[test]
fn chatgpt_picker_distinguishes_active_routes_from_persistent_authority() {
    use crate::llm::{chatgpt, model_config::ModelSelection};
    use settings_store::Scope;
    let project = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let layout = Layout::with_user_dir(project.path(), home.path().to_owned()).unwrap();
    let dir = paths::subscription_auth_dir(home.path()).unwrap();
    chatgpt::test_account(&dir, false);
    let cfg = Config::load(&layout, None).unwrap();
    let mut picked = ModelSelection::new("chatgpt", "picked");
    picked.base_url = Some(chatgpt::BASE_URL.into());
    picked.account_id = Some("oaiapp_test".into());
    assert!(cfg.with_selection(&picked).validate().is_err());
    cfg.with_runtime_selection(&picked)
        .unwrap()
        .validate()
        .unwrap();
    assert!(cfg.chatgpt_pinned_accounts.is_empty());
    let mut other = cfg.with_selection(&picked).with_account_id("other");
    other.chatgpt_pinned_accounts.insert("other".into());
    assert!(
        other
            .prepare_picker_save(&mut picked, "task", Scope::Project)
            .is_err()
    );
    let mut restricted = cfg.clone();
    restricted.chatgpt_allowed_accounts = Some(Default::default());
    for scope in [Scope::Global, Scope::Project] {
        assert!(
            restricted
                .prepare_picker_save(&mut picked, "main", scope)
                .is_err()
        );
    }
    let mut pinned = cfg.clone();
    pinned.chatgpt_pinned_accounts.insert("oaiapp_test".into());
    pinned
        .prepare_picker_save(&mut picked, "main", Scope::Project)
        .unwrap();
    assert_eq!(picked.account_id.as_deref(), Some("oaiapp_test"));
    cfg.prepare_picker_save(&mut picked, "main", Scope::Project)
        .unwrap();
    let changes = selection::changes(&cfg, &picked, "main").unwrap();
    let saved =
        settings_store::save_model_config(&layout, Scope::Project, &changes, "main").unwrap();
    assert_eq!(saved.selection().account_id, None);
    assert_eq!(saved.selection().provider, "chatgpt");
    picked.account_id = Some("stale".into());
    assert!(
        cfg.prepare_picker_save(&mut picked, "main", Scope::Global)
            .is_err()
    );
}

#[test]
fn chatgpt_global_vision_pins_respect_policy_and_project_boundaries() {
    let project = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let layout = Layout::with_user_dir(project.path(), home.path().to_owned()).unwrap();
    let empty = toml::Table::new();
    for feature in ["grounding", "image_embedding"] {
        let mut settings: toml::Table = toml::from_str(&format!(
            "[vision.{feature}]\nprovider='chatgpt'\nmodel='gpt-5'\naccount_id='workspace'\n"
        ))
        .unwrap();
        let check = |global: &toml::Table, project: &toml::Table| {
            Config::from_layers(&layout, global, project, &empty)
                .unwrap_err()
                .to_string()
        };
        assert!(check(&empty, &settings).contains("private global policy"));
        // ChatGPT uses Responses, not the vision tools' chat-completions protocol.
        assert!(check(&settings, &empty).contains("chat-completions"));
        settings.insert(
            "chatgpt_accounts".into(),
            toml::from_str::<toml::Value>("allowed=[]").unwrap(),
        );
        assert!(check(&settings, &empty).contains("private global policy"));
    }
}

#[test]
fn bundled_provider_ids_resolve_without_user_endpoint_configuration() {
    let together =
        resolve("provider='together'\nmodel='meta-llama/Llama-3.3-70B-Instruct-Turbo'\n").unwrap();
    let endpoint = together.endpoint.unwrap();
    assert_eq!(endpoint.base_url, "https://api.together.xyz/v1");
    assert_eq!(endpoint.api_key_env.as_deref(), Some("TOGETHER_API_KEY"));
    let selection = crate::llm::model_config::ModelSelection {
        provider: "fireworks".into(),
        model: "accounts/fireworks/models/llama-v3p1-70b-instruct".into(),
        ..Default::default()
    };
    let configured = resolve("model='local'\n")
        .unwrap()
        .with_selection(&selection);
    assert_eq!(
        configured.endpoint.unwrap().base_url,
        "https://api.fireworks.ai/inference/v1"
    );
}

#[test]
fn explicit_auth_selection_validates_and_survives_role_resolution() {
    use crate::llm::model_config::{AuthMethod, ModelSelection};
    let config = resolve("provider='anthropic'\nmodel='claude-test'\n[providers.anthropic]\nbase_url='https://api.anthropic.com'\nauth='api-key'\n").unwrap();
    assert_eq!(config.providers["anthropic"].auth, AuthMethod::ApiKey);
    let role = config.with_selection(&ModelSelection::new("anthropic", "claude-role"));
    assert_eq!(role.providers["anthropic"].auth, AuthMethod::ApiKey);
    for text in [
        "provider='anthropic'\nmodel='claude-test'\n[providers.anthropic]\nbase_url='https://proxy.example/v1'\nauth='oauth'\n",
        "provider='openai'\nmodel='test'\n[providers.openai]\nbase_url='https://api.openai.com/v1'\nauth='oauth'\n",
        "provider='chatgpt'\nmodel='test'\n[providers.chatgpt]\nbase_url='https://chatgpt.com/backend-api'\nauth='api-key'\n",
    ] {
        assert!(resolve(text).is_err());
    }
}
#[test]
fn context_window_accepts_auto_and_numeric_values() {
    assert_eq!(
        resolve("context_window='auto'\n").unwrap().context_window,
        131_072
    );
    assert_eq!(
        resolve("context_window=8192\n").unwrap().context_window,
        8192
    );
}

#[test]
fn context_auto_and_family_caps_follow_model_capacity_without_loading_weights() {
    use crate::llm::{chatgpt, model_config::ModelSelection};
    let project = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let layout = Layout::with_user_dir(project.path(), home.path().to_owned()).unwrap();
    chatgpt::test_account(home.path(), false);
    let load = |text: &str| Config::from_table(&layout, toml::from_str(text).unwrap()).unwrap();
    let before_discovery = load("provider='chatgpt'\nmodel='large'\n");
    assert_eq!(before_discovery.context_window, 131_072);
    chatgpt::test_catalog(
        home.path(),
        &serde_json::json!({"models":[
            {"slug":"large","context_window":272000},
            {"slug":"small","context_window":16000}
        ]}),
    );
    let bound = before_discovery.with_account_id("oaiapp_test");
    assert_eq!(bound.context_window, 272_000);
    assert_eq!(bound.requested_context_window(), None);
    let auto = load("provider='chatgpt'\nmodel='large'\ncontext_window='auto'\n");
    assert_eq!(auto.context_window, 272000);
    assert_eq!(
        toml::Table::try_from(&auto).unwrap()["context_window"].as_str(),
        Some("auto")
    );
    let capped = load(
        "provider='chatgpt'\nmodel='large'\ncloud_context_window=64000\nlocal_context_window=8192\n",
    );
    assert_eq!(capped.context_window, 64000);
    let small = ModelSelection {
        provider: "chatgpt".into(),
        model: "small".into(),
        ..Default::default()
    };
    assert_eq!(capped.with_selection(&small).context_window, 16000);
    let unknown = ModelSelection {
        provider: "chatgpt".into(),
        model: "unknown".into(),
        ..Default::default()
    };
    assert_eq!(auto.with_selection(&unknown).context_window, 131_072);
    assert_eq!(capped.with_selection(&unknown).context_window, 64000);
    let override_main = load(
        "provider='chatgpt'\nmodel='large'\ncontext_window=96000\ncloud_context_window=64000\n",
    );
    assert_eq!(
        override_main.with_account_id("oaiapp_test").context_window,
        96000
    );
    assert_eq!(override_main.context_window, 96000);
    assert_eq!(override_main.with_selection(&small).context_window, 16000);
    assert_eq!(
        load("provider='chatgpt'\nmodel='small'\ncontext_window=96000\n").context_window,
        16000
    );

    let model = home.path().join("local-model");
    std::fs::create_dir(&model).unwrap();
    std::fs::write(
        model.join("config.json"),
        r#"{"max_position_embeddings":131072}"#,
    )
    .unwrap();
    std::fs::write(model.join("model.safetensors"), b"metadata-only fixture").unwrap();
    let local = ModelSelection {
        model: model.to_string_lossy().into(),
        ..Default::default()
    };
    assert_eq!(auto.with_selection(&local).context_window, 131072);
    assert_eq!(capped.with_selection(&local).context_window, 8192);
    let server = ModelSelection {
        provider: "lm-studio".into(),
        model: "unknown".into(),
        base_url: Some("http://127.0.0.1:1234/v1".into()),
        ..Default::default()
    };
    assert_eq!(capped.with_selection(&server).context_window, 8192);
    assert_eq!(
        std::fs::read_dir(home.path())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().contains("process"))
            .count(),
        0
    );
}

#[test]
fn bare_cloud_selection_reads_capacity_only_from_its_resolved_endpoint() {
    use crate::llm::model_config::ModelSelection;
    let project = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let layout = Layout::with_user_dir(project.path(), home.path().to_owned()).unwrap();
    let config = Config::from_table(
        &layout,
        toml::from_str("[providers.hosted]\nbase_url='https://hosted.example/v1'\napi_key_env='TEST_HOSTED_KEY'\n").unwrap(),
    ).unwrap();
    let cache = serde_json::json!({"rows": [{
        "label": "deployment", "source": "cached", "available": true,
        "selection": {"provider": "hosted", "model": "deployment",
            "base_url": "https://hosted.example/v1", "api_key_env": "TEST_HOSTED_KEY",
            "context_window": 256000}
    }]});
    crate::config::settings_store::write_private(
        &crate::config::paths::model_catalog_file(home.path()),
        &serde_json::to_vec(&cache).unwrap(),
    )
    .unwrap();
    let mut pick = ModelSelection::new("hosted", "deployment");
    assert_eq!(config.with_selection(&pick).context_window, 256_000);
    pick.base_url = Some("https://other.example/v1".into());
    assert_eq!(config.with_selection(&pick).context_window, 131_072);
}

#[test]
fn context_settings_reject_invalid_caps_and_accept_legacy_numbers() {
    for key in [
        "context_window",
        "cloud_context_window",
        "local_context_window",
    ] {
        for invalid in ["2047", "2097153", "-1", "'banana'", "2.5"] {
            assert!(
                resolve(&format!("{key}={invalid}\n")).is_err(),
                "{key}={invalid}"
            );
        }
        assert!(resolve(&format!("{key}='auto'\n")).is_ok());
        assert!(resolve(&format!("{key}=64000\n")).is_ok());
        assert!(resolve(&format!("{key}=1050000\n")).is_ok());
        assert!(resolve(&format!("{key}=2000000\n")).is_ok());
    }
}

#[test]
fn inkling_companion_does_not_reduce_the_configured_local_window() {
    use crate::llm::local_runtime::LocalEngine;

    let root = tempfile::tempdir().unwrap();
    let model = root.path().join("Inkling-2-Mini-AD-Q4_K.gguf");
    let draft = root.path().join(crate::llm::local_format::INKLING_DRAFT);
    for file in [&model, &draft] {
        std::fs::write(file, b"GGUF").unwrap();
    }
    let mut config = resolve("local_context_window=128000").unwrap();
    let pick = crate::llm::model_config::ModelSelection::new("mlx", model.to_str().unwrap());
    config
        .local_model_engines
        .insert(LocalEngine::model_key(&pick.model), LocalEngine::Atomic);
    assert_eq!(config.with_selection(&pick).context_window, 128_000);
}

#[test]
fn profile_context_size_overrides_shared_caps_and_respects_capacity() {
    let config = resolve("provider='anthropic'\nmodel='claude-opus-5-5'\ncontext_window=32768\ncloud_context_window=64000\nmodel_profile='main'\n[model_profiles.main]\nprovider='anthropic'\nmodel='claude-opus-5-5'\ncontext_window=200000\n").unwrap();
    assert_eq!(config.context_window, 200_000);
    assert_eq!(config.requested_context_window(), Some(200_000));
    let mut selection = config.selection();
    selection.context_window = None;
    assert_eq!(config.with_selection(&selection).context_window, 200_000);

    let mut larger = config.clone();
    larger
        .model_profiles
        .get_mut("main")
        .unwrap()
        .context_window = Some(2_000_000);
    assert_eq!(larger.with_selection(&selection).context_window, 1_000_000);

    let mut reset = config.clone();
    reset.model_profiles.get_mut("main").unwrap().context_window = None;
    assert_eq!(reset.requested_context_window(), Some(32768));
    assert_eq!(reset.with_selection(&selection).context_window, 64000);

    selection.model = "another-model".into();
    let switched = config.with_selection(&selection);
    assert_eq!(switched.context_window, 64000);
    assert_eq!(switched.requested_context_window(), Some(64000));
    assert!(switched.active_model_profile().is_none());
}

#[test]
fn claude_context_resolves_on_load_and_selection_without_overriding_user_limits() {
    for model in ["claude-opus-5-5", "claude-sonnet-4-6"] {
        let config = resolve(&format!("provider='anthropic'\nmodel='{model}'\n")).unwrap();
        assert_eq!(config.context_window, 1_000_000, "{model}");
        let capped = resolve(&format!(
            "provider='anthropic'\nmodel='{model}'\ncontext_window=32768\n"
        ))
        .unwrap();
        assert_eq!(capped.context_window, 32768, "{model}: explicit cap");
        let mut selection = crate::llm::model_config::ModelSelection {
            provider: "anthropic".into(),
            model: model.into(),
            base_url: Some(crate::llm::anthropic::BASE_URL.into()),
            ..Default::default()
        };
        assert_eq!(
            capped.with_selection(&selection).context_window,
            1_000_000,
            "{model}: auto selection"
        );
        selection.context_window = Some(200_000);
        assert_eq!(
            config.with_selection(&selection).context_window,
            200_000,
            "{model}: selected cap"
        );
        selection.base_url = Some("https://proxy.example/v1".into());
        selection.context_window = None;
        assert_eq!(
            config.with_selection(&selection).context_window,
            131_072,
            "{model}: custom endpoint"
        );
    }
}

#[test]
fn unassigned_children_inherit_parent_controls_and_profile() {
    let parent = resolve("provider='chatgpt'\nmodel='account-model'\nworker_timeout_secs=91\nremote_model_idle_timeout_secs=73\nmodel_profile='main'\n[model_profiles.main]\nprovider='chatgpt'\nmodel='account-model'\nmax_tokens=1234\n[harness]\nmax_steps=0\ntemperature=0.3\n").unwrap();
    let child = parent.for_role("tester");
    assert_eq!(child.model, parent.model);
    assert_eq!(child.model_profile, parent.model_profile);
    assert_eq!(child.worker_timeout_secs, 91);
    assert_eq!(child.remote_model_idle_timeout_secs, 73);
    assert_eq!(child.harness.max_steps, 0);
    assert_eq!(child.harness.temperature, parent.harness.temperature);
    assert_eq!(
        child.active_model_profile().unwrap().max_tokens,
        parent.active_model_profile().unwrap().max_tokens
    );
}

#[test]
fn subscription_main_and_roles_resolve_without_local_compute_or_api_keys() {
    let config = resolve("provider='chatgpt'\nmodel='account-model'\n[model_roles.small]\nprovider='chatgpt'\nmodel='account-small'\n[codebase]\narchitecture_model=''\n").unwrap();
    assert!(!config.uses_local_compute());
    for resolved in [config.clone(), config.for_role("small")] {
        let endpoint = resolved.endpoint.unwrap();
        assert_eq!(endpoint.base_url, crate::llm::chatgpt::BASE_URL);
        assert!(endpoint.api_key_env.is_none());
    }
}
#[test]
fn migrates_saved_chatgpt_api_endpoint_to_codex_backend() {
    let main=resolve("provider='chatgpt'\nmodel='account-model'\n[endpoint]\nbase_url='https://api.openai.com/v1'\n").unwrap();
    assert_eq!(
        main.endpoint.unwrap().base_url,
        crate::llm::chatgpt::BASE_URL
    );
    let provider = resolve("[providers.chatgpt]\nbase_url='https://api.openai.com/v1'\n").unwrap();
    assert_eq!(
        provider.providers["chatgpt"].base_url,
        crate::llm::chatgpt::BASE_URL
    );
    let role=resolve("model='local'\nprovider='mlx'\n[model_roles.small]\nprovider='chatgpt'\nmodel='account-model'\nbase_url='https://api.openai.com/v1'\n").unwrap();
    assert_eq!(
        role.model_roles["small"].base_url.as_deref(),
        Some(crate::llm::chatgpt::BASE_URL)
    );
}

#[test]
fn budget_caps_must_be_positive_and_parse_from_toml() {
    let config = resolve("provider='chatgpt'\nmodel='m'\n[budget]\nmax_session_cost_usd=2.5\nmax_turn_cost_usd=0.5\n").unwrap();
    assert_eq!(
        (
            config.budget.max_session_cost_usd,
            config.budget.max_turn_cost_usd
        ),
        (Some(2.5), Some(0.5))
    );
    config.validate().unwrap();
    let mut bad = config;
    bad.budget.max_turn_cost_usd = Some(0.0);
    assert!(bad.validate().is_ok());
    bad.budget.max_turn_cost_usd = Some(f64::NAN);
    assert!(bad.validate().is_err());
}

#[test]
fn laya_decision_rejects_both_unmigrated_alias_and_checkpoint() {
    let mut config = resolve("provider='chatgpt'\nmodel='m'\n").unwrap();
    config.model_roles.insert(
        "decision".into(),
        crate::llm::model_config::ModelSelection::new(
            crate::config::laya::PROVIDER,
            crate::config::laya::JUDGE_MODEL,
        ),
    );
    assert!(
        config
            .validate()
            .unwrap_err()
            .to_string()
            .contains("Laya is retired")
    );
    config.model_roles.get_mut("decision").unwrap().model = "/other/checkpoint".into();
    let error = config.validate().unwrap_err().to_string();
    assert!(error.contains("Laya is retired"), "{error}");
}

#[test]
fn architecture_synthesis_defaults_local_and_an_assigned_small_role_overrides_it() {
    let mut config = resolve("provider='chatgpt'\nmodel='account-model'\n").unwrap();
    let local = config.architecture_config();
    assert_eq!(local.model, "mlx-community/Qwen2.5-3B-Instruct-4bit");
    assert_eq!(local.provider.as_deref(), Some("mlx"));
    assert!(local.endpoint.is_none());
    assert_eq!(local.context_window, 32768);
    // A cloud main model holds no local compute; the local synthesis default must not make turns wait for training.
    assert!(!config.uses_local_compute());
    config.codebase.architecture_model.clear();
    assert_eq!(config.architecture_config().selection(), config.selection());
    assert!(!config.uses_local_compute());
    config.codebase.architecture_model = "local-summary".into();
    config
        .model_roles
        .insert("small".into(), config.selection());
    // An explicit role resolves the provider's builtin protocol (`selection_endpoint`), while the
    // main selection leaves it implicit; both mean the same Responses protocol for chatgpt.
    let mut expected = config.selection();
    expected.protocol = expected
        .protocol
        .or(Some(crate::llm::model_config::ApiProtocol::builtin(
            "chatgpt",
        )));
    assert_eq!(config.architecture_config().selection(), expected);
    assert_eq!(config.for_role("small").selection(), expected);
    config.model_roles.clear();
    config.codebase.synthesize_architecture = false;
    assert!(!config.uses_local_compute());
}

#[test]
fn a_local_small_role_holds_the_compute_lock_for_a_cloud_session() {
    let cloud = "provider='anthropic'\nmodel='claude-sonnet-5-5'\n[endpoint]\nbase_url='https://api.anthropic.com/v1'\n";
    let small = "[model_roles.small]\nprovider='mlx'\nmodel='local-summary'\n";
    assert!(
        resolve(&format!("{cloud}{small}"))
            .unwrap()
            .uses_local_compute()
    );
}

#[test]
fn compute_locks_can_be_disabled_without_changing_local_routing() {
    let mut config = resolve("provider='mlx'\nmodel='local-model'\ncompute_locks=false\n").unwrap();
    assert!(config.uses_local_compute());
    assert!(!config.requires_compute_lock());
    config.compute_locks = true;
    assert!(config.requires_compute_lock());
}

#[test]
fn omni_roles_never_require_compute_locks_for_cloud_sessions() {
    let mut config = resolve("provider='chatgpt'\nmodel='account-model'\n").unwrap();
    config.model_roles.insert(
        "decision".into(),
        crate::llm::model_config::ModelSelection::new(
            crate::config::omni::PROVIDER,
            crate::config::omni::MODEL,
        ),
    );
    assert!(!config.uses_local_compute());
    assert!(!config.requires_compute_lock());
    assert!(!config.memory_role_is_local("decision", None));
}

#[test]
fn subscription_credentials_cannot_be_redirected_or_replaced_with_api_keys() {
    for text in [
        "provider='chatgpt'\nmodel='account-model'\n[endpoint]\nbase_url='https://example.com/v1'\n",
        "provider='chatgpt'\nmodel='account-model'\n[endpoint]\nbase_url='https://api.openai.com/v1'\napi_key_env='OPENAI_API_KEY'\n",
        "[model_roles.small]\nprovider='chatgpt'\nmodel='account-model'\nbase_url='https://example.com/v1'\n",
        "[model_roles.small]\nprovider='chatgpt'\nmodel='account-model'\napi_key_env='OPENAI_API_KEY'\n",
        "[providers.chatgpt]\nbase_url='https://example.com/v1'\n",
    ] {
        assert!(
            resolve(text).is_err(),
            "accepted unsafe subscription configuration"
        );
    }
}
