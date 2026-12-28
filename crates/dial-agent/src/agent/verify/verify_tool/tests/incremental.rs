use super::*;

fn incremental_config(command: &str) -> Config {
    let mut config = Config::default();
    config
        .verification
        .commands
        .push(crate::config::types::VerificationCommand {
            name: "contract".into(),
            command: command.into(),
            file_extensions: vec![],
            timeout_secs: 30,
        });
    config.verification.inputs.insert(
        "contract".into(),
        crate::config::types::VerificationInputs {
            paths: vec!["inputs".into()],
            environment: vec![],
        },
    );
    config
        .verification
        .behavioral_checks
        .push("contract".into());
    config
}

#[test]
fn complete_inputs_reuse_across_unrelated_edits_in_check_and_gate_without_fabricating_runs() {
    let root = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("inputs")).unwrap();
    std::fs::write(root.path().join("inputs/value"), "good").unwrap();
    let command = "cat inputs/value; test \"$(cat inputs/value)\" = good";
    let config = incremental_config(command);
    let mut agent = hermetic_agent(&config, root.path());
    agent.workspace = agent
        .workspace
        .clone()
        .with_artifacts(crate::storage::artifact::ArtifactStore::new(state.path()).unwrap());
    agent.step_checks.mutations = 1;
    let first = agent.verify_tool(&json!({}), &mut NullUi);
    assert!(!first.is_error, "{}", first.text);
    assert_eq!(first.data.as_ref().unwrap()["results"][0]["ran"], true);
    assert!(first.text.contains(command));
    assert_eq!(agent.verifications.len(), 1);
    let first_ref = first.data.as_ref().unwrap()["results"][0]["evidence_ref"]
        .as_str()
        .expect("native check log citation")
        .to_owned();
    let store = agent.workspace.artifacts().unwrap();
    let record = store.evidence_record(&first_ref).unwrap();
    assert_eq!(store.evidence_bytes(&record, 4096).unwrap(), b"good");
    assert_eq!(record.evidence.source, record.representation_uri);

    std::fs::write(root.path().join("README.md"), "unrelated").unwrap();
    agent.step_checks.mutations += 1;
    let reused = agent.verify_tool(&json!({}), &mut NullUi);
    assert!(!reused.is_error, "{}", reused.text);
    assert_eq!(reused.data.as_ref().unwrap()["results"][0]["reused"], true);
    assert_eq!(reused.data.as_ref().unwrap()["results"][0]["ran"], false);
    assert!(reused.text.contains("contract"));
    assert!(reused.text.contains("not rerun"));
    assert!(!reused.text.contains(command), "{}", reused.text);
    assert_eq!(
        reused.data.as_ref().unwrap()["results"][0]["command"],
        command
    );
    assert_eq!(agent.verifications.len(), 1);
    assert_eq!(
        reused.data.as_ref().unwrap()["results"][0]["evidence_ref"],
        first_ref
    );
    let evidence = agent.completion_evidence(TurnOutcome::Completed);
    assert_eq!(
        evidence["checks"]["latest"][command]["revision"],
        json!([1, 0, 0])
    );
    assert_eq!(
        evidence["checks"]["latest"][command]["validated_revision"],
        json!([2, 0, 0])
    );
    assert_eq!(evidence["checks"]["passing_behavioral_checks"], 1);

    agent.step_checks.mutations += 1;
    let checks = agent.current_focused_checks();
    assert!(agent.run_checks(&checks, &mut NullUi).failures.is_empty());
    assert_eq!(
        agent.verifications.len(),
        1,
        "the completion gate uses the same witness"
    );
    assert_eq!(
        agent.step_checks.evidence.evidence_ref(command),
        Some(first_ref.as_str())
    );
    // A changed declared input forces a new execution whose log must not inherit the old ref.
    std::fs::write(root.path().join("inputs/value"), "good\n").unwrap();
    let explicit = agent.verify_tool(&json!({"targets":["contract"]}), &mut NullUi);
    assert!(!explicit.is_error, "{}", explicit.text);
    assert_eq!(
        agent.verifications.len(),
        2,
        "explicit requests force real execution"
    );
    let explicit_data = explicit.data.as_ref().unwrap();
    assert_eq!(explicit_data["results"][0]["ran"], true);
    assert!(explicit.text.contains(command));
    assert_eq!(explicit_data["results"][0]["reused"], false);
    let new_ref = explicit_data["results"][0]["evidence_ref"]
        .as_str()
        .unwrap();
    assert_ne!(new_ref, first_ref);
    let store = agent.workspace.artifacts().unwrap();
    let record = store.evidence_record(new_ref).unwrap();
    assert_eq!(store.evidence_bytes(&record, 4096).unwrap(), b"good\n");
    let inspected = crate::tools::knowledge::workbench::run(
        &agent.workspace,
        &json!({"action":"inspect","references":[new_ref]}),
    )
    .unwrap();
    assert_eq!(
        inspected.data.as_ref().unwrap()["nodes"][0]["representation_status"],
        "authenticated"
    );
    assert!(inspected.text.contains("good"), "{}", inspected.text);
}

