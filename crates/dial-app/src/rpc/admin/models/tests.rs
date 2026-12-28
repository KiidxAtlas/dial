use super::*;
use crate::llm::profiles::{ImageGenerationApi, ModelProfile};

/// A configuration on an uncatalogued provider, so only configured selections are listed.
fn config() -> Config {
    let mut config = Config {
        provider: Some("acme".into()),
        model: "main".into(),
        ..Config::default()
    };
    config.providers.insert(
        "acme".into(),
        crate::llm::model_config::ProviderSpec {
            base_url: "https://acme.example/v1".into(),
            ..Default::default()
        },
    );
    config.model_favorites.push(ModelSelection {
        provider: "acme".into(),
        model: "fav".into(),
        ..Default::default()
    });
    let profile: ModelProfile = serde_json::from_value(json!({
        "provider":"acme","model":"main","reasoning_effort":"high",
        "capabilities":{"reasoning_efforts":["low","high"]}
    }))
    .unwrap();
    config.model_profiles.insert("deep".into(), profile);
    config
}

fn selection(provider: &str, model: &str) -> ModelSelection {
    ModelSelection {
        provider: provider.into(),
        model: model.into(),
        ..Default::default()
    }
}

#[test]
fn profile_default_is_shown_even_without_a_card() {
    let config = config();
    let row = Row {
        selection: selection("acme", "main"),
        label: "Main".into(),
        sources: vec!["main".into()],
        local: None,
        image_output: None,
        listed_window: None,
    };
    let value = describe(&config, row, true);
    assert_eq!(value["default_thinking"], "high");
    assert!(value.get("context_window").is_none());
}

#[test]
fn discovery_does_not_lend_capabilities_across_accounts() {
    let home = tempfile::tempdir().unwrap();
    let mut current = selection("acme", "shared");
    current.account_id = Some("chosen".into());
    for (account, matches) in [("other", false), ("chosen", true)] {
        let entry = catalog::ModelEntry {
            selection: ModelSelection {
                account_id: Some(account.into()),
                ..current.clone()
            },
            label: "Discovered".into(),
            source: "listing".into(),
            available: true,
            metadata: catalog::ModelMetadata::default(),
        };
        let rows = chat_rows(&config(), &current, home.path(), None, Some(&[entry]));
        let row = &rows["acme/shared"];
        assert_eq!(row.selection, current);
        assert_eq!(row.local.is_some(), matches);
        assert_eq!(row.label == "Discovered", matches);
    }
}

#[test]
fn model_creation_dates_are_optional_in_picker_rows() {
    let row = |created_at| Row {
        selection: selection("acme", "main"),
        label: "Main".into(),
        sources: vec!["listing".into()],
        local: Some(catalog::ModelMetadata {
            created_at,
            ..Default::default()
        }),
        image_output: None,
        listed_window: None,
    };
    let config = config();
    assert_eq!(
        describe(&config, row(Some(1_767_225_600)), false)["created_at"],
        json!(1_767_225_600)
    );
    assert!(
        describe(&config, row(None), false)
            .get("created_at")
            .is_none()
    );
}

#[test]
fn decision_discovery_separates_judges_from_chat_and_non_chat_roles() {
    let dir = tempfile::tempdir().unwrap();
    let mut config = config();
    config
        .model_roles
        .insert("decision".into(), selection("omni", "d1-omni-2b"));
    config.model_favorites.push(selection("laya", "decision"));
    config
        .model_roles
        .insert("embedding".into(), selection("acme", "vectors"));
    let chat = chat_rows(&config, &config.selection(), dir.path(), None, Some(&[]));
    assert!(!chat.contains_key("acme/vectors") && !chat.contains_key("omni/d1-omni-2b"));
    let rows = role_list(&config, dir.path(), None, Purpose::Decision, Some(&[]));
    assert!(
        rows.iter()
            .any(|r| r["model_id"] == "main" && r["current"] == false)
    );
    assert!(!rows.iter().any(|r| r["model_id"] == "vectors"));
    let judge = rows.iter().find(|r| r["current"] == true).unwrap();
    assert_eq!(judge["provider"], "omni");
    assert_eq!(judge["decision_service"], true);
    assert!(!rows.iter().any(|r| r["provider"] == "laya"));
    assert_eq!(judge["enabled"], true);
    let scoped = role_list(
        &config,
        dir.path(),
        Some("typesafe"),
        Purpose::Decision,
        Some(&[]),
    );
    assert_eq!(scoped.len(), 1);
    assert_eq!(scoped[0]["decision_service"], true);
}

