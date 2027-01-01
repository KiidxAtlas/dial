#[test]
fn policy_overrides_are_isolated_recorded_and_hashed() {
    let root = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let layout = Layout::with_user_dir(root.path(), home.path().to_owned()).unwrap();
    let base: Config =
        toml::from_str("[providers.local]\nbase_url = 'https://127.0.0.1:8443/v1'\n").unwrap();
    let mut configuration = requested(Path::new("model"));
    configuration.provider = "local".into();
    configuration.quantization_bits = None;
    let (_, before) = select_configuration(
        &layout,
        &base,
        &mut configuration,
        &MachineBenchmarkPolicy::default(),
    )
    .unwrap();
    configuration.policy = PolicyOverrides {
        strict_requirements: Some(true),
        review_enabled: Some(true),
        review_min_changed_files: Some(2),
        review_max_rounds: Some(2),
        review_sensitive_paths: Some(vec!["src/security".into()]),
    };
    let (selected, settings) = select_configuration(
        &layout,
        &base,
        &mut configuration,
        &MachineBenchmarkPolicy::default(),
    )
    .unwrap();
    assert_eq!(settings["policy_contract_version"], 1);
    assert_eq!(settings["verification"]["strict_requirements"], true);
    assert_eq!(settings["verification"]["review"]["enabled"], true);
    assert_eq!(settings["verification"]["review"]["min_changed_files"], 2);
    assert_ne!(settings["policy_sha256"], before["policy_sha256"]);
    let policy_hash =
        dial_core::sha256_hex(serde_json::to_vec(&shipped_policy(&selected)).unwrap());
    assert_eq!(settings["policy_sha256"], policy_hash);
    assert_eq!(shipped_policy(&base).strict_requirements, Some(false));
    let frozen = freeze_source(root.path()).unwrap();
    let contract = |config: &Config| {
        dial::benchmark::records::Contract::new(
        &BenchmarkSuite::parse_toml("version=1\nname='policy'\n[[cases]]\nid='one'\nprompt='test'\nchecks=[{kind='file_exists',path='ok'}]\n").unwrap(),
        frozen.path(), &serde_json::to_value(config).unwrap()).unwrap()
    };
    assert_ne!(
        contract(&base).configuration_sha256,
        contract(&selected).configuration_sha256
    );
    configuration.policy.review_max_rounds = Some(4);
    assert!(
        select_configuration(
            &layout,
            &base,
            &mut configuration,
            &MachineBenchmarkPolicy::default()
        )
        .is_err()
    );
}

use super::*;

fn requested(model: &Path) -> MachineConfiguration {
    MachineConfiguration {
        name: "candidate".into(),
        provider: "mlx".into(),
        model: model.to_string_lossy().into_owned(),
        context_window: 8192,
        quantization_bits: Some(4),
        adapter: None,
        assistance: Default::default(),
        draft_model: None,
        num_draft_tokens: None,
        kv_bits: None,
        kv_group_size: None,
        quantized_kv_start: None,
        efficiency: Default::default(),
        policy: Default::default(),
        experimental: Default::default(),
        integration: Default::default(),
    }
}