#[test]
fn user_changes_invalidate_reused_evidence_even_without_an_effect_counter_change() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("inputs")).unwrap();
    std::fs::write(root.path().join("inputs/value"), "good").unwrap();
    let command = "test \"$(cat inputs/value)\" = good";
    let config = incremental_config(command);
    let mut agent = hermetic_agent(&config, root.path());
    agent.step_checks.mutations = 1;
    assert!(!agent.verify_tool(&json!({}), &mut NullUi).is_error);
    agent.step_checks.record_checked();
    assert!(agent.step_checks.checks_current());
    std::fs::write(root.path().join("inputs/value"), "bad!").unwrap();
    agent.refresh_check_inputs();
    assert!(!agent.step_checks.checks_current());
    assert_eq!(
        agent
            .step_checks
            .evidence
            .current_status(command, agent.step_checks.revision()),
        "stale"
    );
    assert_eq!(
        agent
            .step_checks
            .evidence
            .passing_behavioral(agent.step_checks.revision()),
        0
    );
    let failed = agent.verify_tool(&json!({}), &mut NullUi);
    assert!(failed.is_error, "{}", failed.text);
    assert_eq!(agent.verifications.len(), 2);
    assert!(agent.verify_tool(&json!({}), &mut NullUi).is_error);
    assert_eq!(agent.verifications.len(), 3, "failures are never reused");
}

#[test]
fn opaque_effects_and_missing_inputs_force_execution() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("inputs")).unwrap();
    let config = incremental_config("test -d inputs");
    let mut agent = hermetic_agent(&config, root.path());
    agent.step_checks.mutations = 1;
    assert!(!agent.verify_tool(&json!({}), &mut NullUi).is_error);
    agent.step_checks.effects.uncheckpointed_shell_commands += 1;
    assert!(!agent.verify_tool(&json!({}), &mut NullUi).is_error);
    assert_eq!(agent.verifications.len(), 2);
    agent.step_checks.effects.uncheckpointed_extension_calls += 1;
    assert!(!agent.verify_tool(&json!({}), &mut NullUi).is_error);
    assert_eq!(agent.verifications.len(), 3);
    std::fs::remove_dir(root.path().join("inputs")).unwrap();
    assert!(agent.verify_tool(&json!({}), &mut NullUi).is_error);
    assert_eq!(agent.verifications.len(), 4);
}

#[test]
fn a_check_that_changes_its_own_inputs_cannot_supply_a_reuse_witness() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("inputs")).unwrap();
    let config = incremental_config("echo x >> inputs/output");
    let mut agent = hermetic_agent(&config, root.path());
    agent.step_checks.mutations = 1;
    for _ in 0..2 {
        let output = agent.verify_tool(&json!({}), &mut NullUi);
        assert!(output.is_error);
        assert_eq!(output.data.unwrap()["results"][0]["status"], "unverified");
    }
    assert_eq!(agent.verifications, vec![false, false]);
    assert_eq!(
        std::fs::read_to_string(root.path().join("inputs/output")).unwrap(),
        "x\nx\n"
    );
}

#[test]
fn undeclared_check_execution_and_directory_membership_changes_invalidate_reuse() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("inputs")).unwrap();
    let config = incremental_config("test -d inputs");
    let mut agent = hermetic_agent(&config, root.path());
    agent.step_checks.mutations = 1;
    assert!(!agent.verify_tool(&json!({}), &mut NullUi).is_error);
    std::fs::write(root.path().join("inputs/new-fixture"), "added").unwrap();
    let changed = agent.verify_tool(&json!({}), &mut NullUi);
    assert_eq!(changed.data.unwrap()["results"][0]["reused"], false);
    assert_eq!(agent.verifications.len(), 2);
    agent.run_focused_check(
        &FocusedCheck {
            name: "opaque".into(),
            command: "true".into(),
            timeout_secs: 30,
        },
        &mut NullUi,
    );
    assert_eq!(agent.verifications.len(), 3);
    let fresh = agent.verify_tool(&json!({}), &mut NullUi);
    assert_eq!(fresh.data.unwrap()["results"][0]["reused"], false);
    assert_eq!(agent.verifications.len(), 4);
}

#[test]
fn interruption_does_not_reuse_a_pass_and_reproductions_never_inherit_a_witness() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("inputs")).unwrap();
    let command = "test -d inputs";
    let config = incremental_config(command);
    let mut agent = hermetic_agent(&config, root.path());
    agent.step_checks.mutations = 1;
    assert!(!agent.verify_tool(&json!({}), &mut NullUi).is_error);
    agent.interrupt.store(true, Ordering::SeqCst);
    let interrupted = agent.verify_tool(&json!({}), &mut NullUi);
    assert!(interrupted.is_error);
    assert_eq!(interrupted.data.unwrap()["results"][0]["reused"], false);
    assert_eq!(agent.verifications.len(), 1);
    agent.interrupt.store(false, Ordering::SeqCst);
    assert!(!agent.verify_tool(&json!({}), &mut NullUi).is_error);
    agent
        .step_checks
        .evidence
        .register_repro(FocusedCheck {
            name: "repro: same-command".into(),
            command: command.into(),
            timeout_secs: 30,
        })
        .unwrap();
    assert!(!agent.verify_tool(&json!({}), &mut NullUi).is_error);
    assert!(!agent.verify_tool(&json!({}), &mut NullUi).is_error);
    assert_eq!(agent.verifications.len(), 4);
}

