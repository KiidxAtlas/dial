use super::*;

fn empty_env(root: &std::path::Path) -> Env {
    Env {
        path: Vec::new(),
        user_dir: root.join("user"),
    }
}

#[test]
fn doctor_diagnostics_only_offer_review_and_never_create_state() {
    let temp = tempfile::tempdir().unwrap();
    let env = empty_env(temp.path());
    let spec = doctor_choices(&Config::default());
    assert_eq!(spec.command, "setup");
    assert_eq!(spec.verb, "choose");
    let values: Vec<_> = spec.items.iter().map(|item| item.value.as_str()).collect();
    assert_eq!(values.last(), Some(&"capabilities"));
    assert!(
        deps::RECIPES
            .iter()
            .all(|recipe| !values.contains(&recipe.id)),
        "capabilities are listed by /setup alone: {values:?}"
    );
    assert_eq!(spec.items[0].value, "models");
    assert_eq!(spec.items[1].value, "providers");
    assert_eq!(spec.items[2].value, "verify-model");
    assert!(spec.items[2].detail.starts_with("Unknown"));
    assert_eq!(spec.items[3].value, "verify-coding");
    assert!(spec.items[3].detail.starts_with("Unknown"));
    assert!(
        spec.items
            .iter()
            .all(|item| !item.value.contains(char::is_whitespace))
    );
    assert!(!env.user_dir.exists());
}

#[test]
fn runtime_updates_require_the_exact_explicit_yes_action() {
    assert_eq!(update_action(&["updates"]), Some(UpdateAction::Check));
    assert_eq!(
        update_action(&["update", "llama-cpp"]),
        Some(UpdateAction::Preview("llama-cpp"))
    );
    assert_eq!(
        update_action(&["update", "llama-cpp", "yes"]),
        Some(UpdateAction::Apply("llama-cpp"))
    );
    for parts in [
        vec![],
        vec!["update"],
        vec!["update", "llama-cpp", "no"],
        vec!["update", "llama-cpp", "YES"],
        vec!["update", "llama-cpp", "yes", "extra"],
        vec!["updates", "yes"],
        vec!["llama-cpp", "yes"],
    ] {
        assert_eq!(update_action(&parts), None, "{parts:?}");
    }
}

#[test]
fn choices_only_dispatch_review_and_cover_every_capability() {
    let temp = tempfile::tempdir().unwrap();
    let spec = setup_choices(&empty_env(temp.path()));
    assert_eq!(spec.command, "setup");
    assert_eq!(spec.verb, "choose");
    assert!(spec.remove.is_none());
    assert_eq!(spec.items.len(), deps::RECIPES.len() + 8);
    for id in [
        "doctor",
        "local-model",
        "presets",
        "providers",
        "memory",
        "embeddings",
        "grounding",
        "image-embeddings",
    ]
    .into_iter()
    .chain(deps::RECIPES.iter().map(|r| r.id))
    {
        assert_eq!(spec.items.iter().filter(|item| item.value == id).count(), 1);
    }
    assert!(
        spec.items
            .iter()
            .all(|item| !item.value.contains(char::is_whitespace))
    );
    assert!(!temp.path().join("user").exists());
}

#[test]
fn local_model_checklist_uses_existing_review_and_navigation_without_writes() {
    let temp = tempfile::tempdir().unwrap();
    let env = empty_env(temp.path());
    let spec = local_model_choices(&env, &Config::default(), None);
    assert_eq!((spec.command.as_str(), spec.verb), ("setup", "choose"));
    assert_eq!(
        spec.items
            .iter()
            .map(|item| item.value.as_str())
            .collect::<Vec<_>>(),
        [
            "ollama",
            "llama-cpp",
            "mlx-runtime",
            "models",
            "providers",
            "verify-model",
            "verify-coding"
        ]
    );
    assert!(
        spec.items[..3]
            .iter()
            .all(|item| item.detail.starts_with("Not set up"))
    );
    assert!(spec.items[4].detail.starts_with("Unknown"));
    assert!(!env.user_dir.exists());
    // An installed artifact changes only runtime prerequisites, never connection health.
    let runtime = recipe("llama-cpp").unwrap();
    let install = deps::install_dir(&env.user_dir, runtime.id);
    std::fs::create_dir_all(&install).unwrap();
    std::fs::write(install.join(runtime.artifact), b"fixture").unwrap();
    crate::platform::fs::set_mode(&install.join(runtime.artifact), 0o755).unwrap();
    let updated = local_model_choices(&env, &Config::default(), None);
    assert!(updated.items[1].detail.starts_with("Ready"));
    assert!(updated.items[4].detail.starts_with("Unknown"));
    let config = Config::default();
    let discovery = crate::llm::catalog::Discovery {
        providers: vec![crate::llm::catalog::ProviderStatus {
            id: config.selection().provider,
            label: "fixture".into(),
            base_url: None,
            state: "offline".into(),
            detail: "fixture connection refused".into(),
            models: 0,
        }],
        ..Default::default()
    };
    let checked = local_model_choices(&env, &config, Some(&discovery));
    assert!(checked.items[4].detail.contains("offline"));
    assert!(
        checked.items[4]
            .detail
            .contains("fixture connection refused")
    );
}