#[test]
fn configuration_preflight_checks_quantization_and_adapter_identity() {
    let root = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let layout = Layout::with_user_dir(root.path(), home.path().to_owned()).unwrap();
    let model = root.path().join("model");
    fs::create_dir(&model).unwrap();
    fs::write(
        model.join("config.json"),
        r#"{"quantization":{"bits":4,"group_size":64}}"#,
    )
    .unwrap();
    let mut configuration = requested(&model);
    let (selected, settings) = select_configuration(
        &layout,
        &Config::default(),
        &mut configuration,
        &MachineBenchmarkPolicy::default(),
    )
    .unwrap();
    assert_eq!(selected.context_window, 8192);
    assert_eq!(settings["quantization_metadata"]["bits"], 4);
    configuration.quantization_bits = Some(8);
    assert!(
        select_configuration(
            &layout,
            &selected,
            &mut configuration,
            &MachineBenchmarkPolicy::default()
        )
        .is_err()
    );
    configuration.quantization_bits = Some(4);
    let adapter = root.path().join("adapter");
    fs::create_dir(&adapter).unwrap();
    fs::write(adapter.join("adapters.safetensors"), []).unwrap();
    fs::write(
        adapter.join("adapter_config.json"),
        r#"{"model":"/different/model"}"#,
    )
    .unwrap();
    configuration.adapter = Some(adapter.clone());
    assert!(
        select_configuration(
            &layout,
            &selected,
            &mut configuration,
            &MachineBenchmarkPolicy::default()
        )
        .is_err()
    );
    fs::write(
        adapter.join("adapter_config.json"),
        serde_json::to_vec(&json!({"model":model})).unwrap(),
    )
    .unwrap();
    let (_, settings) = select_configuration(
        &layout,
        &selected,
        &mut configuration,
        &MachineBenchmarkPolicy::default(),
    )
    .unwrap();
    assert!(settings["adapter_metadata"]["model"].is_string());
}

#[test]
fn remote_inference_needs_explicit_opt_in() {
    let root = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let layout = Layout::with_user_dir(root.path(), home.path().to_owned()).unwrap();
    let base: Config = toml::from_str(
        r#"
            [providers.remote]
            base_url = "https://example.com/v1"
        "#,
    )
    .unwrap();
    let mut configuration = MachineConfiguration {
        name: "remote".into(),
        provider: "remote".into(),
        model: "operator-model".into(),
        context_window: 8192,
        quantization_bits: None,
        adapter: None,
        assistance: Default::default(),
        draft_model: None,
        num_draft_tokens: None,
        kv_bits: None,
        kv_group_size: None,
        quantized_kv_start: None,
        efficiency: Default::default(),
        policy: Default::default(),
        experimental: Default::default(),
        integration: Default::default(),
    };
    let policy = MachineBenchmarkPolicy::default();
    assert!(
        select_configuration(&layout, &base, &mut configuration, &policy)
            .unwrap_err()
            .to_string()
            .contains("allow_remote")
    );
    let opted_in = MachineBenchmarkPolicy {
        allow_remote: true,
        ..policy
    };
    let (selected, _) =
        select_configuration(&layout, &base, &mut configuration, &opted_in).unwrap();
    assert_eq!(selected.model, "operator-model");
}

#[test]
fn assist_variants_change_exactly_one_feature_from_dial() {
    let configurations = assist_configurations(&Config::default(), "openai", "model");
    let names: Vec<_> = configurations.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names[..2], ["raw", "dial"]);
    assert_eq!(names.len(), 7 + ASSIST_VARIANTS.len() + 8);
    assert_eq!(configurations[1].assistance.lean_local, Some(LeanLocal::On));
    let sections = |c: &MachineConfiguration| json!({"assistance": c.assistance, "policy": c.policy, "experimental": c.experimental, "efficiency": c.efficiency});
    let dial = sections(&configurations[1]);
    for variant in &configurations[2..] {
        let value = sections(variant);
        let changed = ["assistance", "policy", "experimental", "efficiency"]
            .iter()
            .map(|section| {
                dial[section]
                    .as_object()
                    .unwrap()
                    .iter()
                    .filter(|(key, before)| value[section][key.as_str()] != **before)
                    .count()
            })
            .sum::<usize>();
        assert_eq!(
            changed, 1,
            "{} must change exactly one feature",
            variant.name
        );
    }
}

