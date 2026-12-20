use super::*;

fn agent<'a>(config: &'a Config, root: &Path) -> Agent<'a> {
    let backend = Backend::new(
        ProviderKind::Endpoint {
            base_url: "http://127.0.0.1:1/v1".into(),
            model: "test".into(),
            api_key: None,
        },
        PathBuf::new(),
        5,
    );
    let version = Version {
        id: 0,
        parent: None,
        kind: "config".into(),
        harness: config.harness.clone(),
        adapter: None,
        status: "active".into(),
    };
    Agent::hermetic(config, backend, &version, root, None, None).unwrap()
}

#[test]
fn default_defers_registered_helper_until_verification() {
    let root = tempfile::tempdir().unwrap();
    let config = Config::default();
    let mut agent = agent(&config, root.path());
    let marker = root.path().join("ready");
    std::fs::write(&marker, "ready").unwrap();
    let output = agent.verify_tool(
        &json!({"acceptance":{"name":"ready","command":"test -f ready"}}),
        &mut NullUi,
    );
    assert!(!output.is_error, "{}", output.text);
    std::fs::remove_file(marker).unwrap();
    for _ in 0..2 {
        agent.step_checks.mutations += 1;
        assert!(agent.auto_registered_checks(&mut NullUi).is_none());
    }
    assert!(
        agent
            .current_focused_checks()
            .iter()
            .any(|c| c.name == "acceptance: ready")
    );
    let output = agent.verify_tool(&json!({}), &mut NullUi);
    assert!(
        output.is_error && output.text.contains("acceptance: ready"),
        "{}",
        output.text
    );
}

#[test]
fn acceptance_helpers_rerun_once_after_mutation_and_keep_their_origin() {
    let root = tempfile::tempdir().unwrap();
    let mut config = Config::default();
    config.verification.auto_registered_checks = true;
    let mut agent = agent(&config, root.path());
    std::fs::write(root.path().join("ready"), "wrong").unwrap();
    let output = agent.verify_tool(
        &json!({"acceptance":{"name":"file value","command":"value=$(cat ready) && { test \"$value\" = ready || { echo \"input: ready expected: ready actual: $value\"; exit 1; }; }"}}),
        &mut NullUi,
    );
    assert!(output.is_error, "{}", output.text);
    assert!(
        output
            .text
            .contains("input: ready expected: ready actual: wrong")
    );
    assert_eq!(output.data.as_ref().unwrap()["origin"], "model_registered");
    std::fs::write(root.path().join("ready"), "ready").unwrap();
    agent.step_checks.mutations += 1;
    let output = agent
        .auto_registered_checks(&mut NullUi)
        .expect("changed revision triggers one pass");
    assert!(!output.is_error, "{}", output.text);
    assert!(
        agent.auto_registered_checks(&mut NullUi).is_none(),
        "unchanged state must not rerun"
    );
    assert_eq!(
        agent
            .current_focused_checks()
            .iter()
            .filter(|check| check.name.starts_with("acceptance:"))
            .count(),
        1
    );
    assert!(
        agent.config.verification.commands.is_empty(),
        "model helpers cannot become configured task checks"
    );
    std::fs::write(root.path().join("ready"), "stale").unwrap();
    agent.step_checks.mutations += 1;
    let stale = agent.auto_registered_checks(&mut NullUi).unwrap();
    assert!(
        stale.is_error && stale.text.contains("actual: stale"),
        "{}",
        stale.text
    );
}

#[test]
fn acceptance_registration_cannot_bypass_readonly_approval_or_replace_configured_checks() {
    let root = tempfile::tempdir().unwrap();
    let config = Config::default();
    let mut agent = agent(&config, root.path());
    agent.set_approval(crate::config::types::Approval::Readonly);
    agent.plan_mode = true;
    let output = agent.verify_tool(
        &json!({"acceptance":{"name":"untrusted","command":"touch forbidden"}}),
        &mut NullUi,
    );
    assert!(output.is_error, "{}", output.text);
    assert_eq!(output.data.as_ref().unwrap()["results"][0]["ran"], false);
    assert!(!root.path().join("forbidden").exists());
    let count = agent.step_checks.registered_acceptance.len();
    let invalid = agent.verify_tool(
        &json!({"targets":[],"acceptance":{"name":"bad","command":"true"}}),
        &mut NullUi,
    );
    assert!(invalid.is_error);
    assert_eq!(agent.step_checks.registered_acceptance.len(), count);
}

