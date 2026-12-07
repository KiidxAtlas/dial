use super::*;
use std::cell::Cell;

fn fixture() -> (tempfile::TempDir, Layout, Config, ModelScan) {
    use crate::llm::model_config::ProviderSpec;
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("project");
    std::fs::create_dir(&project).unwrap();
    let layout = Layout::with_user_dir(&project, dir.path().join("private")).unwrap();
    let mut config = Config {
        user_dir: layout.user_dir.clone(),
        state_dir: layout.state_dir.clone(),
        provider: Some("acme".into()),
        model: "opaque".into(),
        ..Default::default()
    };
    config.providers.insert(
        "acme".into(),
        ProviderSpec {
            base_url: "https://acme.invalid/v1".into(),
            ..Default::default()
        },
    );
    let scan = ModelScan::default();
    (dir, layout, config, scan)
}

fn entry(config: &Config, model: &str, metadata: catalog::ModelMetadata) -> catalog::ModelEntry {
    catalog::ModelEntry {
        selection: ModelSelection {
            base_url: Some(config.providers["acme"].base_url.clone()),
            ..ModelSelection::new("acme", model)
        },
        label: model.into(),
        source: "fixture".into(),
        available: true,
        metadata,
    }
}

fn list(layout: &Layout, config: &Config, scan: &ModelScan, role: Option<Role>) -> Vec<Value> {
    inventory_list(
        layout,
        config,
        &config.selection(),
        Some("acme"),
        role,
        scan,
        false,
    )
}

fn row<'a>(rows: &'a [Value], model: &str) -> &'a Value {
    rows.iter().find(|row| row["model_id"] == model).unwrap()
}

#[test]
fn inventory_projects_declarations_without_hiding_unknowns_or_changing_legacy() {
    let (_dir, layout, mut config, scan) = fixture();
    let mut embedding = catalog::ModelMetadata {
        kind: catalog::ModelKind::Embedding,
        ..Default::default()
    };
    embedding.declared_operations.embedding = true;
    let rows = vec![
        entry(
            &config,
            "opaque",
            catalog::ModelMetadata {
                vision: Some(true),
                ..Default::default()
            },
        ),
        entry(&config, "vectors", embedding),
    ];
    scan.publish(scan.begin(), rows.clone()).unwrap();
    let all = list(&layout, &config, &scan, None);
    let vectors = list(&layout, &config, &scan, Some(Role::Embedding));
    assert_eq!(
        row(&all, "vectors")["role_readiness"],
        row(&vectors, "vectors")["role_readiness"]
    );
    assert_eq!(
        row(&vectors, "vectors")["role_readiness"]["embedding"]["evidence"],
        "declared"
    );
    assert_eq!(row(&vectors, "vectors")["enabled"], true);
    assert_eq!(row(&vectors, "opaque")["enabled"], false);
    assert!(row(&all, "vectors")["role_readiness"].get("chat").is_none());
    assert_ne!(
        row(&all, "opaque")["role_readiness"]["image"]["state"],
        "ready"
    );
    assert!(
        !list(&layout, &config, &scan, Some(Role::Chat))
            .iter()
            .any(|row| row["model_id"] == "vectors")
    );
    assert!(
        chat_list(
            &config,
            &config.selection(),
            &layout.user_dir,
            Some("acme"),
            Some(&rows)
        )
        .iter()
        .all(|r| r.get("role_readiness").is_none())
    );
    config.providers.get_mut("acme").unwrap().enabled = false;
    assert!(list(&layout, &config, &scan, None).is_empty());
}

thread_local! { static CALLS: Cell<usize> = const { Cell::new(0) }; }

fn probe_ready(ctx: &VerifyContext<'_>) -> Readiness {
    CALLS.set(CALLS.get() + 1);
    assert_eq!(ctx.entry.selection.model, "opaque");
    Readiness::new(ReadinessState::Ready, Evidence::Probe)
}

fn probe_failed(_: &VerifyContext<'_>) -> Readiness {
    Readiness::new(ReadinessState::Unverified, Evidence::Probe)
        .reason("wrong_shape", "synthetic failure detail")
}

fn verify(
    layout: &Layout,
    config: &Config,
    scan: &ModelScan,
    probe: crate::llm::catalog::readiness::RoleVerifier,
    fresh: impl FnOnce() -> Result<(Layout, Config)>,
) -> Result<Value> {
    let mut registry = RoleVerifiers::default();
    registry.register(Role::Chat, probe);
    verify_with(
        (layout, config),
        &config.selection(),
        scan,
        &json!({"provider":"acme","model_id":"opaque","role":"chat"}),
        Arc::new(AtomicBool::new(false)),
        fresh,
        &registry,
    )
}