#[test]
fn embedding_choices_use_catalog_and_never_install_directly() {
    let spec = embedding_choices();
    assert_eq!(spec.verb, "choose");
    assert!(spec.remove.is_none());
    assert_eq!(spec.items.len(), embeddings::CATALOG.len());
    for (item, model) in spec.items.iter().zip(embeddings::CATALOG) {
        assert_eq!(embeddings::model_from_id(&item.value), Some(model.name));
        assert!(item.detail.contains(&format!("{} MB", model.size_mb)));
        assert!(item.detail.contains(model.description));
    }
}

#[test]
fn vision_choices_list_each_curated_model_and_review_previews_them() {
    let temp = tempfile::tempdir().unwrap();
    let env = empty_env(temp.path());
    for kind in Kind::ALL {
        let spec = vision_choices(kind);
        assert_eq!(spec.verb, "choose");
        assert_eq!(spec.items.len(), kind.catalog().len());
        for (item, model) in spec.items.iter().zip(kind.catalog()) {
            assert_eq!(
                vision_models::parse_id(&item.value),
                Some((kind, model.repo))
            );
            assert!(item.detail.contains(&format!("{} MB", model.size_mb)));
            assert!(review_plan(&item.value, &env).unwrap().contains(model.repo));
        }
        assert!(
            review_plan(kind.id(), &env)
                .unwrap()
                .contains(kind.default_model())
        );
    }
    assert!(!env.user_dir.exists());
}

#[test]
fn review_rejects_unknown_malformed_and_manual_targets_without_writes() {
    let temp = tempfile::tempdir().unwrap();
    let env = empty_env(temp.path());
    assert!(
        review_plan("unknown-capability", &env)
            .unwrap_err()
            .contains("Unknown capability")
    );
    for id in [
        "embeddings:",
        "embeddings:-bad",
        "embeddings:bad;command",
        "embeddings-other",
    ] {
        assert!(
            review_plan(id, &env)
                .unwrap_err()
                .contains("Invalid embedding")
        );
    }
    assert_eq!(
        review_plan("hindsight", &env).unwrap_err(),
        run::preview_text("hindsight", &env)
    );
    // Without a package manager, embeddings can be set up only where Ollama has a pinned download.
    let downloads_ollama = deps::prebuilt::current_platform()
        .and_then(|platform| deps::prebuilt::OLLAMA.asset(platform))
        .is_some();
    let review = review_plan("embeddings:nomic-embed-text", &env);
    assert_eq!(review.is_ok(), downloads_ollama, "{review:?}");
    if let Ok(preview) = review {
        assert!(preview.contains("sha256"), "{preview}");
    }
    assert!(!env.user_dir.exists());
}

#[test]
fn review_preserves_full_existing_plan_and_skips_installed_targets() {
    let temp = tempfile::tempdir().unwrap();
    let env = empty_env(temp.path());
    // A fake Homebrew entry is enough for pure planning; never execute it.
    let bin = temp.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("brew"), "").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(bin.join("brew"), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let env = Env {
        path: vec![bin],
        ..env
    };
    let planned = if cfg!(windows) { "node" } else { "ollama" };
    assert_eq!(
        review_plan(planned, &env).unwrap(),
        run::preview_text(planned, &env)
    );
    // A shell script cannot stand in for a PE executable on Windows.
    let installed = if cfg!(windows) { "llama-cpp" } else { "bun" };
    let artifact =
        deps::install_dir(&env.user_dir, installed).join(deps::recipe(installed).unwrap().artifact);
    std::fs::create_dir_all(artifact.parent().unwrap()).unwrap();
    std::fs::write(&artifact, "#!/bin/sh\necho 1.3.14\n").unwrap();
    crate::platform::fs::set_mode(&artifact, 0o755).unwrap();
    assert!(
        review_plan(installed, &env)
            .unwrap_err()
            .contains("already set up")
    );
}