#[test]
fn local_engine_pin_is_exact_and_only_offers_compatible_engines() {
    use crate::llm::{
        local_format::LocalFormat,
        local_runtime::{GgufEngines, LocalEngine},
    };
    let mut config = config();
    let row = |id: &str, arch: &str| Row {
        selection: selection("mlx", id),
        label: id.into(),
        sources: vec!["local".into()],
        local: Some(catalog::ModelMetadata {
            format: Some(LocalFormat::Gguf),
            gguf_engines: GgufEngines::for_architecture(arch),
            ..Default::default()
        }),
        image_output: None,
        listed_window: None,
    };
    config
        .local_model_engines
        .insert(LocalEngine::model_key("one"), LocalEngine::LlamaCpp);
    let one = describe(&config, row("one", "qwen2"), false);
    let choices = if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        json!(["auto", "llama-cpp", "atomic", "ik-llama", "mistral-rs"])
    } else {
        json!(["auto", "llama-cpp", "ik-llama", "mistral-rs"])
    };
    assert_eq!(one["local_engine"]["selected"], "llama-cpp");
    assert_eq!(one["local_engine"]["choices"], choices);
    assert_eq!(one["local_engine"]["default"], "llama-cpp");
    assert!(one["local_engine"]["installed"].is_object());
    assert!(one["local_engine"]["installed"].get("llama-cpp").is_some());
    assert!(one["local_engine"]["installed"].get("ik-llama").is_some());
    assert!(one["local_engine"]["installed"].get("mistral-rs").is_some());
    let two = describe(&config, row("two", "qwen2"), false);
    assert_eq!(two["local_engine"]["selected"], "auto");
    assert_ne!(
        one["local_engine"]["setting"],
        two["local_engine"]["setting"]
    );
    let changed = describe(&config, row("one", "inkling2_loop"), false);
    if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        assert_eq!(changed["local_engine"]["choices"], json!(["atomic"]));
        assert_eq!(changed["local_engine"]["selected"], "llama-cpp");
    } else {
        assert!(changed.get("local_engine").is_none());
    }
    for arch in ["", "future-loader", "dflash", "bert"] {
        assert!(
            describe(&config, row("one", arch), false)
                .get("local_engine")
                .is_none()
        );
    }
    assert!(
        !LocalEngine::choices(LocalFormat::Mlx, GgufEngines::Unknown)
            .contains(&LocalEngine::Atomic)
    );
    config.local_model_engines.insert(
        LocalEngine::model_key("glimmer"),
        LocalEngine::MuseInference,
    );
    let mut glimmer = row("glimmer", "");
    glimmer.local = Some(catalog::ModelMetadata {
        format: Some(LocalFormat::Muse),
        ..Default::default()
    });
    let muse = describe(&config, glimmer, false);
    assert_eq!(
        muse["local_engine"]["choices"],
        json!(["auto", "muse-inference"])
    );
    assert_eq!(muse["local_engine"]["selected"], "muse-inference");
    assert_eq!(muse["local_engine"]["default"], "muse-inference");
    let mlx_row = Row {
        selection: selection("mlx", "mlx-model"),
        label: "mlx-model".into(),
        sources: vec!["local".into()],
        local: Some(catalog::ModelMetadata {
            format: Some(LocalFormat::Mlx),
            ..Default::default()
        }),
        image_output: None,
        listed_window: None,
    };
    let mlx_desc = describe(&config, mlx_row, false);
    if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        assert_eq!(
            mlx_desc["local_engine"]["choices"],
            json!(["auto", "mlx", "mlx-serve", "vllm-mlx", "mistral-rs"])
        );
        assert_eq!(mlx_desc["local_engine"]["default"], "mlx");
        assert!(
            mlx_desc["local_engine"]["installed"]
                .get("mlx-serve")
                .is_some()
        );
        assert!(
            mlx_desc["local_engine"]["installed"]
                .get("vllm-mlx")
                .is_some()
        );
    }
}

#[test]
fn discovery_shows_operator_limits_and_live_capabilities_without_inventing_defaults() {
    let mut config = config();
    let profile = config.model_profiles.get_mut("deep").unwrap();
    profile.context_window = Some(48_000);
    profile.max_tokens = Some(4096);
    profile.capabilities.vision = Some(false);
    let mut selected = selection("acme", "main");
    selected.context_window = Some(64_000);
    let row = Row {
        selection: selected,
        label: "main".into(),
        sources: vec!["live".into()],
        local: Some(catalog::ModelMetadata {
            vision: Some(true),
            tools: Some(false),
            audio: Some(true),
            max_output_tokens: Some(8192),
            ..Default::default()
        }),
        image_output: None,
        listed_window: Some(64_000),
    };
    let result = describe(&config, row, true);
    assert_eq!(result["context_window"], 48_000);
    assert_eq!(result["max_output_tokens"], 4096);
    assert_eq!(result["vision"], false);
    assert_eq!(result["audio"], true);
    assert_eq!(result["tools"], false);
    assert!(result.get("video").is_none());
}

#[test]
fn list_merges_configured_sources_and_marks_the_current_model() {
    let home = tempfile::tempdir().unwrap();
    let config = config();
    let rows = list(
        &config,
        &selection("acme", "fav"),
        home.path(),
        Some("acme"),
    );
    let keys: Vec<String> = rows
        .iter()
        .map(|row| {
            format!(
                "{}/{}",
                row["provider"].as_str().unwrap(),
                row["model_id"].as_str().unwrap()
            )
        })
        .collect();
    assert_eq!(keys, ["acme/fav", "acme/main"]);
    assert_eq!(rows[0]["current"], true);
    assert_eq!(rows[0]["sources"], json!(["current", "favorite"]));
    assert_eq!(rows[1]["current"], false);
    assert_eq!(rows[1]["sources"], json!(["main", "profile:deep"]));
    assert_eq!(rows[1]["thinking_levels"], json!(["low", "high"]));
    assert!(rows[1].get("context_window").is_none());

    // A session-level switch to an unconfigured model is still listed as current.
    let switched = list(
        &config,
        &selection("other", "x"),
        home.path(),
        Some("other"),
    );
    assert!(
        switched
            .iter()
            .any(|row| row["model_id"] == "x" && row["current"] == true)
    );
    let filtered = list(&config, &selection("other", "x"), home.path(), Some("acme"));
    assert_eq!(filtered.len(), 2);
    assert!(filtered.iter().all(|row| row["provider"] == "acme"));
}

