use super::*;
use crate::config::types::HookConfig;

fn code_of(error: anyhow::Error) -> ErrorCode {
    error
        .downcast_ref::<super::super::RequestError>()
        .map_or(ErrorCode::Failed, |refused| refused.code)
}

fn layout() -> (tempfile::TempDir, tempfile::TempDir, Layout) {
    let project = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let layout = Layout::with_user_dir(project.path(), home.path().to_path_buf()).unwrap();
    (project, home, layout)
}

#[test]
fn hearing_status_reports_role_endpoint_without_exposing_its_url() {
    use crate::llm::model_config::{LISTEN, ModelSelection};
    let mut config = Config::default();
    assert_eq!(hearing_role(&config), None);
    for (url, local) in [
        ("http://127.0.0.1:8080", true),
        ("https://example.org", false),
    ] {
        let mut selection = ModelSelection::new("gemini", "listener");
        selection.base_url = Some(url.into());
        config.model_roles.insert(LISTEN.into(), selection);
        assert_eq!(
            hearing_role(&config),
            Some(json!({"model": "listener", "local": local}))
        );
    }
}

fn hook(event: &str, fail_closed: Option<bool>) -> HookConfig {
    HookConfig {
        event: event.into(),
        matcher: None,
        command: vec!["true".into()],
        timeout_secs: 30,
        fail_closed,
    }
}

#[test]
fn runtime_progress_forwards_counters_but_not_commands_or_private_locations() {
    for counter in [
        "Downloading: 12.0 MiB",
        "Downloading: 50% (1.0 MiB of 2.0 MiB)",
    ] {
        assert_eq!(runtime_phase(counter), Some(counter));
    }
    assert_eq!(
        runtime_phase("downloading https://private"),
        Some("Downloading")
    );
    assert_eq!(
        runtime_phase("Downloading: 1% (secret)"),
        Some("Downloading")
    );
    assert_eq!(
        runtime_phase("Downloading: 101% (5 B of 10 B)"),
        Some("Downloading")
    );
    assert_eq!(runtime_phase("$ brew upgrade private"), Some("Installing"));
    assert_eq!(runtime_phase("private output"), None);
}

#[test]
fn runtime_update_refusals_are_coded_and_keep_their_message() {
    let (_home, _project, layout) = layout();
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let mut cfg = Config::default();
    cfg.sandbox.allow_network = false;
    assert_eq!(
        code_of(
            runtime_update(
                &layout,
                &cfg,
                &json!({"action":"check"}),
                &cancel,
                &mut |_| {}
            )
            .unwrap_err()
        ),
        ErrorCode::Refused
    );
    cfg.sandbox.allow_network = true;
    cfg.sandbox.mode = crate::config::types::SandboxMode::Off;
    for (params, code, message) in [
        (
            json!({"action":"apply", "id":"mlx-runtime", "receipt":"stale", "progress_id":0}),
            ErrorCode::InvalidParams,
            "Invalid runtime progress id",
        ),
        // No receipt at all is a malformed confirmation.
        (
            json!({"action":"apply", "id":"mlx-runtime"}),
            ErrorCode::InvalidParams,
            "Confirm a reviewed update first",
        ),
        // A receipt with no review behind it (never reviewed, consumed or revoked): review again.
        (
            json!({"action":"apply", "id":"mlx-runtime", "receipt":"stale"}),
            ErrorCode::Conflict,
            "review /setup update mlx-runtime first, then explicitly confirm with yes",
        ),
        (
            json!({"action":"review", "id":"no-such-runtime"}),
            ErrorCode::NotFound,
            "unknown external tool recipe",
        ),
        (
            json!({"action":"apply", "id":"no-such-runtime", "receipt":"stale"}),
            ErrorCode::NotFound,
            "unknown external tool recipe",
        ),
    ] {
        let error = runtime_update(&layout, &cfg, &params, &cancel, &mut |_| {}).unwrap_err();
        assert_eq!(error.to_string(), message, "{params}");
        assert_eq!(code_of(error), code, "{params}");
    }
}