#[test]
fn verify_is_explicit_rechecks_resolution_and_deduplicates_in_flight() {
    let (_dir, layout, config, scan) = fixture();
    let fresh = || Ok((layout.clone(), config.clone()));
    let require = || {
        require_ready(
            &layout,
            &config,
            &config.selection(),
            &scan,
            Role::Chat,
            "acme",
            "opaque",
        )
    };
    CALLS.set(0);
    assert_eq!(
        row(&list(&layout, &config, &scan, Some(Role::Chat)), "opaque")["enabled"],
        false
    );
    assert!(require().is_err());
    assert_eq!(CALLS.get(), 0);
    let stale = verify(&layout, &config, &scan, probe_ready, || {
        let mut changed = config.clone();
        changed.providers.get_mut("acme").unwrap().base_url = "https://different.invalid".into();
        Ok((layout.clone(), changed))
    })
    .unwrap_err();
    assert!(stale.to_string().contains("changed during verification"));
    assert!(require().is_err());
    let result = verify(&layout, &config, &scan, probe_ready, || {
        let duplicate = verify(&layout, &config, &scan, probe_ready, fresh).unwrap_err();
        assert!(duplicate.to_string().contains("already being verified"));
        fresh()
    })
    .unwrap();
    assert_eq!(result["readiness"]["state"], "ready");
    assert_eq!(require().unwrap().model, "opaque");
    assert_eq!(CALLS.get(), 2);
    assert!(
        !cache_path(&layout).exists(),
        "unknown revision must not be durable"
    );
}

#[test]
fn probe_failure_overrides_declaration_and_persistence_is_redacted_and_revision_bound() {
    let (_dir, layout, config, scan) = fixture();
    let model = |digest| {
        let mut metadata = catalog::ModelMetadata {
            kind: catalog::ModelKind::Chat,
            ollama_digest: Some([digest; 32]),
            ..Default::default()
        };
        metadata.declared_operations.chat = true;
        entry(&config, "opaque", metadata)
    };
    scan.publish(scan.begin(), vec![model(1)]).unwrap();
    let current = config.selection();
    assert!(
        require_ready(
            &layout,
            &config,
            &current,
            &scan,
            Role::Chat,
            "acme",
            "opaque"
        )
        .is_ok()
    );
    verify(&layout, &config, &scan, probe_failed, || {
        Ok((layout.clone(), config.clone()))
    })
    .unwrap();
    assert!(
        require_ready(
            &layout,
            &config,
            &current,
            &scan,
            Role::Chat,
            "acme",
            "opaque"
        )
        .is_err()
    );
    let bytes = std::fs::read_to_string(cache_path(&layout)).unwrap();
    assert!(!bytes.contains("synthetic failure detail") && !bytes.contains("acme"));
    let reopened = ModelScan::default();
    reopened.publish(reopened.begin(), vec![model(1)]).unwrap();
    assert!(
        require_ready(
            &layout,
            &config,
            &current,
            &reopened,
            Role::Chat,
            "acme",
            "opaque"
        )
        .is_err()
    );
    reopened.publish(reopened.begin(), vec![model(2)]).unwrap();
    assert!(
        require_ready(
            &layout,
            &config,
            &current,
            &reopened,
            Role::Chat,
            "acme",
            "opaque"
        )
        .is_ok()
    );
}

#[test]
fn verified_unpinned_route_does_not_follow_connection_into_another_workspace() {
    let (dir, layout, config, scan) = fixture();
    let other_project = dir.path().join("other-project");
    std::fs::create_dir(&other_project).unwrap();
    let other_layout = Layout::with_user_dir(&other_project, layout.user_dir.clone()).unwrap();
    let other_config = Config {
        state_dir: other_layout.state_dir.clone(),
        ..config.clone()
    };
    verify(&layout, &config, &scan, probe_ready, || {
        Ok((layout.clone(), config.clone()))
    })
    .unwrap();
    assert_eq!(
        row(&list(&layout, &config, &scan, Some(Role::Chat)), "opaque")["enabled"],
        true
    );

    scan.reset(); // The connection moves to another workspace but keeps its scan owner.
    let other_rows = list(&other_layout, &other_config, &scan, Some(Role::Chat));
    assert_eq!(
        row(&other_rows, "opaque")["role_readiness"]["chat"]["state"],
        "unverified"
    );
}