#[test]
fn assist_comparisons_pin_independent_effective_settings() {
    let root = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let layout = Layout::with_user_dir(root.path(), home.path().to_owned()).unwrap();
    let mut user: Config =
        toml::from_str("[providers.local]\nbase_url = 'https://127.0.0.1:8443/v1'\n").unwrap();
    user.edit_mode_override = Some(EditMode::Patch);
    user.assistance.coding_core = true;
    let mut rows = assist_configurations(&user, "local", "model");
    for (name, mode, core) in [
        ("raw", EditMode::Hashline, false),
        ("dial", EditMode::Hashline, false),
        ("ablate-edit_mode", EditMode::Replace, false),
        ("edit-apply_patch", EditMode::ApplyPatch, false),
        ("enable-coding_core", EditMode::Hashline, true),
    ] {
        let row = rows.iter_mut().find(|row| row.name == name).unwrap();
        let (selected, settings) =
            select_configuration(&layout, &user, row, &MachineBenchmarkPolicy::default()).unwrap();
        assert_eq!(
            selected.resolved_edit_mode(&selected.harness),
            mode,
            "{name}"
        );
        let assistance = &settings["assistance"];
        assert_eq!(assistance["edit_mode"], json!(mode), "{name}");
        assert_eq!(assistance["coding_core"], core, "{name}");
    }
}

/// An experiment row that sets a switch to its shipped default measures nothing: each row must
/// change the effective experimental settings of a shipped config.
#[test]
fn experiment_variants_change_the_shipped_experimental_settings() {
    let shipped = Config::default();
    let baseline = serde_json::to_value(shipped.experimental).unwrap();
    let rows: Vec<_> = assist_configurations(&shipped, "openai", "model")
        .into_iter()
        .filter(|c| c.experimental != ExperimentalOverrides::default())
        .collect();
    assert_eq!(rows.len(), 8);
    for variant in rows {
        let mut config = shipped.clone();
        apply_experimental(&mut config, &variant.experimental);
        assert_ne!(
            serde_json::to_value(config.experimental).unwrap(),
            baseline,
            "{} must change a shipped experimental setting",
            variant.name
        );
    }
}

#[test]
fn advisory_ablation_never_changes_an_operator_block() {
    use dial::config::tools::bash_interceptor::InterceptMode;
    let mut config = Config::default();
    let variant = assist_configurations(&config, "openai", "model")
        .into_iter()
        .find(|v| v.name == "ablate-bash_hints")
        .unwrap();
    apply_assistance(&mut config, &variant.assistance);
    assert!(!config.bash_interceptor.enabled);
    config.bash_interceptor.enabled = true;
    config.bash_interceptor.mode = InterceptMode::Block;
    apply_assistance(&mut config, &variant.assistance);
    assert!(config.bash_interceptor.enabled);
    assert_eq!(assistance_settings(&config)["bash_hints"], false);
}

#[test]
fn dial_baseline_tracks_shipped_defaults_and_ignores_user_config() {
    let shipped = Config::default();
    let mut user = Config::default();
    user.assistance.compact_tools = false;
    user.assistance.repair_hints = true;
    user.assistance.lean_local = LeanLocal::Off;
    user.efficiency.history_token_cap = 8192;
    let configurations = assist_configurations(&user, "openai", "model");
    let dial = &configurations[1];
    // Shipped: compact_tools is on, repair_hints is off, lean_local is on.
    assert_eq!(dial.assistance.compact_tools, Some(true));
    assert_eq!(dial.assistance.repair_hints, Some(false));
    assert_eq!(dial.assistance.lean_local, Some(LeanLocal::On));
    assert_eq!(
        dial.assistance.initial_tool_limit,
        Some(shipped.assistance.initial_tool_limit)
    );
    assert_eq!(
        dial.assistance.reliability_gate,
        Some(shipped.reliability.enabled)
    );
    assert_eq!(
        dial.efficiency.history_token_cap,
        Some(shipped.efficiency.history_token_cap)
    );
    // Default-on features are ablated by variants, and default-off ones enabled.
    let ablate = configurations
        .iter()
        .find(|c| c.name == "ablate-compact_tools")
        .unwrap();
    assert_eq!(ablate.assistance.compact_tools, Some(false));
    let enable = configurations
        .iter()
        .find(|c| c.name == "enable-repair_hints")
        .unwrap();
    assert_eq!(enable.assistance.repair_hints, Some(true));
    assert_eq!(configurations[2].assistance.lean_local, Some(LeanLocal::On));
    assert!(
        configurations
            .iter()
            .filter(|c| c.name != "enable-shake_before_summary")
            .all(|c| c.efficiency == dial.efficiency)
    );
    // The structured-tool ablation pins the bash-only roster; the baseline restores the default.
    assert_eq!(dial.assistance.bash_only, Some(false));
    let bash = configurations
        .iter()
        .find(|c| c.name == "ablate-structured_tools")
        .unwrap();
    assert_eq!(bash.assistance.bash_only, Some(true));
    let shake = configurations
        .iter()
        .find(|c| c.name == "enable-shake_before_summary")
        .unwrap();
    assert_eq!(
        shake.efficiency.compaction_method_order.as_ref().unwrap()[..2],
        [CompactionMethod::Remote, CompactionMethod::Shake]
    );
}

