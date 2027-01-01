use super::*;
use crate::agent::NullUi;
use crate::config::types::Version;
use crate::llm::model_config::ApiProtocol;
use crate::llm::provider::{Backend, ProviderKind};
use serde_json::json;
use std::path::PathBuf;

fn reply(text: &str) -> crate::llm::fake::Script {
    let event = json!({"choices":[{"delta":{"content":text},"finish_reason":"stop"}]});
    crate::llm::fake::Script::Sse(format!("data: {event}\n\ndata: [DONE]\n\n"))
}

#[test]
fn switch_applies_to_later_turns_and_leaves_the_config_untouched() {
    let config = Config::default();
    let server = crate::llm::fake::serve(vec![reply("one"), reply("two")]);
    let base_url = format!("{}/v1", server.url);
    let backend = Backend::new(
        ProviderKind::Endpoint {
            base_url: base_url.clone(),
            model: "alpha".into(),
            api_key: None,
        },
        PathBuf::new(),
        5,
    );
    let workspace = tempfile::tempdir().unwrap();
    let version = Version {
        id: 0,
        parent: None,
        kind: "config".into(),
        harness: config.harness.clone(),
        adapter: None,
        status: "active".into(),
    };
    let mut agent =
        Agent::hermetic(&config, backend, &version, workspace.path(), None, None).unwrap();
    agent.turn("first", &mut NullUi).unwrap();

    let selection = ModelSelection {
        provider: "switch-test".into(),
        model: "beta".into(),
        base_url: Some(base_url),
        protocol: Some(ApiProtocol::ChatCompletions),
        ..Default::default()
    };
    agent.switch_model(&selection, None).unwrap();
    agent.turn("second", &mut NullUi).unwrap();

    assert_eq!(agent.effective_config().selection().model, "beta");
    assert_eq!(config.selection(), Config::default().selection());
    drop(agent);
    let requests = server.requests();
    assert_eq!(crate::llm::fake::body(&requests[0])["model"], "alpha");
    assert_eq!(crate::llm::fake::body(&requests[1])["model"], "beta");
}

#[test]
fn a_weights_driver_runs_the_turn_but_keeps_the_previous_model_as_the_edit_target() {
    let config = Config::default();
    let server = crate::llm::fake::serve(vec![reply("driven")]);
    let base_url = format!("{}/v1", server.url);
    let backend = Backend::new(
        ProviderKind::Endpoint {
            base_url: base_url.clone(),
            model: "local-main".into(),
            api_key: None,
        },
        PathBuf::new(),
        5,
    );
    let workspace = tempfile::tempdir().unwrap();
    let version = Version {
        id: 0,
        parent: None,
        kind: "config".into(),
        harness: config.harness.clone(),
        adapter: None,
        status: "active".into(),
    };
    let mut agent =
        Agent::hermetic(&config, backend, &version, workspace.path(), None, None).unwrap();
    let local = ModelSelection {
        provider: "switch-test".into(),
        model: "local-main".into(),
        base_url: Some(base_url.clone()),
        protocol: Some(ApiProtocol::ChatCompletions),
        ..Default::default()
    };
    agent.switch_model(&local, None).unwrap();
    let driver = ModelSelection {
        provider: "switch-test".into(),
        model: "frontier".into(),
        base_url: Some(base_url),
        protocol: Some(ApiProtocol::ChatCompletions),
        ..Default::default()
    };
    let target = workspace.path().join("checkpoint");

    let prior = agent.drive_weights_with(&driver, &target).unwrap();
    assert_eq!(prior.as_ref().unwrap().selection().model, "local-main");
    assert_eq!(agent.effective_config().selection().model, "frontier");
    assert_eq!(
        agent.effective_config().weights.model,
        target.to_string_lossy()
    );
    agent.turn("improve", &mut NullUi).unwrap();
    assert_eq!(
        crate::llm::fake::body(&server.requests()[0])["model"],
        "frontier"
    );

    agent.restore_model_override(prior).unwrap();
    assert_eq!(agent.effective_config().selection().model, "local-main");
    assert!(agent.effective_config().weights.model.is_empty());
    let saved = agent
        .modes
        .switch
        .as_ref()
        .expect("the /switch choice is kept");
    assert_eq!(saved.selection.model, "local-main");
    assert_eq!(config.selection(), Config::default().selection());
}

#[test]
fn parse_target_splits_only_known_effort_levels() {
    assert_eq!(
        parse_target("anthropic/claude:high"),
        Target {
            selector: "anthropic/claude".into(),
            effort: Some(ReasoningEffort::High)
        }
    );
    assert_eq!(
        parse_target("model:v2"),
        Target {
            selector: "model:v2".into(),
            effort: None
        }
    );
}

