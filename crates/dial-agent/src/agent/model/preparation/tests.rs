use super::*;
use crate::llm::provider::ProviderKind;

fn agent<'a>(config: &'a Config, root: &Path) -> Agent<'a> {
    let version = Version {
        id: 0,
        parent: None,
        kind: "config".into(),
        harness: config.harness.clone(),
        adapter: None,
        status: "active".into(),
    };
    let backend = Backend::new(
        ProviderKind::Endpoint {
            base_url: "http://127.0.0.1:9/v1".into(),
            model: "fixture".into(),
            api_key: None,
        },
        Default::default(),
        1,
    );
    let mut agent = Agent::hermetic(config, backend, &version, root, None, None).unwrap();
    agent.hermetic = false;
    agent.session_lifecycle = true;
    agent.set_approval(config.approval);
    agent
}

#[test]
fn preparation_is_inert_by_default_and_yields_to_foreground_or_sealed_runs() {
    let root = tempfile::tempdir().unwrap();
    let config = Config::default();
    let a = agent(&config, root.path());
    assert_eq!(a.preparation_action(false), None);
    drop(a);
    let mut config = config;
    config.preparation.local_prefix = true;
    config.preparation.cargo_check = true;
    let mut a = agent(&config, root.path());
    assert_eq!(a.preparation_action(false), Some(Action::LocalPrefix));
    assert_eq!(a.preparation_action(true), None);
    for gate in ["hermetic", "plan", "lifecycle", "interrupt"] {
        a.hermetic = gate == "hermetic";
        a.plan_mode = gate == "plan";
        a.session_lifecycle = gate != "lifecycle";
        a.interrupt.store(gate == "interrupt", Ordering::SeqCst);
        assert_eq!(a.preparation_action(false), None, "{gate}");
    }
}

#[test]
fn failed_startup_work_is_consumed_once_and_does_not_create_a_turn() {
    let root = tempfile::tempdir().unwrap();
    let mut config = Config::default();
    config.preparation.cargo_check = true;
    let mut a = agent(&config, root.path());
    assert!(a.prepare_session_idle(&mut NullUi).unwrap());
    assert!(!a.prepare_session_idle(&mut NullUi).unwrap());
    assert_eq!(a.session.message_count(), 0);
    assert!(a.backend.is_some());
    assert!(!a.interrupt.load(Ordering::SeqCst));
    assert!(!a.compaction_runtime.has_live_worker());
}

#[test]
fn prefix_uses_session_context_without_history_and_config_change_invalidates_attempts() {
    let root = tempfile::tempdir().unwrap();
    let mut config = Config::default();
    config.preparation.local_prefix = true;
    let mut a = agent(&config, root.path());
    a.system_messages = vec![json!({"role":"system","content":"session prefix"})];
    a.agents_messages = vec![json!({"role":"system","content":"project context"})];
    let request = a.startup_prefix_request().unwrap();
    assert_eq!(request.max_tokens, 1);
    assert_eq!(request.messages.len(), 3);
    assert_eq!(request.messages[0]["content"], "session prefix");
    assert_eq!(request.messages[1]["content"], "project context");
    a.preparation.identity = a.preparation_identity();
    a.preparation.attempted.insert(Action::LocalPrefix.key());
    assert_eq!(a.preparation_action(false), None);
    a.preparation.identity = "old model/root/session".into();
    assert_eq!(a.preparation_action(false), Some(Action::LocalPrefix));
    assert_eq!(a.session.message_count(), 0);
}

#[test]
fn local_warming_discards_reply_and_preserves_backend_without_a_conversation_turn() {
    let root = tempfile::tempdir().unwrap();
    let config = Config::default();
    let event = json!({"choices":[{"delta":{"content":"discard me"},"finish_reason":"stop"}]});
    let server = llm::fake::serve(vec![llm::fake::Script::Sse(format!(
        "data: {event}\n\ndata: [DONE]\n\n"
    ))]);
    let mut a = agent(&config, root.path());
    // Exercise the ordinary startup path, not the sealed eval contract.
    a.backend = Some(Backend::new(
        ProviderKind::Endpoint {
            base_url: format!("{}/v1", server.url),
            model: "fixture".into(),
            api_key: None,
        },
        Default::default(),
        5,
    ));
    let interrupt = Arc::new(AtomicBool::new(false));
    a.prepare_local_prefix(&mut NullUi, &interrupt).unwrap();
    assert!(a.backend.is_some());
    assert_eq!(a.session.message_count(), 0);
    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    let payload = llm::fake::body(&requests[0]);
    assert_eq!(payload["max_tokens"], 1);
    assert!(!payload["messages"].to_string().contains("discard me"));
    let tools = payload["tools"]
        .as_array()
        .expect("the warm request carries tools");
    assert!(
        tools
            .iter()
            .any(|tool| tool["function"]["name"] == "search")
    );
    assert!(tools.iter().any(|tool| tool["function"]["name"] == "read"));
    assert!(
        !tools
            .iter()
            .any(|tool| matches!(tool["function"]["name"].as_str(), Some("glob" | "grep")))
    );
}