#[test]
fn repeated_acceptance_failures_keep_fresh_results_without_repeating_diagnostics() {
    let root = tempfile::tempdir().unwrap();
    let mut config = Config::default();
    config.verification.auto_registered_checks = true;
    let mut agent = agent(&config, root.path());
    std::fs::write(root.path().join("diagnostic"), "first failure").unwrap();
    std::fs::write(root.path().join("runs"), "").unwrap();
    let first = agent.verify_tool(
        &json!({"acceptance":{"name":"regression","command":"printf x >> runs; cat diagnostic >&2; exit 1"}}),
        &mut NullUi,
    );
    assert!(
        first.is_error && first.text.contains("first failure"),
        "{}",
        first.text
    );
    let previous = agent.step_checks.registered_failures.clone();
    agent.step_checks.mutations += 1;
    let repeated = agent.auto_registered_checks(&mut NullUi).unwrap();
    assert_eq!(agent.step_checks.registered_failures, previous);
    assert!(repeated.is_error, "{}", repeated.text);
    assert!(
        !repeated.text.contains("first failure"),
        "{}",
        repeated.text
    );
    assert_eq!(
        repeated.data.as_ref().unwrap()["diagnostics_repeated"],
        true
    );
    assert_eq!(repeated.data.as_ref().unwrap()["results"][0]["ran"], true);
    assert_eq!(
        std::fs::read_to_string(root.path().join("runs")).unwrap(),
        "xx"
    );
    assert!(agent.step_checks.failed);
    assert!(agent.auto_registered_checks(&mut NullUi).is_none());
    std::fs::write(root.path().join("diagnostic"), "different failure").unwrap();
    agent.step_checks.mutations += 1;
    let changed = agent.auto_registered_checks(&mut NullUi).unwrap();
    assert!(
        changed.is_error && changed.text.contains("different failure"),
        "{}",
        changed.text
    );
}

#[test]
fn acceptance_failure_after_a_pass_is_reported_in_full_again() {
    let root = tempfile::tempdir().unwrap();
    let mut config = Config::default();
    config.verification.auto_registered_checks = true;
    let mut agent = agent(&config, root.path());
    let first = agent.verify_tool(
        &json!({"acceptance":{"name":"ready","command":"test -f ready || { echo not-ready; exit 1; }"}}),
        &mut NullUi,
    );
    assert!(first.is_error);
    std::fs::write(root.path().join("ready"), "ready").unwrap();
    agent.step_checks.mutations += 1;
    assert!(!agent.auto_registered_checks(&mut NullUi).unwrap().is_error);
    std::fs::remove_file(root.path().join("ready")).unwrap();
    agent.step_checks.mutations += 1;
    let failed = agent.auto_registered_checks(&mut NullUi).unwrap();
    assert!(
        failed.is_error && failed.text.contains("not-ready"),
        "{}",
        failed.text
    );
    assert_ne!(failed.data.as_ref().unwrap()["diagnostics_repeated"], true);
}