fn with_role(config: &mut Config, role: &str) {
    let selection: crate::llm::model_config::ModelSelection =
        toml::from_str("provider = \"ollama\"\nmodel = \"m\"").unwrap();
    config.model_roles.insert(role.into(), selection);
}

#[test]
fn memory_choices_list_every_backend_with_status_and_mark_the_current_one() {
    let config = Config::default();
    let spec = memory_choices(&config);
    assert_eq!(spec.command, "setup");
    assert_eq!(spec.verb, "choose");
    assert_eq!(spec.items.len(), BACKENDS.len());
    for (id, _, _) in BACKENDS {
        assert_eq!(
            spec.items
                .iter()
                .filter(|item| item.value == format!("memory:{}", id.as_str()))
                .count(),
            1
        );
    }
    let current: Vec<_> = spec.items.iter().filter(|item| item.current).collect();
    assert_eq!(current.len(), 1);
    assert_eq!(current[0].value, "memory:provenance");
    let local = spec
        .items
        .iter()
        .find(|item| item.value == "memory:local")
        .unwrap();
    assert!(local.detail.contains("Not ready"), "{}", local.detail);
    assert!(local.detail.contains("/roles"), "{}", local.detail);
    let hindsight = spec
        .items
        .iter()
        .find(|item| item.value == "memory:hindsight")
        .unwrap();
    assert!(
        hindsight.detail.contains("Service URL"),
        "{}",
        hindsight.detail
    );
}

#[test]
fn backend_missing_separates_blocking_and_optional_steps() {
    let mut config = Config::default();
    let saves = |optional: &[String]| {
        optional
            .iter()
            .any(|line| line.contains("memory role (or the small role) in Alt+M"))
    };
    // Auto-retain is opt-in, so by default no role is needed to save facts.
    let (_, optional) = backend_missing(&config, MemoryBackendId::Semantic);
    assert!(!saves(&optional), "{optional:?}");
    config.memory.semantic.auto_retain = true;
    let (blocking, optional) = backend_missing(&config, MemoryBackendId::Semantic);
    assert!(blocking.is_empty(), "{blocking:?}");
    assert!(optional.iter().any(|line| line.contains("embedding role")));
    assert!(saves(&optional), "{optional:?}");
    with_role(&mut config, "embedding");
    with_role(&mut config, "memory");
    assert_eq!(
        backend_missing(&config, MemoryBackendId::Semantic),
        (Vec::new(), Vec::new())
    );
    let mut small_only = Config::default();
    small_only.memory.semantic.auto_retain = true;
    with_role(&mut small_only, "small");
    let (_, optional) = backend_missing(&small_only, MemoryBackendId::Semantic);
    assert!(
        !optional.iter().any(|line| line.contains("save facts")),
        "the small role runs auto-retain: {optional:?}"
    );
    assert!(
        backend_missing(&config, MemoryBackendId::Local)
            .0
            .is_empty()
    );
    config.memory.semantic.embedding_model = "half".into();
    assert!(
        backend_missing(&config, MemoryBackendId::Semantic).0[0].contains("set both or clear both")
    );
    let mut sharp = Config::default();
    assert!(
        !backend_missing(&sharp, MemoryBackendId::Sharpshooter)
            .0
            .is_empty()
    );
    sharp.memory.sharpshooter.model = "ollama/qwen3".into();
    assert!(
        backend_missing(&sharp, MemoryBackendId::Sharpshooter)
            .0
            .is_empty()
    );
    let report = switch_report(&config, MemoryBackendId::Local);
    assert!(
        report.contains("This project's settings still select Provenance facts"),
        "{report}"
    );
    let report = switch_report(&Config::default(), MemoryBackendId::Provenance);
    assert!(
        report.contains("Ready: nothing else to set up."),
        "{report}"
    );
}

#[test]
fn an_existing_executable_is_named_by_the_rest_of_the_line() {
    for (args, want) in [
        ("vllm use /opt/v/vllm", Some(("vllm", Some("/opt/v/vllm")))),
        (
            "llama-cpp  use  /My Apps/llama-server ",
            Some(("llama-cpp", Some("/My Apps/llama-server"))),
        ),
        (
            "llama-cpp use \"/My Apps/llama-server\"",
            Some(("llama-cpp", Some("/My Apps/llama-server"))),
        ),
        ("vllm use default", Some(("vllm", None))),
        ("vllm use", None),
        ("vllm user", None),
        ("vllm yes", None),
        ("vllm", None),
    ] {
        let want = want.map(|(id, path)| (id, path.map(std::path::PathBuf::from)));
        assert_eq!(executable_choice(args), want, "{args}");
    }
}