#[test]
fn picker_ids_for_discovered_local_providers_resolve_without_configuration() {
    let config = Config::default();
    for selector in [
        "lm-studio/google/gemma-4-e4b",
        "ollama/qwen3:8b",
        "muse-inference/glimmer_1_5",
        "muse-inference/muse-glimmer-30B",
        "mlx/mlx-community/Qwen2.5-7B-Instruct-4bit",
    ] {
        let resolved = resolve(&config, selector).unwrap();
        let (provider, model) = selector.split_once('/').unwrap();
        assert_eq!(
            (resolved.provider.as_str(), resolved.model.as_str()),
            (provider, model)
        );
        if let Some(url) = crate::llm::catalog::local_server_endpoint(provider) {
            let switched = config.with_selection(&resolved);
            assert_eq!(switched.endpoint.unwrap().base_url, url);
        }
    }
    assert!(resolve(&config, "nowhere/model").is_err());
}

#[test]
fn a_reasoning_level_needs_no_hand_written_profile_when_the_catalog_declares_levels() {
    let config = Config::default();
    let (provider, bundled) = ["openai", "anthropic", "gemini", "xai", "deepseek"]
        .into_iter()
        .find_map(|provider| {
            crate::llm::catalog::bundled_models(provider)
                .into_iter()
                .find(|model| model.thinking_efforts.len() > 1)
                .map(|model| (provider, model))
        })
        .expect("a bundled model with several reasoning levels");
    let selection = ModelSelection {
        provider: provider.into(),
        model: bundled.id.clone(),
        ..Default::default()
    };
    let effort = *bundled
        .thinking_efforts
        .iter()
        .rfind(|effort| **effort != ReasoningEffort::None)
        .unwrap();
    let next = switched_config(&config, &selection, Some(effort)).unwrap();
    assert_eq!(
        next.active_model_profile().unwrap().reasoning_effort,
        Some(effort)
    );
    // Session-only: the operator's configuration gains no profile.
    assert!(config.model_profiles.is_empty());

    let unknown = ModelSelection {
        provider: "nowhere".into(),
        model: "x".into(),
        ..Default::default()
    };
    let refused = switched_config(&config, &unknown, Some(effort)).unwrap_err();
    assert!(
        refused
            .to_string()
            .contains("reasoning metadata is unavailable")
    );
}

#[test]
fn reset_thinking_restores_the_configured_level_and_keeps_the_model() {
    let mut config = Config::default();
    let server = crate::llm::fake::serve(vec![]);
    let base_url = format!("{}/v1", server.url);
    let selection = ModelSelection {
        provider: "switch-test".into(),
        model: "beta".into(),
        base_url: Some(base_url.clone()),
        protocol: Some(ApiProtocol::ChatCompletions),
        ..Default::default()
    };
    let profile: crate::llm::profiles::ModelProfile = serde_json::from_value(json!({
        "provider":"switch-test","model":"beta","reasoning_effort":"low",
        "capabilities":{"reasoning":"openai-effort","reasoning_efforts":["low","high"]}
    }))
    .unwrap();
    config.model_profiles.insert("beta".into(), profile);
    let backend = Backend::new(
        ProviderKind::Endpoint {
            base_url,
            model: "alpha".into(),
            api_key: None,
        },
        PathBuf::new(),
        5,
    );
    let workspace = tempfile::tempdir().unwrap();
    let version = Version {
        id: 0,
        parent: None,
        kind: "config".into(),
        harness: config.harness.clone(),
        adapter: None,
        status: "active".into(),
    };
    let mut agent =
        Agent::hermetic(&config, backend, &version, workspace.path(), None, None).unwrap();
    agent.switch_model(&selection, None).unwrap();
    agent
        .switch_model(&selection, Some(ReasoningEffort::High))
        .unwrap();
    let effort = |agent: &Agent| {
        agent
            .effective_config()
            .active_model_profile()
            .unwrap()
            .reasoning_effort
    };
    assert_eq!(effort(&agent), Some(ReasoningEffort::High));

    agent.reset_thinking().unwrap();
    assert_eq!(agent.effective_config().selection().model, "beta");
    assert_eq!(effort(&agent), Some(ReasoningEffort::Low));
    assert_eq!(agent.modes.switch.as_ref().unwrap().effort, None);
}