#[test]
fn passing_attached_acceptance_for_same_path_supersedes_prior_failed_helper() {
    let root = tempfile::tempdir().unwrap();
    let config = Config::default();
    let mut agent = agent(&config, root.path());
    std::fs::write(root.path().join("a.txt"), "bad").unwrap();
    std::fs::write(root.path().join("b.txt"), "bad").unwrap();

    let fail_a = agent.register_acceptance_for_path(
        &json!({"acceptance":{"name":"a_v1","command":"test \"$(cat a.txt)\" = ok"}}),
        Some("a.txt"),
        &mut NullUi,
    );
    assert!(fail_a.is_error);
    let fail_b = agent.register_acceptance_for_path(
        &json!({"acceptance":{"name":"b_v1","command":"test \"$(cat b.txt)\" = ok"}}),
        Some("b.txt"),
        &mut NullUi,
    );
    assert!(fail_b.is_error);
    assert!(agent.step_checks.failed);

    // A failing replacement on a.txt must not clear a_v1.
    let still_bad = agent.register_acceptance_for_path(
        &json!({"acceptance":{"name":"a_v2","command":"false"}}),
        Some("a.txt"),
        &mut NullUi,
    );
    assert!(still_bad.is_error);
    assert!(
        agent
            .step_checks
            .failed_checks
            .iter()
            .any(|check| check.name == "acceptance: a_v1")
    );

    // A passing replacement on a.txt retires prior helpers attached to a.txt, leaving b.txt intact.
    std::fs::write(root.path().join("a.txt"), "ok").unwrap();
    let pass_a = agent.register_acceptance_for_path(
        &json!({"acceptance":{"name":"a_v3","command":"grep -qx ok a.txt"}}),
        Some("a.txt"),
        &mut NullUi,
    );
    assert!(!pass_a.is_error, "{}", pass_a.text);
    assert_eq!(
        agent
            .step_checks
            .failed_checks
            .iter()
            .map(|c| c.name.as_str())
            .collect::<Vec<_>>(),
        vec!["acceptance: b_v1"]
    );
    assert!(agent.step_checks.failed);

    // Passing b.txt clears the final failure.
    std::fs::write(root.path().join("b.txt"), "ok").unwrap();
    let pass_b = agent.register_acceptance_for_path(
        &json!({"acceptance":{"name":"b_v2","command":"grep -qx ok b.txt"}}),
        Some("b.txt"),
        &mut NullUi,
    );
    assert!(!pass_b.is_error, "{}", pass_b.text);
    assert!(agent.step_checks.failed_checks.is_empty());
    assert!(!agent.step_checks.failed);
}

#[test]
fn registered_acceptance_distinguishes_zero_exit_without_credit() {
    let root = tempfile::tempdir().unwrap();
    let mut config = Config::default();
    config.verification.auto_registered_checks = true;
    let mut agent = agent(&config, root.path());
    let first = agent.verify_tool(
        &json!({"acceptance":{"name":"ready","command":"test -f ready | cat"}}),
        &mut NullUi,
    );
    agent.step_checks.mutations += 1;
    let repeated = agent.auto_registered_checks(&mut NullUi).unwrap();
    for (output, diagnostics_repeated) in [(first, false), (repeated, true)] {
        assert!(output.is_error, "{}", output.text);
        let data = output.data.as_ref().unwrap();
        let result = &data["results"][0];
        assert_eq!(result["process"]["exit_code"], 0);
        assert_eq!(result["status"], "unverified");
        assert_eq!(data["diagnostics_repeated"], diagnostics_repeated);
        assert!(
            result["reason"]
                .as_str()
                .unwrap()
                .contains("pipeline can mask failure")
        );
        assert!(
            output
                .text
                .contains("Exited 0; no verification credit: the pipeline can mask failure"),
            "{}",
            output.text
        );
        assert!(
            !output.text.contains("Registered helper checks failed"),
            "{}",
            output.text
        );
    }
    assert!(agent.step_checks.failed);
}

#[test]
fn re_registering_same_command_under_new_name_reuses_and_reruns_existing_check() {
    let root = tempfile::tempdir().unwrap();
    let config = Config::default();
    let mut agent = agent(&config, root.path());
    std::fs::write(root.path().join("a.txt"), "bad").unwrap();

    let first = agent.register_acceptance_for_path(
        &json!({"acceptance":{"name":"a_v1","command":"grep -qx ok a.txt"}}),
        Some("a.txt"),
        &mut NullUi,
    );
    assert!(first.is_error, "{}", first.text);
    assert!(agent.step_checks.failed);
    assert_eq!(agent.step_checks.registered_acceptance.len(), 1);

    // Fix the file and attach the same command under a different name: it should reuse and rerun
    // the canonical entry instead of failing with an unrun error.
    std::fs::write(root.path().join("a.txt"), "ok").unwrap();
    agent.step_checks.mutations += 1;
    let rerun = agent.register_acceptance_for_path(
        &json!({"acceptance":{"name":"a_v2","command":"grep -qx ok a.txt"}}),
        Some("a.txt"),
        &mut NullUi,
    );
    assert!(!rerun.is_error, "{}", rerun.text);
    assert!(
        rerun.text.contains("Reused already-registered check"),
        "{}",
        rerun.text
    );
    assert!(rerun.text.contains("a_v1"), "{}", rerun.text);
    assert!(rerun.text.contains("a_v2"), "{}", rerun.text);
    assert_eq!(agent.step_checks.registered_acceptance.len(), 1);
    assert!(agent.step_checks.failed_checks.is_empty());
    assert!(!agent.step_checks.failed);
}