/// A saved `/models` listing in `home`, as a refresh writes it.
fn save_listing(home: &Path, rows: &[(&str, catalog::ModelKind, Option<ImageGenerationApi>)]) {
    let entries: Vec<catalog::ModelEntry> = rows
        .iter()
        .map(|(model, kind, image_generation)| catalog::ModelEntry {
            selection: ModelSelection {
                base_url: Some("https://acme.example/v1".into()),
                ..selection("acme", model)
            },
            label: format!("{model} label"),
            source: "listing".into(),
            available: true,
            metadata: catalog::ModelMetadata {
                kind: *kind,
                image_generation: *image_generation,
                ..Default::default()
            },
        })
        .collect();
    save_entries(home, "acme", &entries);
}

pub(super) fn save_entries(home: &Path, provider: &str, entries: &[catalog::ModelEntry]) {
    let path = crate::config::paths::model_catalog_file(home);
    let bytes = serde_json::to_vec(&BTreeMap::from([(provider, entries)])).unwrap();
    crate::platform::atomic::write_private(&path, &bytes).unwrap();
}

/// Local discovery reads the machine's real model stores. Rerun `test` in a child process whose
/// home and Hugging Face cache are empty, so downloaded models cannot change its result. Returns
/// false inside that child, where the test body should run.
pub(super) fn rerun_without_local_models(test: &str) -> bool {
    const CHILD: &str = "DIAL_TEST_NO_LOCAL_MODELS_CHILD";
    if std::env::var_os(CHILD).is_some() {
        return false;
    }
    let home = tempfile::tempdir().unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test, "--nocapture"])
        .env(CHILD, "1")
        .env("HOME", home.path())
        .env("USERPROFILE", home.path())
        .env("HF_HUB_CACHE", home.path().join("hub"))
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("1 passed;"),
        "{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    true
}

#[test]
fn desktop_default_repairs_bare_chatgpt_and_skips_ambiguous_or_unavailable_models() {
    if rerun_without_local_models(
        "rpc::admin::models::tests::desktop_default_repairs_bare_chatgpt_and_skips_ambiguous_or_unavailable_models",
    ) {
        return;
    }
    use crate::config::{paths::Layout, settings_store};
    let project = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let layout = Layout::with_user_dir(project.path(), home.path().to_owned()).unwrap();
    let auth = crate::config::paths::subscription_auth_dir(home.path()).unwrap();
    crate::llm::chatgpt::test_account(&auth, false);
    crate::llm::chatgpt::test_catalog(&auth, &json!({"models":[{"slug":"picked"}]}));
    let mut cfg = settings_store::load_config(&layout, &toml::Table::new()).unwrap();
    cfg.model = "picked".into();
    let repaired = inventory::chat_default(&layout, &cfg, None).unwrap();
    assert_eq!(repaired.provider.as_deref(), Some("chatgpt"));
    assert_eq!(repaired.model, "picked");
    assert_eq!(
        repaired.endpoint.unwrap().base_url,
        crate::llm::chatgpt::BASE_URL
    );
    let mut stale = catalog::saved_subscription_models(home.path()).remove(0);
    stale.selection.model = "retired".into();
    save_entries(home.path(), "chatgpt", &[stale]);
    cfg.model = "retired".into();
    assert!(inventory::chat_default(&layout, &cfg, None).is_none());
    cfg.model = "picked".into();
    cfg.providers = config().providers;
    save_listing(home.path(), &[("picked", catalog::ModelKind::Chat, None)]);
    assert!(inventory::chat_default(&layout, &cfg, None).is_none());
    cfg.model.clear();
    cfg.model_favorites.push(selection("acme", "picked"));
    assert_eq!(
        inventory::chat_default(&layout, &cfg, None)
            .unwrap()
            .provider
            .as_deref(),
        Some("chatgpt")
    );
    cfg.provider = Some("acme".into());
    assert_eq!(
        inventory::chat_default(&layout, &cfg, None).unwrap().model,
        "picked"
    );
    save_listing(
        home.path(),
        &[("vector", catalog::ModelKind::Embedding, None)],
    );
    assert!(inventory::chat_default(&layout, &cfg, None).is_none());
    assert_eq!(current(&cfg)["managed_local"], false);
    assert_eq!(current(&cfg)["horizon_kv"], false);
    assert_eq!(current(&cfg)["provider"], "");
    cfg.experimental.horizon_kv = true;
    assert_eq!(current(&cfg)["horizon_kv"], true);
}