#[cfg(unix)]
#[test]
fn managed_switch_rolls_back_preparation_and_journal_failures() {
    use crate::config::paths::Layout;
    use crate::platform::procinfo::ProcId;
    use crate::storage::session::{Session, SessionMeta};
    use std::{fs, os::unix::fs::PermissionsExt};

    // Pin a fake native runtime in a test subprocess rather than modifying global env.
    let root = if let Some(root) = std::env::var_os("DIAL_TEST_MANAGED_SWITCH_ROOT") {
        PathBuf::from(root)
    } else {
        let root = tempfile::tempdir().unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "agent::modes::switch::tests::managed_switch_rolls_back_preparation_and_journal_failures",
                "--nocapture",
            ])
            .env("DIAL_TEST_MANAGED_SWITCH_ROOT", root.path())
            .env("DIAL_MISTRALRS_SERVER", root.path().join("launch-server"))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    };
    let layout = Layout {
        project_root: root.clone(),
        project_dir: root.join(".dial"),
        user_dir: root.join("user"),
        state_dir: root.join("state"),
    };
    let model = |name| {
        let dir = root.join(name);
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("config.json"), "{}").unwrap();
        fs::write(dir.join("model.safetensors"), "fixture weights").unwrap();
        ModelSelection {
            provider: "mlx".into(),
            model: dir.to_string_lossy().into_owned(),
            ..Default::default()
        }
    };
    let old = model("old");
    let new = model("new");
    let failing = model("fail");
    let python = crate::llm::server::fixtures::fake_python(&root);
    let launcher = root.join("launch-server");
    fs::write(
        &launcher,
        r#"#!/usr/bin/env python3
import json, os, sys
root = os.path.dirname(__file__)
args = sys.argv[1:]
model = args[args.index('-m') + 1]
port = args[args.index('--port') + 1]
if os.path.basename(model) != 'old':
    with open(os.path.join(root, 'old', 'info.json')) as f:
        pid = json.load(f)['pid']
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        pass
    else:
        sys.exit('old server still running at replacement launch')
if os.path.basename(model) == 'fail':
    sys.exit('injected local preparation failure')
os.execv(os.path.join(root, 'fake-python'), ['fake-python', '--model=' + model, '--host=127.0.0.1', '--port=' + port])
"#,
    )
    .unwrap();
    fs::set_permissions(&launcher, fs::Permissions::from_mode(0o700)).unwrap();
    let mut config = Config {
        worker_timeout_secs: 10,
        python,
        project_root: layout.project_root.clone(),
        user_dir: layout.user_dir.clone(),
        state_dir: layout.state_dir.clone(),
        ..Config::default()
    };
    for (name, selection) in [("old", &old), ("new", &new), ("fail", &failing)] {
        config.local_model_engines.insert(
            crate::llm::local_runtime::LocalEngine::model_key(&selection.model),
            crate::llm::local_runtime::LocalEngine::MistralRs,
        );
        config.model_profiles.insert(
            name.into(),
            serde_json::from_value(json!({
                "provider": "mlx", "model": selection.model, "reasoning_effort": "low",
                "capabilities": {"reasoning": "openai-effort", "reasoning_efforts": ["low", "high"]}
            }))
            .unwrap(),
        );
    }
    let config = config.with_selection(&old);
    let version = Version {
        id: 0,
        parent: None,
        kind: "config".into(),
        harness: config.harness.clone(),
        adapter: None,
        status: "active".into(),
    };
    let mut agent = Agent::hermetic(
        &config,
        crate::agent::make_backend(&config).unwrap(),
        &version,
        &root,
        None,
        None,
    )
    .unwrap();
    let session = Session::create(
        &layout,
        SessionMeta {
            model: old.model.clone(),
        },
    )
    .unwrap();
    let journal = session.path().unwrap().to_owned();
    agent.session = session;
    let info = |model: &ModelSelection| -> serde_json::Value {
        serde_json::from_slice(&fs::read(PathBuf::from(&model.model).join("info.json")).unwrap())
            .unwrap()
    };
    let process = |model: &ModelSelection| info(model)["pid"].as_i64().unwrap() as i32;
    let assert_prior = |agent: &Agent, control: &serde_json::Value| {
        assert_eq!(agent.effective_config().model, old.model);
        assert_eq!(
            agent
                .effective_config()
                .active_model_profile()
                .unwrap()
                .reasoning_effort,
            Some(ReasoningEffort::Low)
        );
        assert_eq!(&agent.session.control_state(), control);
    };

    agent
        .switch_model_with_preparation(&old, Some(ReasoningEffort::Low), false, true, None)
        .unwrap();
    let first = ProcId::of(process(&old)).unwrap();
    let control = agent.session.control_state();
    // Reselecting a warmed route must neither start another process nor run a second probe.
    agent
        .switch_model_with_preparation(&old, None, false, true, None)
        .unwrap();
    assert_eq!(process(&old), first.pid);
    assert_eq!(info(&old)["requests"].as_array().unwrap().len(), 1);
    assert!(agent.session.messages().is_empty());

    // Cancellation also applies on the resident fast path and before evicting a live model.
    agent.interrupt.store(true, Ordering::SeqCst);
    for (target, effort) in [(&old, None), (&new, Some(ReasoningEffort::High))] {
        let error = agent
            .switch_model_with_preparation(target, effort, false, true, None)
            .unwrap_err();
        assert!(error.is::<crate::llm::Interrupted>(), "{error:#}");
        assert_prior(&agent, &control);
        assert!(agent.local_model_resident() && first.alive());
    }
    agent.interrupt.store(false, Ordering::SeqCst);

    let external = ModelSelection {
        provider: "ollama".into(),
        model: "local-test".into(),
        base_url: Some("http://127.0.0.1:11434/v1".into()),
        protocol: Some(ApiProtocol::ChatCompletions),
        ..Default::default()
    };
    agent
        .switch_model_with_preparation(&external, None, false, true, None)
        .unwrap_err();
    assert_prior(&agent, &control);
    assert!(agent.local_model_resident() && first.alive());

    let error = agent
        .switch_model_with_preparation(&failing, Some(ReasoningEffort::High), false, true, None)
        .unwrap_err();
    assert!(
        format!("{error:#}").contains("injected local preparation failure"),
        "{error:#}"
    );
    assert_prior(&agent, &control);
    assert!(!first.alive());
    assert!(!agent.local_model_resident());
    agent.turn("retry the previous model", &mut NullUi).unwrap();
    let restarted = ProcId::of(process(&old)).unwrap();
    assert_ne!(first, restarted);
    assert!(agent.local_model_resident());

    // Use a read-only snapshot of our own journal to make the real append fail, even as root.
    agent.session = Session::read(&journal).unwrap();
    let control = agent.session.control_state();
    let error = agent
        .switch_model_with_preparation(&old, Some(ReasoningEffort::High), false, true, None)
        .unwrap_err();
    assert!(
        format!("{error:#}").contains("read-only session snapshot"),
        "{error:#}"
    );
    assert_prior(&agent, &control);
    assert!(agent.local_model_resident() && restarted.alive());
    assert_eq!(process(&old), restarted.pid);

    let error = agent
        .switch_model_with_preparation(&new, Some(ReasoningEffort::High), false, true, None)
        .unwrap_err();
    assert!(
        format!("{error:#}").contains("read-only session snapshot"),
        "{error:#}"
    );
    assert_prior(&agent, &control);
    assert!(!restarted.alive());
    assert!(!crate::platform::process::alive(process(&new) as u32));
    assert!(!agent.local_model_resident());
    agent.session = Session::open(&journal).unwrap();
    agent
        .turn("retry after reopening the journal", &mut NullUi)
        .unwrap();
    assert_ne!(process(&old), restarted.pid);
    assert!(agent.local_model_resident());
}