#[test]
fn bash_only_override_pins_the_roster_in_the_isolated_config_and_is_recorded() {
    let root = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let layout = Layout::with_user_dir(root.path(), home.path().to_owned()).unwrap();
    let base: Config =
        toml::from_str("[providers.local]\nbase_url = 'https://127.0.0.1:8443/v1'\n").unwrap();
    let mut configuration = requested(Path::new("model"));
    configuration.provider = "local".into();
    configuration.quantization_bits = None;
    let policy = MachineBenchmarkPolicy::default();
    configuration.assistance.bash_only = Some(true);
    let (selected, settings) =
        select_configuration(&layout, &base, &mut configuration, &policy).unwrap();
    assert_eq!(selected.harness.tools, ["bash", "todo", "verify", "finish"]);
    assert_eq!(settings["assistance"]["bash_only"], true);
    // `false` restores the shipped roster; unset keeps the operator's.
    configuration.assistance.bash_only = Some(false);
    let (selected, settings) =
        select_configuration(&layout, &base, &mut configuration, &policy).unwrap();
    assert_eq!(selected.harness.tools, dial::config::tools::default_tools());
    assert_eq!(settings["assistance"]["bash_only"], false);
    // Duplicate compaction methods fail before any inference.
    configuration.efficiency.compaction_method_order =
        Some(vec![CompactionMethod::Shake, CompactionMethod::Shake]);
    assert!(select_configuration(&layout, &base, &mut configuration, &policy).is_err());
}

#[test]
fn efficiency_overrides_stay_in_the_isolated_config_and_are_bounded() {
    let root = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let layout = Layout::with_user_dir(root.path(), home.path().to_owned()).unwrap();
    let base: Config = toml::from_str(
        r#"
            [providers.local]
            base_url = "https://127.0.0.1:8443/v1"
        "#,
    )
    .unwrap();
    let mut configuration = MachineConfiguration {
        name: "context".into(),
        provider: "local".into(),
        model: "operator-model".into(),
        context_window: 8192,
        quantization_bits: None,
        adapter: None,
        assistance: Default::default(),
        efficiency: EfficiencyOverrides {
            compact_requests: Some(false),
            tool_preview_bytes: Some(2048),
            history_token_cap: Some(65_536),
            compaction_enabled: Some(false),
            keep_recent_tokens: Some(4096),
            compaction_method_order: None,
        },
        draft_model: None,
        num_draft_tokens: None,
        kv_bits: None,
        kv_group_size: None,
        quantized_kv_start: None,
        policy: Default::default(),
        experimental: Default::default(),
        integration: Default::default(),
    };
    let policy = MachineBenchmarkPolicy::default();
    let (selected, settings) =
        select_configuration(&layout, &base, &mut configuration, &policy).unwrap();
    assert!(!selected.efficiency.compact_requests);
    assert_eq!(settings["efficiency"]["compact_requests"], false);
    assert!(base.efficiency.compact_requests);
    assert_eq!(selected.efficiency.tool_preview_bytes, 2048);
    assert_eq!(selected.efficiency.history_token_cap, 65_536);
    assert!(!selected.compaction.enabled);
    assert_eq!(selected.compaction.keep_recent_tokens, 4096);
    assert_eq!(settings["efficiency"]["history_token_cap"], 65_536);
    assert_eq!(settings["efficiency"]["tool_preview_bytes"], 2048);
    // The operator's base config is never mutated by an experiment override.
    let defaults = Config::default();
    assert_eq!(
        base.efficiency.history_token_cap,
        defaults.efficiency.history_token_cap
    );
    assert_eq!(
        base.efficiency.tool_preview_bytes,
        defaults.efficiency.tool_preview_bytes
    );
    assert_eq!(base.compaction.enabled, defaults.compaction.enabled);
    // Out-of-bounds values fail before any inference.
    configuration.efficiency.history_token_cap = Some(1);
    assert!(select_configuration(&layout, &base, &mut configuration, &policy).is_err());
    configuration.efficiency = EfficiencyOverrides {
        tool_preview_bytes: Some(10),
        ..Default::default()
    };
    assert!(select_configuration(&layout, &base, &mut configuration, &policy).is_err());
}