#[test]
fn set_role_model_saves_full_discovered_routes_and_refuses_invalid_choices() {
    use crate::config::{
        paths::Layout,
        settings_store::{self, Scope},
    };
    use crate::llm::model_config::{ApiProtocol, HeaderValue, RequestHeader};
    use catalog::ModelKind::{Chat, Embedding, Image};
    use dial_protocol::ErrorCode;

    let project = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let layout = Layout::with_user_dir(project.path(), home.path().to_path_buf()).unwrap();
    let mut config = config();
    config.user_dir = home.path().to_path_buf();
    let cases = [
        ("image", "painter", Image),
        ("embedding", "vectors", Embedding),
        ("decision", "judge", Chat),
    ];
    let discovered: Vec<_> = cases
        .iter()
        .map(|(_, model, kind)| catalog::ModelEntry {
            selection: ModelSelection {
                base_url: Some("http://127.0.0.1:4655/v1".into()),
                allow_insecure: true,
                api_key_env: Some("DIAL_FIXTURE_TOKEN".into()),
                protocol: Some(ApiProtocol::ChatCompletions),
                headers: Some(vec![RequestHeader {
                    name: "x-fixture".into(),
                    value: HeaderValue::Env("DIAL_FIXTURE_HEADER".into()),
                }]),
                ..selection("acme", model)
            },
            label: model.to_string(),
            source: "listing".into(),
            available: true,
            metadata: catalog::ModelMetadata {
                kind: *kind,
                ..Default::default()
            },
        })
        .collect();
    let apply = |params| set_role_model(&layout, &config, &params, Some(&discovered));
    for ((role, model, _), entry) in cases.iter().zip(&discovered) {
        let result = apply(json!({"role":role,"provider":"acme","model_id":model})).unwrap();
        assert_eq!(
            result,
            json!({"key":format!("model_roles.{role}"),"scope":"global","saved":true,"restart_required":true})
        );
        let global = settings_store::load_layer(&layout, Scope::Global).unwrap();
        let saved: ModelSelection = global["model_roles"][*role].clone().try_into().unwrap();
        assert_eq!(saved, entry.selection);
    }
    let before = settings_store::load_layer(&layout, Scope::Global).unwrap();
    for (params, code) in [
        (
            json!({"role":"image","provider":"acme","model_id":"painter","base_url":"http://attacker.example"}),
            ErrorCode::InvalidParams,
        ),
        (
            json!({"role":"image","provider":"acme","model_id":"vectors"}),
            ErrorCode::NotFound,
        ),
        (
            json!({"role":"main","provider":"acme","model_id":"judge"}),
            ErrorCode::InvalidParams,
        ),
        (
            json!({"role":"embedding","provider":"acme","model_id":"vectors","thinking":"low"}),
            ErrorCode::InvalidParams,
        ),
    ] {
        let err = apply(params).unwrap_err();
        assert_eq!(
            err.downcast_ref::<super::super::RequestError>()
                .unwrap()
                .code,
            code
        );
        assert_eq!(
            settings_store::load_layer(&layout, Scope::Global).unwrap(),
            before
        );
    }
    assert!(
        settings_store::load_layer(&layout, Scope::Project)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn chatgpt_role_picker_checks_stale_rows_and_keeps_project_selection_implicit() {
    use crate::config::{
        paths::Layout,
        settings_store::{self, Change, Scope},
    };
    let project = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let layout = Layout::with_user_dir(project.path(), home.path().to_owned()).unwrap();
    let auth = crate::config::paths::subscription_auth_dir(home.path()).unwrap();
    crate::llm::chatgpt::test_account(&auth, false);
    crate::llm::chatgpt::test_catalog(&auth, &json!({"models":[{"slug":"picked"}]}));
    let cfg = settings_store::save_config(
        &layout,
        Scope::Project,
        &[Change::Set {
            path: "model_roles.task".into(),
            value: toml::Value::try_from(selection("openai", "old")).unwrap(),
        }],
    )
    .unwrap();
    let assign = |id: &str, role: &str| {
        let entry = catalog::ModelEntry {
            selection: ModelSelection {
                provider: "chatgpt".into(),
                model: "picked".into(),
                base_url: Some(crate::llm::chatgpt::BASE_URL.into()),
                account_id: Some(id.into()),
                ..Default::default()
            },
            label: "picked".into(),
            source: "test".into(),
            available: true,
            metadata: Default::default(),
        };
        set_role_model(
            &layout,
            &cfg,
            &json!({"role":role,"provider":"chatgpt","model_id":"picked"}),
            Some(&[entry]),
        )
    };
    let result = assign("oaiapp_test", "task").unwrap();
    assert_eq!(result["scope"], "project");
    let saved = Config::load(&layout, None).unwrap();
    let task = saved.role_selection("task").unwrap();
    assert_eq!(task.provider, "chatgpt");
    assert_eq!(task.account_id, None);
    assert!(saved.chatgpt_pinned_accounts.is_empty());
    let err = assign("stale", "companion").unwrap_err();
    assert!(err.to_string().contains("refresh the picker"), "{err:#}");
    assert!(
        settings_store::load_layer(&layout, Scope::Global)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn set_role_model_preserves_the_discovered_chatgpt_account() {
    use crate::config::{
        paths::Layout,
        settings_store::{self, Scope},
    };

    let project = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let layout = Layout::with_user_dir(project.path(), home.path().to_path_buf()).unwrap();
    let auth_dir = crate::config::paths::subscription_auth_dir(home.path()).unwrap();
    crate::llm::chatgpt::test_account(&auth_dir, false);
    crate::llm::chatgpt::test_catalog(&auth_dir, &json!({"models":[{"slug":"gpt-6.2-astra"}]}));
    let cfg = Config {
        user_dir: home.path().to_path_buf(),
        ..Config::default()
    };
    set_role_model(
        &layout,
        &cfg,
        &json!({"role":"image","provider":"chatgpt","model_id":"gpt-6.2-astra"}),
        None,
    )
    .unwrap();
    let global = settings_store::load_layer(&layout, Scope::Global).unwrap();
    assert_eq!(
        global["model_roles"]["image"]["account_id"].as_str(),
        Some("oaiapp_test")
    );
}

#[test]
fn image_listing_offers_models_whose_metadata_declares_image_output() {
    use catalog::ModelKind::{Chat, Image};
    let home = tempfile::tempdir().unwrap();
    save_listing(
        home.path(),
        &[
            ("painter", Image, None),
            ("both", Chat, Some(ImageGenerationApi::ChatCompletions)),
            ("talker", Chat, None),
            ("refused", Image, Some(ImageGenerationApi::Disabled)),
        ],
    );
    let mut config = config();
    config.image.model = "both".into();
    // Scoped to the fixture's provider: downloaded local models on this machine are listed too.
    let images = list_for(&config, home.path(), Some("acme"), Purpose::Image);
    let ids: Vec<&str> = images
        .iter()
        .map(|row| row["model_id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        ["both", "painter"],
        "declared output only; Disabled wins"
    );
    assert_eq!(images[0]["current"], true);
    assert_eq!(images[0]["image_api"], "chat-completions");
    assert_eq!(images[0]["base_url"], "https://acme.example/v1");
    assert_eq!(images[1]["current"], false);
    assert!(list_for(&config, home.path(), Some("other"), Purpose::Image).is_empty());

    // The chat listing keeps chat models only and says which of them also make images.
    let chat = list(&config, &config.selection(), home.path(), Some("acme"));
    let row = |id: &str| chat.iter().find(|row| row["model_id"] == id);
    assert!(
        row("painter").is_none(),
        "an image-only model is not a main model"
    );
    assert_eq!(row("both").unwrap()["image_output"], true);
    assert_eq!(row("talker").unwrap()["image_output"], false);
    assert!(
        row("main").unwrap().get("image_output").is_none(),
        "unknown is omitted"
    );
}

#[test]
fn embedding_listing_offers_declared_embedding_models_with_the_id_a_role_saves() {
    use catalog::ModelKind::{Chat, Embedding, Unknown};
    let home = tempfile::tempdir().unwrap();
    save_listing(
        home.path(),
        &[
            ("vectors", Embedding, None),
            ("other-vectors", Embedding, None),
            ("talker", Chat, None),
            ("mystery", Unknown, None),
        ],
    );
    let mut config = config();
    config
        .model_roles
        .insert("embedding".into(), selection("acme", "vectors"));
    let rows = list_for(&config, home.path(), Some("acme"), Purpose::Embedding);
    let ids: Vec<&str> = rows
        .iter()
        .map(|row| row["model_id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        ["other-vectors", "vectors"],
        "declared embedding kind only"
    );
    assert_eq!(rows[1]["current"], true, "the assigned embedding role");
    assert_eq!(rows[0]["current"], false);
    assert_eq!(rows[1]["provider"], "acme");
    assert_eq!(rows[1]["base_url"], "https://acme.example/v1");
    assert!(rows[1].get("image_api").is_none());
}

#[test]
fn role_list_shows_downloaded_embeddings_without_offering_them_as_runnable() {
    use catalog::ModelKind::{Embedding, Image};
    let home = tempfile::tempdir().unwrap();
    let entries = [
        ("rpc-test-incompatible-image", Image, false),
        ("rpc-test-runnable-image", Image, true),
        // An offline download row can mark complete weights available to the catalog
        // without having an embeddings server that can serve those weights.
        ("rpc-test-downloaded-embedding", Embedding, true),
    ]
    .map(|(model, kind, available)| catalog::ModelEntry {
        selection: selection("mlx", model),
        label: model.into(),
        source: "Hugging Face cache (MLX)".into(),
        available,
        metadata: catalog::ModelMetadata {
            kind,
            ..Default::default()
        },
    });
    save_entries(home.path(), "mlx", &entries);
    let cfg = config();
    for discovered in [None, Some(entries.as_slice())] {
        for (purpose, expected) in [
            (Purpose::Image, vec!["rpc-test-runnable-image"]),
            (Purpose::Embedding, vec!["rpc-test-downloaded-embedding"]),
        ] {
            let rows = role_list(&cfg, home.path(), Some("mlx"), purpose, discovered);
            let ids: Vec<_> = rows
                .iter()
                .filter_map(|row| {
                    row["model_id"]
                        .as_str()
                        .filter(|id| id.starts_with("rpc-test-"))
                })
                .collect();
            assert_eq!(
                ids,
                expected,
                "{purpose:?}; scanned: {}",
                discovered.is_some()
            );
            if purpose == Purpose::Embedding {
                let row = rows
                    .iter()
                    .find(|row| row["model_id"] == expected[0])
                    .unwrap();
                assert_eq!(row["enabled"], false);
                assert!(row["setup_hint"].as_str().unwrap().contains("endpoint"));
            }
        }
    }
}

#[test]
fn assigning_an_embedding_after_a_project_clear_keeps_the_global_role() {
    use crate::config::{
        paths::Layout,
        settings_store::{self, Change, Scope},
    };
    let project = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let layout = Layout::with_user_dir(project.path(), home.path().to_path_buf()).unwrap();
    let change = |provider, model| Change::Set {
        path: "model_roles.embedding".into(),
        value: toml::Value::try_from(selection(provider, model)).unwrap(),
    };
    settings_store::save_config(&layout, Scope::Global, &[change("ollama", "other")]).unwrap();
    settings_store::save_config(&layout, Scope::Project, &[change("inherit", "")]).unwrap();
    save_listing(
        home.path(),
        &[("vectors", catalog::ModelKind::Embedding, None)],
    );
    let reply = set_role_model(
        &layout,
        &config(),
        &json!({"role":"embedding","provider":"acme","model_id":"vectors"}),
        None,
    )
    .unwrap();
    assert_eq!(reply["scope"], "project");
    for (scope, model) in [(Scope::Global, "other"), (Scope::Project, "vectors")] {
        let layer = settings_store::load_layer(&layout, scope).unwrap();
        assert_eq!(
            layer["model_roles"]["embedding"]["model"].as_str(),
            Some(model)
        );
    }
}

#[test]
fn role_list_accepts_embeddings_only_on_supported_resolved_routes() {
    use crate::llm::model_config::ApiProtocol;
    let home = tempfile::tempdir().unwrap();
    let entry = |selection: ModelSelection| catalog::ModelEntry {
        label: selection.model.clone(),
        selection,
        source: "fixture listing".into(),
        available: true,
        metadata: catalog::ModelMetadata {
            kind: catalog::ModelKind::Embedding,
            ..Default::default()
        },
    };
    let mut cfg = config();
    // This test exercises fixture routes, not the host's cache or running Ollama.
    for provider in ["mlx", "ollama"] {
        cfg.providers.entry(provider.into()).or_default().enabled = false;
    }
    cfg.providers.get_mut("acme").unwrap().protocol = Some(ApiProtocol::Anthropic);
    let with_wire = |model, protocol| ModelSelection {
        base_url: Some("https://acme.example/v1".into()),
        protocol: Some(protocol),
        ..selection("acme", model)
    };
    let entries = [
        entry(selection("acme", "anthropic-from-config")),
        entry(selection("endpoint-missing", "no-endpoint")),
        entry(with_wire("compatible", ApiProtocol::ChatCompletions)),
        entry(with_wire("gemini", ApiProtocol::Gemini)),
        entry(with_wire("ollama", ApiProtocol::Ollama)),
    ];
    let rows = role_list(&cfg, home.path(), None, Purpose::Embedding, Some(&entries));
    let ids: Vec<_> = rows
        .iter()
        .map(|row| row["model_id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["compatible", "gemini", "ollama"]);
}

#[test]
fn chat_picker_excludes_known_non_chat_even_when_configured() {
    let home = tempfile::tempdir().unwrap();
    save_listing(home.path(), &[("fav", catalog::ModelKind::Embedding, None)]);
    let cfg = config();
    let rows = list(&cfg, &cfg.selection(), home.path(), Some("acme"));
    assert!(!rows.iter().any(|row| row["model_id"] == "fav"));
}

#[test]
fn current_reports_the_profile_level_and_whether_it_can_be_set() {
    let config = config();
    let current = current(&config);
    assert_eq!(current["provider"], "acme");
    assert_eq!(current["model_id"], "main");
    assert_eq!(current["thinking"]["level"], "high");
    assert_eq!(current["thinking"]["levels"], json!(["low", "high"]));
    assert_eq!(current["thinking"]["settable"], true);

    let mut bare = config.clone();
    bare.model_profiles.clear();
    let current = super::current(&bare);
    assert_eq!(current["thinking"]["level"], Value::Null);
    assert_eq!(current["thinking"]["settable"], false);

    // A bundled model with declared levels needs no hand-written profile.
    let bundled = ["openai", "anthropic", "gemini"]
        .into_iter()
        .find_map(|provider| {
            catalog::bundled_models(provider)
                .into_iter()
                .find(|model| model.thinking.is_some() && model.thinking_efforts.len() > 1)
                .map(|model| (provider, model))
        })
        .expect("a bundled reasoning model");
    let catalogued = Config {
        provider: Some(bundled.0.into()),
        model: bundled.1.id.clone(),
        ..Config::default()
    };
    let current = super::current(&catalogued);
    assert_eq!(current["thinking"]["settable"], true);
    assert_eq!(current["thinking"]["level"], Value::Null);
    assert!(!current["thinking"]["levels"].as_array().unwrap().is_empty());
}

#[test]
fn acp_options_omit_the_list_unless_asked() {
    let home = tempfile::tempdir().unwrap();
    let config = config();
    let full = acp_options(&config, home.path(), true);
    assert_eq!(full["model"], "acme/main");
    // Downloaded local models follow; the configured ones sort first.
    assert_eq!(
        full["models"].as_array().unwrap()[0..2],
        [
            json!({"value":"acme/fav","name":"fav"}),
            json!({"value":"acme/main","name":"main"})
        ]
    );
    assert_eq!(full["thought_level"], "high");
    assert_eq!(full["settable"], true);
    assert!(
        acp_options(&config, home.path(), false)
            .get("models")
            .is_none()
    );
}

fn delete_code(params: Value) -> dial_protocol::ErrorCode {
    delete_local(&params, &[])
        .unwrap_err()
        .downcast_ref::<super::super::RequestError>()
        .expect("coded refusal")
        .code
}

#[test]
fn delete_local_model_refuses_malformed_requests_and_unknown_models_without_deleting() {
    use dial_protocol::ErrorCode;
    assert_eq!(delete_code(json!(null)), ErrorCode::InvalidParams);
    assert_eq!(delete_code(json!({})), ErrorCode::InvalidParams);
    assert_eq!(
        delete_code(json!({"model": "  "})),
        ErrorCode::InvalidParams
    );
    assert_eq!(
        delete_code(json!({"model": "x", "dry_run": "yes"})),
        ErrorCode::InvalidParams
    );
    let dir = tempfile::tempdir().unwrap();
    let outside = dir.path().join("model");
    std::fs::create_dir_all(&outside).unwrap();
    assert_eq!(
        delete_code(json!({"model": outside.to_string_lossy(), "dry_run": true})),
        ErrorCode::NotFound
    );
    assert!(outside.is_dir());
}

#[test]
fn image_listing_includes_cached_chatgpt_candidates_and_reflects_verified_and_refused_states() {
    use crate::llm::catalog::image_capabilities;
    let home = tempfile::tempdir().unwrap();
    let auth_dir = crate::config::paths::subscription_auth_dir(home.path()).unwrap();
    crate::llm::chatgpt::test_account(&auth_dir, false);
    crate::llm::chatgpt::test_catalog(
        &auth_dir,
        &json!({"models": [{"slug": "gpt-6.2-astra", "display_name": "GPT-6.2 Astra"}]}),
    );

    let config = Config {
        user_dir: home.path().to_path_buf(),
        ..Config::default()
    };
    // Cached ChatGPT model appears as an image candidate offline without guessing from names.
    let images = list_for(&config, home.path(), Some("chatgpt"), Purpose::Image);
    let astra = images
        .iter()
        .find(|row| row["model_id"] == "gpt-6.2-astra")
        .expect("cached ChatGPT model listed");
    assert_eq!(astra["image_capability"], "candidate");
    assert_eq!(astra["image_capability_source"], "candidate");
    assert!(astra["image_api"].is_null());

    // Once verified by a live generation, the cached capability upgrades to capable/verified.
    let selection = ModelSelection {
        provider: "chatgpt".into(),
        model: "gpt-6.2-astra".into(),
        base_url: Some(crate::llm::chatgpt::BASE_URL.into()),
        account_id: Some("oaiapp_test".into()),
        ..Default::default()
    };
    image_capabilities::record_verified(home.path(), &selection, ImageGenerationApi::Responses)
        .unwrap();
    let upgraded = list_for(&config, home.path(), Some("chatgpt"), Purpose::Image);
    let astra = upgraded
        .iter()
        .find(|row| row["model_id"] == "gpt-6.2-astra")
        .expect("verified ChatGPT model listed");
    assert_eq!(astra["image_capability"], "capable");
    assert_eq!(astra["image_capability_source"], "verified");
    assert_eq!(astra["image_api"], "responses");
    assert!(astra["image_checked_at"].as_u64().unwrap_or(0) > 0);

    // Persisted account refusal withdraws ChatGPT models from Purpose::Image until cleared.
    image_capabilities::record_account_refused(home.path(), "chatgpt", "oaiapp_test", "free plan")
        .unwrap();
    assert!(list_for(&config, home.path(), Some("chatgpt"), Purpose::Image).is_empty());

    image_capabilities::clear_refusals(home.path()).unwrap();
    assert!(
        list_for(&config, home.path(), Some("chatgpt"), Purpose::Image)
            .iter()
            .any(|row| row["model_id"] == "gpt-6.2-astra")
    );
}

#[test]
fn list_skips_disabled_providers_stale_catalogs_and_account_scoped_bundled_ids() {
    use crate::llm::model_config::ProviderSpec;
    let home = tempfile::tempdir().unwrap();
    let mut config = config();
    // Disabled provider must not flood the chat listing with bundled models.
    config.providers.insert(
        "copilot".into(),
        ProviderSpec {
            enabled: false,
            ..ProviderSpec::default()
        },
    );
    // Account-scoped provider with no live listing must not dump static bundled IDs.
    config.providers.insert(
        crate::llm::chatgpt::PROVIDER.into(),
        ProviderSpec {
            enabled: true,
            base_url: crate::llm::chatgpt::BASE_URL.into(),
            ..ProviderSpec::default()
        },
    );
    // Enabled provider with a saved live listing must not pile stale bundled models on top.
    config.providers.insert(
        "anthropic".into(),
        ProviderSpec {
            enabled: true,
            base_url: "https://api.anthropic.com/v1".into(),
            ..ProviderSpec::default()
        },
    );
    let live = catalog::ModelEntry {
        selection: selection("anthropic", "claude-live-only"),
        label: "Claude Live Only".into(),
        source: "listing".into(),
        available: true,
        metadata: catalog::ModelMetadata::default(),
    };
    let path = crate::config::paths::model_catalog_file(home.path());
    let bytes = serde_json::to_vec(&BTreeMap::from([("anthropic", vec![live])])).unwrap();
    crate::platform::atomic::write_private(&path, &bytes).unwrap();

    let rows = list(&config, &config.selection(), home.path(), None);
    assert!(
        rows.iter().all(|row| row["provider"] != "copilot"),
        "disabled provider must be omitted"
    );
    assert!(
        rows.iter()
            .all(|row| row["provider"] != crate::llm::chatgpt::PROVIDER),
        "account-scoped provider without live listing must not dump bundled IDs"
    );
    let anthropic_ids: Vec<&str> = rows
        .iter()
        .filter(|row| row["provider"] == "anthropic")
        .map(|row| row["model_id"].as_str().unwrap())
        .collect();
    assert_eq!(
        anthropic_ids,
        ["claude-live-only"],
        "live listing suppresses stale bundled catalog rows"
    );
}

#[test]
fn refresh_lists_available_subscription_models_without_a_config_entry_or_saved_listing() {
    let home = tempfile::tempdir().unwrap();
    let mut config = config();
    config.providers.insert(
        "removed".into(),
        crate::llm::model_config::ProviderSpec {
            enabled: false,
            ..Default::default()
        },
    );
    let entry = |provider, model, kind, available| catalog::ModelEntry {
        selection: selection(provider, model),
        label: format!("{model} label"),
        source: "subscription catalog".into(),
        available,
        metadata: catalog::ModelMetadata {
            kind,
            ..Default::default()
        },
    };
    use catalog::ModelKind::{Chat, Embedding};
    let discovered = vec![
        entry("anthropic", "claude-sonnet-5", Chat, true),
        entry("anthropic", "stale", Chat, false),
        entry("anthropic", "vectors", Embedding, true),
        entry("removed", "disabled", Chat, true),
    ];
    let rows = chat_list(
        &config,
        &config.selection(),
        home.path(),
        None,
        Some(&discovered),
    );
    let offered: Vec<_> = rows
        .iter()
        .filter(|r| r["sources"] == json!(["listing"]))
        .collect();
    assert_eq!(offered.len(), 1);
    assert_eq!(offered[0]["provider"], "anthropic");
    assert_eq!(offered[0]["model_id"], "claude-sonnet-5");
    assert_eq!(offered[0]["label"], "claude-sonnet-5 label");
    assert!(rows.iter().any(|row| row["current"] == true));
    assert!(
        select_chat(
            &config,
            &config.selection(),
            home.path(),
            "anthropic",
            "claude-sonnet-5",
            Some(&discovered)
        )
        .is_ok()
    );
}
#[test]
fn set_model_accepts_only_known_models() {
    let mut config = Config::default();
    config.model_favorites.push(ModelSelection {
        provider: "lab".into(),
        model: "pinned-1".into(),
        ..Default::default()
    });
    let dir = tempfile::tempdir().unwrap();
    let pick = |id| select_chat(&config, &config.selection(), dir.path(), "lab", id, None);
    assert_eq!(pick("pinned-1").unwrap(), config.model_favorites[0]);
    assert!(pick("zz-unlisted-9000").is_err());
}

#[test]
fn scan_replacement_withdraws_models_and_old_work_cannot_repopulate_it() {
    let scan = ModelScan::default();
    let older = scan.begin();
    let newer = scan.begin();
    assert!(scan.publish(newer, vec![]).is_ok());
    assert!(scan.publish(older, vec![]).is_err());
    let in_flight = scan.begin();
    scan.reset();
    assert!(scan.publish(in_flight, vec![]).is_err());
    assert!(scan.snapshot().is_none());
}

#[test]
fn offline_picker_does_not_restore_a_route_from_another_project() {
    let home = tempfile::tempdir().unwrap();
    save_listing(
        home.path(),
        &[("endpoint-only", catalog::ModelKind::Chat, None)],
    );
    let mut cached = catalog::saved_listing_models(home.path());
    for entry in &mut cached {
        entry.available = false;
    }
    let mut cfg = config();
    let pick = |cfg: &Config, discovered: Option<&[catalog::ModelEntry]>| {
        select_chat(
            cfg,
            &cfg.selection(),
            home.path(),
            "acme",
            "endpoint-only",
            discovered,
        )
    };
    assert_eq!(
        pick(&cfg, None).unwrap().base_url,
        Some(cfg.providers["acme"].base_url.clone())
    );
    assert_eq!(
        pick(&cfg, Some(&cached)).unwrap(),
        pick(&cfg, None).unwrap()
    );
    assert!(pick(&cfg, Some(&[])).is_err());
    cfg.providers.get_mut("acme").unwrap().base_url = "https://other.example/v1".into();
    assert!(pick(&cfg, None).is_err());
    assert!(pick(&cfg, Some(&cached)).is_err());
}

fn list_for(
    config: &Config,
    user_dir: &Path,
    provider: Option<&str>,
    purpose: Purpose,
) -> Vec<Value> {
    role_list(config, user_dir, provider, purpose, None)
}

#[test]
fn provider_status_reports_each_probe_and_narrows_to_the_requested_provider() {
    let status = |id: &str, base_url: Option<&str>, state: &str| catalog::ProviderStatus {
        id: id.into(),
        label: id.to_uppercase(),
        base_url: base_url.map(str::to_owned),
        state: state.into(),
        detail: format!("{id} detail"),
        models: 2,
    };
    let providers = [
        status("acme", Some("https://acme.example/v1"), "reachable"),
        status("mlx", None, "reachable"),
        // An environment override carrying credentials must not be echoed.
        status(
            "ollama",
            Some("http://user:secret@localhost:11434"),
            "unavailable",
        ),
    ];
    let all = provider_status(&providers, None);
    assert_eq!(
        all[0],
        json!({"id":"acme","label":"ACME","base_url":"https://acme.example/v1",
            "state":"reachable","detail":"acme detail","models":2})
    );
    assert_eq!(all.as_array().unwrap().len(), 3);
    assert_eq!(all[1]["base_url"], Value::Null);
    assert_eq!(all[2]["base_url"], Value::Null);
    assert!(!all.to_string().contains("secret"), "{all}");
    for (filter, expected) in [(Some("mlx"), vec!["mlx"]), (Some("absent"), vec![])] {
        let ids: Vec<Value> = provider_status(&providers, filter)
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["id"].clone())
            .collect();
        assert_eq!(ids, expected, "{filter:?}");
    }
}