#[test]
fn switching_between_local_and_hosted_updates_lean_profile_and_offered_tools() {
    crate::agent::run::tool_exposure::default_offer_tests::with_default_agent(
        "[assistance]\nlean_local=true",
        |agent| {
            assert!(agent.lean_local());
            assert!(agent.local_profile_active());
            assert!(agent.local_tier().is_some());
            assert!(
                !agent.offered().iter().any(|name| name == "ask"),
                "lean local route omits ask"
            );

            let hosted = ModelSelection {
                provider: crate::llm::agy::PROVIDER.into(),
                model: "gemini-4-neon".into(),
                ..Default::default()
            };
            agent.switch_model(&hosted, None).unwrap();
            assert!(
                !agent.lean_local(),
                "hosted switch must leave the lean local profile"
            );
            assert!(!agent.local_profile_active());
            assert!(agent.local_tier().is_none());
            assert!(
                agent.offered().iter().any(|name| name == "ask"),
                "hosted switch must restore ask in offered tools"
            );

            let local = ModelSelection {
                provider: "ollama".into(),
                model: "local-test".into(),
                base_url: Some("http://127.0.0.1:11434/v1".into()),
                protocol: Some(ApiProtocol::ChatCompletions),
                ..Default::default()
            };
            agent.switch_model(&local, None).unwrap();
            assert!(agent.lean_local());
            assert!(agent.local_profile_active());
            assert!(agent.local_tier().is_some());
            assert!(!agent.offered().iter().any(|name| name == "ask"));
        },
    );
}