#[test]
fn runtime_refusals_map_to_review_again_and_other_failures_stay_uncoded() {
    use crate::setup::deps::updates::Refusal;
    for (refusal, code) in [
        (Refusal::UnknownTool, ErrorCode::NotFound),
        (Refusal::NotReviewed("bun".into()), ErrorCode::Conflict),
        (Refusal::StaleReceipt, ErrorCode::Conflict),
        (Refusal::PlanChanged("bun".into()), ErrorCode::Conflict),
    ] {
        let text = refusal.to_string();
        let error = runtime_refusal(refusal.into());
        assert_eq!(error.to_string(), text);
        assert_eq!(code_of(error), code, "{text}");
    }
    // A failure of the update itself is not a refusal: it keeps the default `failed`.
    let failed = runtime_refusal(anyhow::anyhow!("query failed (1): registry unavailable"));
    assert!(
        failed
            .downcast_ref::<super::super::RequestError>()
            .is_none()
    );
}

#[test]
fn runtime_check_status_values_are_the_stable_wire_strings() {
    use crate::setup::deps::updates::Status;
    // Clients (the desktop Runtime updates page) match these exact strings.
    for (status, wire) in [
        (Status::Current, "Current"),
        (Status::Available, "Available"),
        (Status::Manual, "Manual"),
        (Status::Failed, "Failed"),
    ] {
        assert_eq!(runtime_status(status), wire);
    }
}

#[test]
fn runtime_check_observes_the_connection_cancel_token_before_probing() {
    let (_home, _project, layout) = layout();
    let mut cfg = Config::default();
    cfg.sandbox.allow_network = true;
    cfg.sandbox.mode = crate::config::types::SandboxMode::Off;
    let cancel = std::sync::atomic::AtomicBool::new(true);
    let error = runtime_update(
        &layout,
        &cfg,
        &json!({"action":"check"}),
        &cancel,
        &mut |_| {},
    )
    .unwrap_err();
    assert!(error.to_string().contains("cancelled"), "{error:#}");
}