#[cfg(unix)]
#[test]
fn built_in_python_reuses_without_input_declarations_and_tracks_external_edits() {
    // Cargo injects this loader search path on macOS. Test the supported, injection-free
    // environment in a child rather than mutating the environment of parallel tests.
    if std::env::var_os("DYLD_FALLBACK_LIBRARY_PATH").is_some() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "agent::verify::verify_tool::tests::incremental::built_in_python_reuses_without_input_declarations_and_tracks_external_edits", "--nocapture"])
            .env_remove("DYLD_FALLBACK_LIBRARY_PATH")
            .output().unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    // The runtime snapshot has a wall-clock budget (the stdlib is thousands of files), so on a
    // loaded machine the probe below and the run it predicts could otherwise disagree. Suspend the
    // budget on this thread; budget exhaustion itself is covered in `inputs::tests`.
    crate::agent::verify::inputs::TIME_OVERRIDE
        .with(|forced| forced.set(Some(std::time::Duration::from_secs(3600))));
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("app.py"), "value = 1\n").unwrap();
    let output = std::process::Command::new("python3")
        .args(["-I", "-S", "-c", "import sys; print(sys.executable)"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let config = Config {
        python: PathBuf::from(String::from_utf8(output.stdout).unwrap().trim()),
        ..Config::default()
    };
    assert!(config.verification.inputs.is_empty());
    let mut agent = hermetic_agent(&config, root.path());
    // Exercise the normal development sandbox: the strict hermetic helper excludes user runtimes.
    let policy = crate::tools::exec::sandbox::Policy::Dev {
        deny_read: Vec::new(),
        extra_write: Vec::new(),
        allow_network: false,
        serial_ports: false,
    };
    let sandbox = crate::tools::exec::sandbox::Sandbox::detect();
    sandbox.available().unwrap();
    agent.workspace = crate::tools::Workspace::new(root.path())
        .unwrap()
        .with_policy(policy)
        .with_sandbox(sandbox);
    agent.step_checks.mutations = 1;
    let checks =
        crate::agent::verify::verification::plan(root.path(), &config.python, &["app.py".into()]);
    assert_eq!(checks.len(), 1);
    // Reuse needs a recognized CPython layout with no loader injection. CI's setup-python sets
    // LD_LIBRARY_PATH (Linux) or installs a toolcache layout (macOS); there the check must fall
    // back to running every time, never to reusing an unproven result.
    let reusable = crate::agent::verify::inputs::python_runtime(&config.python)
        .and_then(|runtime| {
            crate::agent::verify::inputs::python_snapshot(
                &agent.workspace,
                Path::new("app.py"),
                &runtime,
            )
        })
        .is_some();
    let first = agent.run_checks(&checks, &mut NullUi);
    assert!(first.failures.is_empty(), "{:?}", first.failures);
    assert_eq!(agent.verifications.len(), 1);
    std::fs::write(root.path().join("README.md"), "unrelated").unwrap();
    agent.step_checks.mutations += 1;
    let second = agent.run_checks(&checks, &mut NullUi);
    assert!(second.failures.is_empty(), "{:?}", second.failures);
    if reusable {
        assert_eq!(
            agent.verifications.len(),
            1,
            "default built-in reuse requires no declarations"
        );
    } else {
        assert_eq!(
            agent.verifications.len(),
            2,
            "without a runtime snapshot the check reruns"
        );
    }
    let before_break = agent.verifications.len();
    std::fs::write(root.path().join("app.py"), "invalid syntax here !!!\n").unwrap();
    if reusable {
        // The input snapshot notices an edit made outside Dial's tools.
        agent.refresh_check_inputs();
        assert_eq!(
            agent
                .step_checks
                .evidence
                .current_status(&checks[0].command, agent.step_checks.revision()),
            "stale"
        );
    } else {
        // Without a snapshot only Dial's own edits are seen, as before reuse existed.
        agent.step_checks.mutations += 1;
    }
    assert!(!agent.run_checks(&checks, &mut NullUi).failures.is_empty());
    assert_eq!(agent.verifications.len(), before_break + 1);
}

#[cfg(unix)]
#[test]
fn built_in_python_without_a_runtime_snapshot_executes_without_reuse() {
    // A loader variable deliberately makes the automatic runtime contract unknown. Keep it in a
    // child process so parallel tests never observe a modified process environment. This is also
    // the setup-python CI case (LD_LIBRARY_PATH), without depending on a particular installation.
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "agent::verify::verify_tool::tests::incremental::built_in_python_reuses_without_input_declarations_and_tracks_external_edits", "--nocapture"])
        .env("LD_DIAL_TEST_UNKNOWN_RUNTIME", "1")
        .env_remove("DYLD_FALLBACK_LIBRARY_PATH")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