#[test]
fn explicit_embedding_override_takes_precedence_over_local_checkpoint_readiness() {
    let (dir, _layout, config, _scan) = fixture();
    let path = dir.path().join("embedding.gguf");
    let candidate = Candidate {
        entry: catalog::ModelEntry {
            selection: ModelSelection::new("mlx", path.to_str().unwrap()),
            label: "Local embedding".into(),
            source: "fixture".into(),
            available: true,
            metadata: catalog::ModelMetadata {
                kind: catalog::ModelKind::Embedding,
                format: Some(crate::llm::local_format::LocalFormat::Gguf),
                ..Default::default()
            },
        },
        sources: vec!["local".into()],
        ambiguous: false,
    };
    let status = |config: &Config| preflight(config, &candidate, Role::Embedding).unwrap();
    assert_eq!(
        status(&config).reason_code.as_deref(),
        Some("gguf_embedding_runner_missing")
    );
    for (base_url, model) in [
        ("https://embedding.invalid/v1", ""),
        ("", "other-model"),
        ("https://embedding.invalid/v1", "other-model"),
    ] {
        let mut config = config.clone();
        config.memory.semantic.embedding_base_url = base_url.into();
        config.memory.semantic.embedding_model = model.into();
        let result = status(&config);
        assert_eq!(result.state, ReadinessState::NeedsSetup);
        assert_eq!(result.reason_code.as_deref(), Some("embedding_override"));
    }
}

#[test]
fn companion_assignment_saves_the_exact_route_without_readiness() {
    use crate::config::settings_store::{self, Scope};

    let (_dir, layout, mut config, scan) = fixture();
    let primary = entry(&config, "opaque", Default::default());
    let mut second = primary.clone();
    second.selection.base_url = Some("https://second.invalid/v1".into());
    config.model_favorites.push(second.selection.clone());
    let mut different_provider = primary.clone();
    different_provider.selection.provider = "other".into();
    different_provider.selection.base_url = Some("https://other.invalid/v1".into());
    config
        .model_favorites
        .push(different_provider.selection.clone());
    scan.publish(
        scan.begin(),
        vec![primary, second.clone(), different_provider],
    )
    .unwrap();

    let current = config.selection();
    let rows = inventory_list(
        &layout,
        &config,
        &current,
        None,
        Some(Role::Chat),
        &scan,
        true,
    );
    let matching: Vec<_> = rows.iter().filter(|r| r["model_id"] == "opaque").collect();
    assert_eq!(matching.len(), 3);
    let exact = matching
        .iter()
        .find(|r| r["base_url"] == "https://second.invalid/v1")
        .unwrap();
    let id = exact["route_id"].as_str().unwrap();
    assert_eq!(exact["role_readiness"]["chat"]["state"], "unverified");
    let apply = |params| set_role_model_for_scan(&layout, &config, &params, None, Some(&scan));
    let bare =
        apply(json!({"role":"companion","provider":"acme","model_id":"opaque","inventory":true}))
            .unwrap_err();
    assert!(
        bare.to_string()
            .contains("More than one endpoint or account")
    );
    assert!(apply(json!({"role":"companion","provider":"other","model_id":"opaque","inventory":true,"route_id":id})).is_err());

    // A failed diagnostic must not prevent saving the selected Companion route.
    let mut registry = RoleVerifiers::default();
    registry.register(Role::Chat, |ctx| {
        assert_eq!(
            ctx.entry.selection.base_url.as_deref(),
            Some("https://second.invalid/v1")
        );
        Readiness::new(ReadinessState::NeedsSetup, Evidence::Probe)
    });
    let result = verify_with(
        (&layout, &config),
        &current,
        &scan,
        &json!({"role":"chat","provider":"acme","model_id":"opaque","route_id":id}),
        Arc::new(AtomicBool::new(false)),
        || Ok((layout.clone(), config.clone())),
        &registry,
    )
    .unwrap();
    assert_eq!(result["readiness"]["state"], "needs_setup");
    assert!(apply(json!({"role":"small","provider":"acme","model_id":"opaque","inventory":true,"route_id":id})).is_err());
    for role in ["task", "companion"] {
        apply(json!({"role":role,"provider":"acme","model_id":"opaque","inventory":true,"route_id":id})).unwrap();
        let layer = settings_store::load_layer(&layout, Scope::Global).unwrap();
        let saved: ModelSelection = layer["model_roles"][role].clone().try_into().unwrap();
        assert_eq!(saved.provider, "acme");
        assert_eq!(saved.model, "opaque");
        assert_eq!(saved.base_url, second.selection.base_url);
        assert_eq!(preference(&config, &saved), id);
    }

    let ordinary = |role, model_id| json!({"role":role,"provider":"acme","model_id":model_id});
    assert!(apply(ordinary("companion", "nonexistent")).is_err());
    let discovered = scan.snapshot();
    let expected = select_chat(
        &config,
        &current,
        &layout.user_dir,
        "acme",
        "opaque",
        discovered.as_deref(),
    )
    .unwrap();
    set_role_model(
        &layout,
        &config,
        &ordinary("companion", "opaque"),
        discovered.as_deref(),
    )
    .unwrap();
    let layer = settings_store::load_layer(&layout, Scope::Global).unwrap();
    let saved: ModelSelection = layer["model_roles"]["companion"]
        .clone()
        .try_into()
        .unwrap();
    assert_eq!(saved, expected);
}
