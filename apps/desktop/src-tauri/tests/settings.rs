use dial_client::Launch;
use dial_desktop::{
    engine::{Command, Engine, RpcFailure, SettingScope, SettingsWrite, Update},
    model::Model,
};
use serde_json::{Value, json};
use std::{
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

/// The release job sets this only for the signed, fetched sidecar. Other runs can exercise
/// the compatibility fallback against older/custom engines without applying release rules.
fn check_bundled_engine(ready: &dial_client::Ready, version: &str) {
    let actual = ready
        .engine_version
        .as_deref()
        .unwrap_or_default()
        .split_whitespace()
        .next();
    assert_eq!(
        actual,
        Some(version.trim().trim_start_matches('v')),
        "wrong bundled engine build"
    );
    assert_eq!(
        ready.common_version(),
        Some(2),
        "managed engine must support the Desktop protocol"
    );
    for method in [
        "resume",
        "state",
        "apply_settings",
        "set_settings",
        "set_model_selection",
    ] {
        assert!(
            ready.methods.iter().any(|candidate| candidate == method),
            "bundled engine does not advertise {method}"
        );
    }
    assert_eq!(
        ready.raw["features"]["prepare_local_model"], true,
        "bundled engine cannot prepare a managed local model"
    );
}
const WAIT: Duration = Duration::from_secs(15);

/// Exercise Desktop's native worker against an actual engine binary with isolated settings.
#[test]
#[ignore = "set DIAL_TEST_ENGINE to the engine binary under test"]
fn settings_writes_follow_the_connected_engines_capabilities() {
    let program = std::env::var_os("DIAL_TEST_ENGINE").expect("DIAL_TEST_ENGINE");
    let project = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let launch = Launch::new(program)
        .current_dir(project.path())
        .env("DIAL_HOME", home.path())
        .env("DIAL_SUBSCRIPTION_AUTH_HOME", home.path())
        .env("DIAL_NO_BROWSER", "1")
        .args(["--endpoint", "http://127.0.0.1:1/v1", "--model", "scripted"]);
    let (wake, updates) = mpsc::channel();
    let mut engine = Engine::spawn(
        launch,
        Arc::new(move || {
            let _ = wake.send(());
        }),
    );
    let deadline = Instant::now() + WAIT;
    let ready = loop {
        updates
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap();
        if let Some(update) = engine.drain().into_iter().next() {
            let Update::Connected(ready) = update else {
                panic!("{update:?}")
            };
            break ready;
        }
    };
    if let Ok(version) = std::env::var("DIAL_TEST_BUNDLED_VERSION") {
        check_bundled_engine(&ready, &version);
    }
    let expected =
        std::env::var("DIAL_TEST_LINKED").expect("DIAL_TEST_LINKED is supported or unsupported");
    assert_eq!(
        ready.methods.iter().any(|method| method == "set_settings"),
        expected == "supported"
    );

    let write = |key: &str, value: Value, linked: Value, scope| {
        engine
            .write_settings(
                SettingsWrite::Set {
                    key: key.into(),
                    value,
                    linked: linked.as_object().unwrap().clone(),
                },
                scope,
            )
            .unwrap()
            .recv_timeout(WAIT)
            .unwrap()
    };
    let get = |key| {
        engine
            .rpc("get_settings", json!({"key":key}))
            .unwrap()
            .recv_timeout(WAIT)
            .unwrap()
            .unwrap()
    };
    assert_eq!(
        write(
            "context_window",
            json!(8192),
            json!({}),
            SettingScope::Global
        )
        .unwrap()["saved"],
        true
    );
    assert_eq!(get("context_window")["scope"], "global");
    let before_steps = get("harness.max_steps");
    let batch = write(
        "context_window",
        json!(4096),
        json!({"harness.max_steps":7}),
        SettingScope::Project,
    );
    if expected == "supported" {
        assert_eq!(batch.unwrap()["saved"], true);
        assert_eq!(get("harness.max_steps")["value"], 7);
        let context = get("context_window");
        assert_eq!(context["value"], 4096);
        assert_eq!(context["scope"], "project");
        let malformed = write(
            "context_window",
            json!(2048),
            json!({"harness.max_steps":null}),
            SettingScope::Project,
        );
        assert!(
            matches!(malformed, Err(RpcFailure::Coded { ref code, .. }) if code == "invalid_params"),
            "{malformed:?}"
        );
        let invalid = write(
            "context_window",
            json!("invalid"),
            json!({"harness.max_steps":9}),
            SettingScope::Project,
        );
        assert!(
            invalid
                .unwrap_err()
                .to_string()
                .contains("context_window does not accept that value")
        );
        assert_eq!(get("context_window"), context);
        assert_eq!(get("harness.max_steps")["value"], 7);
    } else {
        assert!(
            batch
                .unwrap_err()
                .to_string()
                .contains("cannot save linked settings together")
        );
        assert_eq!(get("context_window")["value"], 8192);
        assert_eq!(get("harness.max_steps"), before_steps);
    }
    let reset = || {
        engine
            .write_settings(
                SettingsWrite::Reset {
                    key: "context_window".into(),
                },
                SettingScope::Project,
            )
            .unwrap()
            .recv_timeout(WAIT)
            .unwrap()
            .unwrap()
    };
    assert_eq!(reset()["removed"], expected == "supported");
    assert_eq!(get("context_window")["value"], 8192);
    assert_eq!(reset()["removed"], false);

    if expected == "supported" {
        let global = SettingScope::Global;
        let local = SettingScope::Project;
        let set = |id, value, scope| {
            assert_eq!(write(id, value, json!({}), scope).unwrap()["saved"], true)
        };
        set(
            "providers.everywhere",
            json!({"base_url":"https://global.example/v1"}),
            global,
        );
        set(
            "providers.local",
            json!({"base_url":"https://local.example/v1"}),
            local,
        );
        set(
            "providers.mixed",
            json!({"base_url":"https://mixed.example/v1", "label":"Global", "api_key_env":"FIXTURE_KEY"}),
            global,
        );
        set(
            "providers.mixed",
            json!({"label":"Project", "allow_insecure":true}),
            local,
        );

        let _ = engine.drain();
        let mut model = Model::starting();
        engine
            .submit(Command::SettingsSchema)
            .unwrap()
            .recv_timeout(WAIT)
            .unwrap()
            .unwrap();
        let revision = engine
            .submit(Command::GetSettings)
            .unwrap()
            .recv_timeout(WAIT)
            .unwrap()
            .unwrap();
        let deadline = Instant::now() + WAIT;
        let row = loop {
            for update in engine.drain() {
                model.apply(update);
            }
            if let Some(page) = model
                .settings_view
                .as_ref()
                .filter(|page| revision == page.saved_revision)
            {
                break page
                    .settings
                    .iter()
                    .find(|row| row.key == "providers")
                    .unwrap();
            }
            updates
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap();
        };
        assert_eq!(row.member_sources["everywhere"], "global");
        assert_eq!(row.member_sources["local"], "project");
        assert_eq!(row.member_sources["mixed"], "project");
        assert_eq!(row.leaf_sources["mixed.base_url"], "global");
        assert_eq!(row.leaf_sources["mixed.api_key_env"], "global");
        assert_eq!(row.leaf_sources["mixed.label"], "project");
        assert_eq!(row.value["mixed"]["label"], "Project");

        set(
            "providers.mixed",
            json!({"label":"Edited", "allow_insecure":false}),
            local,
        );
        let state_dir = std::fs::read_dir(home.path().join("projects"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let project_config = std::fs::read_to_string(state_dir.join("config.toml")).unwrap();
        let edited = project_config
            .split("[providers.mixed]")
            .nth(1)
            .unwrap()
            .split('[')
            .next()
            .unwrap();
        assert!(edited.contains("Edited") && edited.contains("allow_insecure = false"));
        assert!(
            !edited.contains("base_url")
                && !edited.contains("api_key_env")
                && !edited.contains("<redacted>")
        );
        let remove = || {
            engine
                .write_settings(
                    SettingsWrite::Reset {
                        key: "providers.mixed".into(),
                    },
                    local,
                )
                .unwrap()
                .recv_timeout(WAIT)
                .unwrap()
                .unwrap()
        };
        assert_eq!(remove()["removed"], true);
        assert_eq!(remove()["removed"], false);
        assert_eq!(get("providers.mixed.label")["value"], "Global");
        assert_eq!(get("providers.mixed.label")["scope"], "global");
        assert_eq!(get("providers.mixed.api_key_env")["value"], "FIXTURE_KEY");
    }
    engine.shutdown();
}

#[test]
fn bundled_contract_rejects_a_wrong_version_or_missing_capability() {
    let mut ready = dial_client::Ready {
        session_id: "fixture".into(),
        model: "scripted".into(),
        engine_version: Some("1.2.3 (1234; dirty=false)".into()),
        supported_protocol_versions: vec![1, 2],
        methods: [
            "resume",
            "state",
            "apply_settings",
            "set_settings",
            "set_model_selection",
        ]
        .map(str::to_owned)
        .to_vec(),
        capabilities: vec![],
        raw: json!({"features":{"prepare_local_model":true}}),
    };
    check_bundled_engine(&ready, "v1.2.3");
    assert!(std::panic::catch_unwind(|| check_bundled_engine(&ready, "v1.2.4")).is_err());
    ready.methods.pop();
    assert!(std::panic::catch_unwind(|| check_bundled_engine(&ready, "v1.2.3")).is_err());
}