#[test]
fn hooks_report_their_effective_failure_mode_and_the_usable_events() {
    let config = Config {
        hooks: vec![
            hook("pre_tool_use", None),
            hook("tool_call", None),
            hook("stop", None),
            hook("stop", Some(true)),
        ],
        ..Default::default()
    };
    let listed = hooks(&config).unwrap();
    let modes: Vec<bool> = listed["hooks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["fails_closed"].as_bool().unwrap())
        .collect();
    // `tool_call` is an alias of `pre_tool_use`, so it fails closed by default too.
    assert_eq!(modes, [true, true, false, true]);
    assert_eq!(listed["hooks"][0]["event"], "pre_tool_use");
    assert!(listed["hooks"][0].get("fail_closed").is_none());
    let events = listed["events"].as_array().unwrap();
    assert_eq!(events.len(), crate::config::hooks::EVENTS.len());
}

#[test]
fn configured_ssh_hosts_are_marked_as_dial_entries() {
    let mut config = Config::default();
    config.ssh_hosts.insert(
        "zz-dial-test-box".into(),
        crate::config::types::SshHostConfig {
            host: "10.0.0.9".into(),
            user: Some("ops".into()),
            port: Some(2222),
            key: None,
        },
    );
    let listed = ssh_hosts(&config).unwrap();
    let row = listed["hosts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["name"] == "zz-dial-test-box")
        .unwrap()
        .clone();
    assert_eq!(row["host"], "10.0.0.9");
    assert_eq!(row["user"], "ops");
    assert_eq!(row["port"], 2222);
    assert_eq!(row["origin"], "dial");
    assert!(row["source"].is_null());
}

#[test]
fn worktrees_mark_the_primary_checkout_this_engine_runs_in() {
    let (project, home, _layout) = layout();
    let git = |args: &[&str]| {
        let status = std::process::Command::new("git")
            .args(args)
            .current_dir(project.path())
            .env("GIT_CONFIG_GLOBAL", home.path().join("gitconfig"))
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    };
    git(&["init", "-q", "-b", "main"]);
    git(&[
        "-c",
        "user.name=t",
        "-c",
        "user.email=t@t",
        "commit",
        "-q",
        "--allow-empty",
        "-m",
        "first",
    ]);
    let listed = worktrees(project.path()).unwrap();
    assert_eq!(listed["repository"], true);
    let rows = listed["worktrees"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["branch"], "main");
    assert_eq!(rows[0]["primary"], true);
    assert_eq!(rows[0]["current"], true);
}

#[test]
fn worktrees_are_created_beside_the_repository_and_removed_only_when_clean() {
    let holder = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let root = holder.path().canonicalize().unwrap().join("site");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("a.txt"), "one\n").unwrap();
    git::initialize_private_snapshot(&root).unwrap();
    // Global conversion drivers (Git LFS) would otherwise refuse every guarded checkout.
    let cancel = std::sync::atomic::AtomicBool::new(false);
    for [_, setting] in git::filters_off_args(&root, &cancel)
        .unwrap()
        .as_chunks::<2>()
        .0
    {
        let (key, value) = setting.split_once('=').unwrap();
        git::run_checked(&root, &["config", "--local", key, value], true).unwrap();
    }
    std::fs::write(root.join("a.txt"), "edited\n").unwrap();
    let layout = Layout::with_user_dir(&root, home.path().to_path_buf()).unwrap();
    let refused =
        |result: Result<Value>| assert_eq!(code_of(result.unwrap_err()), ErrorCode::Refused);

    refused(create_worktree(
        &layout,
        &json!({"branch": "x", "confirm": false}),
    ));
    refused(create_worktree(
        &layout,
        &json!({"branch": "bad..name", "confirm": true}),
    ));
    let made = create_worktree(&layout, &json!({"branch": "fix/one", "confirm": true})).unwrap();
    let path = root.with_file_name("site-fix-one");
    assert_eq!(made["path"], json!(path));
    assert_eq!(made["carried_changes"], false);
    assert_eq!(
        std::fs::read_to_string(path.join("a.txt")).unwrap(),
        "one\n"
    );
    refused(create_worktree(
        &layout,
        &json!({"branch": "fix/one", "confirm": true}),
    ));
    let carried = create_worktree(
        &layout,
        &json!({"branch": "two", "carry_changes": true, "confirm": true}),
    )
    .unwrap();
    assert_eq!(carried["carried_changes"], true);
    let edited = root.with_file_name("site-two");
    assert_eq!(
        std::fs::read_to_string(edited.join("a.txt")).unwrap(),
        "edited\n"
    );

    let remove = |path: &Path| json!({"path": path, "confirm": true});
    refused(remove_worktree(&layout, &[], &remove(&root)));
    refused(remove_worktree(&layout, &[], &remove(&edited)));
    refused(remove_worktree(
        &layout,
        std::slice::from_ref(&path),
        &remove(&path),
    ));
    let there = Layout::with_user_dir(&path, home.path().to_path_buf()).unwrap();
    let session = crate::storage::coordination::Participant::join(&there, "other").unwrap();
    refused(remove_worktree(&layout, &[], &remove(&path)));
    drop(session);
    let gone = remove_worktree(&layout, &[], &remove(&path)).unwrap();
    assert_eq!(gone["branch"], "fix/one");
    assert!(!path.exists() && edited.exists());
    git::run_checked(
        &root,
        &["rev-parse", "--verify", "refs/heads/fix/one"],
        false,
    )
    .unwrap();
}

#[test]
fn sessions_do_not_move_into_private_storage() {
    let (_project, _home, layout) = layout();
    let inside = layout.user_dir.join("wt/feat");
    std::fs::create_dir_all(&inside).unwrap();
    let refusal = crate::app::relocation_target(&layout, inside.to_str().unwrap()).unwrap();
    assert!(refusal.unwrap_err().contains("private storage"));
}

#[test]
fn imports_name_a_source_and_only_accept_listed_transcripts() {
    let (_project, _home, layout) = layout();
    for params in [json!({}), json!({"source": "cursor"}), json!([])] {
        assert_eq!(
            code_of(import_candidates(&layout, &params).unwrap_err()),
            ErrorCode::InvalidParams,
            "{params}"
        );
    }
    assert_eq!(
        code_of(import_session(&layout, &json!({"source": "claude"})).unwrap_err()),
        ErrorCode::InvalidParams
    );
    // A real transcript file that no Claude store lists for this project is still refused.
    let stray = layout.project_root.join("stray.jsonl");
    std::fs::write(&stray, "{}\n").unwrap();
    let refused = import_session(
        &layout,
        &json!({"source": "claude", "path": stray.display().to_string()}),
    )
    .unwrap_err();
    assert_eq!(code_of(refused), ErrorCode::NotFound);
}

#[test]
fn doctor_reports_debuggers_for_the_projects_languages() {
    let (_project, _home, layout) = layout();
    let rows =
        |config: Option<&Config>| doctor(&layout, config, &json!({})).unwrap()["debuggers"].clone();
    assert_eq!(rows(None), json!([]));
    std::fs::write(layout.project_root.join("composer.json"), "{}").unwrap();
    let mut config = Config::default();
    let mut php = crate::config::tools::dap::defaults()
        .remove("php-debug-adapter")
        .unwrap();
    php.program = "dial-test-absent-php".into();
    config.dap.insert("php-debug-adapter".into(), php);
    assert_eq!(
        rows(Some(&config)),
        json!([{
            "adapter": "php-debug-adapter",
            "fileTypes": [".php", ".phtml"],
            "installed": false,
            "setupId": null,
            "fix": "Install `dial-test-absent-php` and put it on PATH",
        }])
    );
}

#[test]
fn doctor_reports_scoped_host_resolved_capabilities() {
    let (_project, _home, layout) = layout();
    let full = doctor(&layout, None, &json!({"all": true})).unwrap();
    let resolved: dial_protocol::ResolvedCapabilities =
        serde_json::from_value(full["resolved"].clone()).unwrap();
    assert_eq!(resolved.scope, dial_protocol::EnvironmentScope::Host);
    assert!(resolved.platform.is_some());
    assert!(resolved.model.is_none());
    let rows = full["capabilities"].as_array().unwrap();
    assert_eq!(resolved.runtimes.len(), rows.len());
    for row in rows {
        let id = row["id"].as_str().unwrap();
        let status = resolved.runtimes.get(id).expect("runtime entry present");
        let expected_state = if row["installed"] == true {
            dial_protocol::CapabilityState::Available
        } else if row["supported"] == false {
            dial_protocol::CapabilityState::Unsupported
        } else {
            dial_protocol::CapabilityState::RequiresSetup
        };
        assert_eq!(status.state, expected_state, "{id}");
    }

    let installed_only = doctor(&layout, None, &json!({"all": false})).unwrap();
    let filtered_resolved: dial_protocol::ResolvedCapabilities =
        serde_json::from_value(installed_only["resolved"].clone()).unwrap();
    assert_eq!(filtered_resolved.runtimes.len(), resolved.runtimes.len());

    let mut cfg = Config {
        provider: Some("openai".into()),
        model: "gpt-test".into(),
        model_profile: Some("active".into()),
        ..Config::default()
    };
    cfg.model_profiles.insert(
        "active".into(),
        crate::llm::profiles::ModelProfile {
            provider: "openai".into(),
            model: "gpt-test".into(),
            capabilities: crate::llm::profiles::ModelCapabilities {
                tools: Some(true),
                vision: Some(false),
                ..Default::default()
            },
            ..Default::default()
        },
    );
    let with_model = doctor(&layout, Some(&cfg), &json!({"all": true})).unwrap();
    let resolved_with_model: dial_protocol::ResolvedCapabilities =
        serde_json::from_value(with_model["resolved"].clone()).unwrap();
    let model = resolved_with_model.model.expect("matching profile mapped");
    assert_eq!(
        model.supports_tools,
        dial_protocol::CapabilityState::Available
    );
    assert_eq!(
        model.supports_images,
        dial_protocol::CapabilityState::Unsupported
    );
    assert_eq!(
        model.supports_parallel_calls,
        dial_protocol::CapabilityState::Unknown
    );
}

#[test]
fn use_executable_needs_confirmation_and_a_server_that_takes_one() {
    let (_home, _project, layout) = layout();
    for (params, code) in [
        (
            json!({"id":"vllm", "path":"/x/vllm"}),
            ErrorCode::InvalidParams,
        ),
        (
            json!({"id":"vllm", "confirm":true}),
            ErrorCode::InvalidParams,
        ),
        (
            json!({"id":"nope", "path":null, "confirm":true}),
            ErrorCode::NotFound,
        ),
        (
            json!({"id":"gopls", "path":null, "confirm":true}),
            ErrorCode::InvalidParams,
        ),
        (
            json!({"id":"vllm", "path":"relative", "confirm":true}),
            ErrorCode::Failed,
        ),
    ] {
        let error = use_executable(&layout, &params).unwrap_err();
        assert_eq!(code_of(error), code, "{params}");
    }
    assert!(
        use_executable(&layout, &json!({"id":"vllm", "path":null, "confirm":true})).unwrap()["detail"]
            .is_string()
    );
}