#[test]
fn suite_grader_commands_never_enter_the_child_configuration() {
    let mut base = Config::default();
    base.verification.requirements.insert(
        "ambient".into(),
        dial::config::types::VerificationRequirement {
            checks: vec!["missing".into()],
            visual: false,
            ..Default::default()
        },
    );
    let baseline = isolated_config(&base);
    assert!(baseline.verification.requirements.is_empty());
    // The sentinel is only a suite grader command; the agent-visible child must never contain it.
    let case = BenchmarkSuite::parse_toml("version=1\nname='contract'\n[[cases]]\nid='one'\nprompt='test'\nchecks=[{kind='command',command='printf grader-sentinel-7f3a'}]\n").unwrap().cases.remove(0);
    assert_eq!(case.checks.len(), 1);
    let child = case_contract(&baseline, &case).unwrap();
    assert!(child.verification.commands.is_empty());
    assert!(child.verification.requirements.is_empty());
    assert!(
        !toml::to_string(&child)
            .unwrap()
            .contains("grader-sentinel-7f3a")
    );
    // Strict variants without an explicit valid contract are unavailable, never a passing no-op.
    let mut strict = baseline.clone();
    strict.verification.strict_requirements = true;
    assert!(
        case_contract(&strict, &case)
            .unwrap_err()
            .is::<dial::benchmark::AgentUnavailable>()
    );
    // An explicit agent-visible contract satisfies the gate and is passed through unchanged.
    strict
        .verification
        .commands
        .push(dial::config::types::VerificationCommand {
            name: "explicit".into(),
            command: "true".into(),
            file_extensions: vec![],
            timeout_secs: 120,
        });
    strict.verification.requirements.insert(
        "explicit".into(),
        dial::config::types::VerificationRequirement {
            checks: vec!["explicit".into()],
            visual: false,
            ..Default::default()
        },
    );
    let explicit = case_contract(&strict, &case).unwrap();
    assert_eq!(explicit.verification.commands.len(), 1);
    assert_eq!(explicit.verification.requirements.len(), 1);
}

#[test]
fn review_experiment_pins_measured_model_at_both_isolation_points() {
    let mut config = Config {
        model: "measured".into(),
        ..Config::default()
    };
    config.verification.review.enabled = Some(true);
    config.model_roles.insert(
        "coach".into(),
        dial::llm::model_config::ModelSelection::new("mlx", "ambient-coach"),
    );
    let selected = integration::isolate(&config, &Default::default()).unwrap();
    assert_eq!(selected.model_roles["coach"].model, "measured");
    let second = integration::isolate(&selected, &Default::default()).unwrap();
    assert_eq!(second.model_roles["coach"], selected.selection());
    assert_eq!(second.model_roles.len(), 1);
}