#[test]
fn configured_cargo_preparation_keeps_ordinary_shell_approval() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(
        root.path().join("Cargo.toml"),
        "[package]\nname='fixture'\nversion='0.1.0'\n",
    )
    .unwrap();
    let mut config = Config::default();
    config.approval = crate::config::types::Approval::Ask;
    let mut a = agent(&config, root.path());
    struct Deny(usize);
    impl Ui for Deny {
        fn approve(&mut self, _: &str, _: &str) -> Decision {
            self.0 += 1;
            Decision::Deny
        }
    }
    let mut deny = Deny(0);
    let error = a
        .prepare_startup_tool(&Action::Cargo, 1, &mut deny)
        .expect_err("denied Cargo preparation must not start");
    assert_eq!(
        deny.0, 1,
        "request stopped before the approval surface: {error:#}"
    );
    assert!(!root.path().join("target").exists());
    assert!(a.backend.is_some());
    assert_eq!(a.session.message_count(), 0);
}

#[cfg(unix)]
#[test]
fn preload_requires_installed_managed_weights_and_never_sends_project_context() {
    use std::os::unix::fs::PermissionsExt;

    // The automatic engine differs by platform. Pin one every Unix host supports, in a test
    // subprocess rather than by modifying global env.
    let Some(root) = std::env::var_os("DIAL_TEST_PRELOAD_ROOT").map(std::path::PathBuf::from)
    else {
        let root = tempfile::tempdir().unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "agent::model::preparation::tests::preload_requires_installed_managed_weights_and_never_sends_project_context",
                "--nocapture",
            ])
            .env("DIAL_TEST_PRELOAD_ROOT", root.path())
            .env("DIAL_MISTRALRS_SERVER", root.path().join("launch-server"))
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    };
    let launcher = root.join("launch-server");
    std::fs::write(
        &launcher,
        r#"#!/usr/bin/env python3
import os, sys
args = sys.argv[1:]
model = args[args.index('-m') + 1]
port = args[args.index('--port') + 1]
python = os.path.join(os.path.dirname(__file__), 'fake-python')
os.execv(python, ['fake-python', '--model=' + model, '--host=127.0.0.1', '--port=' + port])
"#,
    )
    .unwrap();
    std::fs::set_permissions(&launcher, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut config = Config::default();
    config.preparation.local_preload = true;
    let mut a = agent(&config, &root);
    assert!(!a.preparation_local_pending(false), "not for endpoints");
    let model = root.join("model");
    std::fs::create_dir(&model).unwrap();
    a.backend = Some(
        Backend::new(
            ProviderKind::Local {
                model_dir: model.to_string_lossy().into_owned(),
            },
            llm::server::fixtures::fake_python(&root),
            5,
        )
        .with_local_engine(llm::local_runtime::LocalEngine::MistralRs),
    );
    assert!(!a.preparation_local_pending(false), "no weights");
    std::fs::write(model.join("config.json"), "{}").unwrap();
    std::fs::write(model.join("model.safetensors"), "fixture weights").unwrap();
    a.agents_messages = vec![json!({"role":"system","content":"private project context"})];
    assert!(a.preparation_local_pending(false));
    assert!(!a.preparation_local_pending(true));
    a.prepare_local_idle(&mut NullUi).unwrap();
    assert!(a.local_model_resident());
    assert!(!a.expire_idle_local_models());
    assert!(!a.preparation_local_pending(false));
    assert_eq!(a.session.message_count(), 0);
    let info: Value =
        serde_json::from_slice(&std::fs::read(model.join("info.json")).unwrap()).unwrap();
    assert_eq!(info["requests"].as_array().unwrap().len(), 1);
    assert!(
        !info["requests"]
            .to_string()
            .contains("private project context")
    );
    // A role can still own compute even when the main backend has no resident server.
    let main = a.backend.take().unwrap();
    a.role_backends.insert("memory".into(), main);
    assert!(!a.local_model_resident());
    assert!(a.any_local_model_resident());
    assert!(a.release_idle_local_models(Duration::ZERO));
    assert!(!a.any_local_model_resident());
    a.backend = a.role_backends.remove("memory");
    assert!(
        !a.preparation_local_pending(false),
        "expiry must not trigger another preload"
    );
}
