use super::*;

mod incremental;
mod plan;
mod post_edit;
mod scope;

#[test]
fn diagnostics_keeps_node_exception_instead_of_vite_stack_metadata() {
    for (prefix, cause) in [
        ("", "Error: Failed to load url ./missing.ts"),
        ("# ", "Error: Failed to load url ./missing.ts"),
        (
            "",
            "Error [ERR_MODULE_NOT_FOUND]: Cannot find package 'missing'",
        ),
    ] {
        let output = format!(
            "{prefix}{cause}\n{prefix}    at load (runner.js:1:2) {{\n{prefix}  runnerError: Error: RunnerError\n{prefix}}}\n"
        );
        assert_eq!(diagnostics(&output), format!("{prefix}{cause}"));
    }
}

#[test]
fn diagnostics_puts_reported_assertion_values_first() {
    let rust = "thread 'values' panicked at src/lib.rs:2:5:\nassertion `left == right` failed\n  left: 414\n right: 370\n";
    let pytest = "E   assert 414 == 370\n\ntests/test_values.py:2: AssertionError\n";
    let detailed =
        "E       AssertionError: assert 414 == 370\n\ntests/test_values.py:2: AssertionError\n";
    for block in [rust, pytest, detailed] {
        let output = format!(
            "{}{}FAILED summary\n",
            "error: earlier context\n".repeat(90),
            block
        );
        let shown = diagnostics(&output);
        assert!(shown.starts_with(block), "{shown}");
        assert_eq!(shown.matches("414").count(), 1);
        assert!(shown.len() <= DIAGNOSTIC_BYTES);
    }
    assert_eq!(diagnostics("plain failure"), "plain failure");
    let long = format!("{}\nlast line", "é".repeat(2000));
    let shown = diagnostics(&long);
    assert!(shown.len() <= DIAGNOSTIC_BYTES);
    assert!(shown.ends_with("last line"));
    assert!(assertion_block("assertion `left == right` failed\n left: 414\n").is_none());
}

#[test]
fn verify_promotes_assertion_values_from_a_failed_check() {
    let root = tempfile::tempdir().unwrap();
    let mut config = config();
    config.verification.commands[1].command = concat!(
        "echo 'lint.rs:1: error: lint rule broken'; ",
        "printf '%s\\n' 'assertion `left == right` failed' '  left: 414' ' right: 370'; exit 1"
    )
    .into();
    let mut agent = hermetic_agent(&config, root.path());
    let out = agent.verify_tool(&json!({"targets":["lint"]}), &mut NullUi);
    assert!(out.is_error, "{}", out.text);
    assert!(out.text.contains("code_failed: lint"), "{}", out.text);
    assert!(
        out.text.contains("\nassertion `left == right` failed\n  left: 414\n right: 370\nlint.rs:1: error: lint rule broken"),
        "{}", out.text
    );
}

#[test]
fn verify_shows_editable_source_for_a_failed_check() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(
        root.path().join("lint.rs"),
        "fn broken() {}\nfn next() {}\n",
    )
    .unwrap();
    let mut config = config();
    config.verification.commands[1].command =
        "echo 'lint.rs:1: error: lint rule broken'; exit 7".into();
    let mut agent = hermetic_agent(&config, root.path());
    let out = agent.verify_tool(&json!({"targets":["lint"]}), &mut NullUi);
    assert!(out.is_error, "{}", out.text);
    assert_eq!(
        out.data.as_ref().unwrap()["results"][0]["process"]["exit_code"],
        7,
        "{}",
        out.text
    );
    assert!(out.text.contains("[lint.rs#"), "{}", out.text);
    assert!(
        out.text.contains("\n1:fn broken() {}\n2:fn next() {}\n"),
        "{}",
        out.text
    );
    let header = out
        .text
        .lines()
        .find(|line| line.starts_with("[lint.rs#"))
        .unwrap();
    let patch = format!("{header}\nPUT 1.=1:\n+fn repaired() {{}}\n");
    let edit = tools::execute(&agent.workspace, "edit", &json!({"input":patch}), 5);
    assert!(!edit.is_error, "{}", edit.text);
    assert_eq!(
        std::fs::read_to_string(root.path().join("lint.rs")).unwrap(),
        "fn repaired() {}\nfn next() {}\n"
    );
}

#[test]
fn a_failed_check_reports_its_status_before_this_turns_changes() {
    for (before, expected) in [
        (Some(CheckStatus::Passed), "passed"),
        (Some(CheckStatus::CodeFailed), "failed"),
        (None, "unknown"),
    ] {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("lint.rs"), "fn broken() {}\n").unwrap();
        let mut config = config();
        config.verification.commands[1].command =
            "echo 'lint.rs:1: error: lint rule broken'; exit 7".into();
        let command = config.verification.commands[1].command.clone();
        let mut agent = hermetic_agent(&config, root.path());
        if let Some(status) = before {
            agent
                .step_checks
                .evidence
                .observe(&command, "earlier", status, [0; 3], false);
        }
        agent.step_checks.mutations = 1;
        let out = agent.verify_tool(&json!({"targets":["lint"]}), &mut NullUi);
        assert!(
            out.text.contains(&format!(
                "[this check before this turn's changes: {expected}]"
            )),
            "{}",
            out.text
        );
    }
}

fn hermetic_agent<'a>(config: &'a Config, root: &Path) -> Agent<'a> {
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

const UNIT: &str = "echo 'test result: ok. 1 passed'";
const LINT: &str = "test -f fixed || { echo 'lint.rs:1: error: lint rule broken'; exit 1; }";
const SETUP: &str = "echo 'No module named pytest'; exit 1";

fn config() -> Config {
    let mut config = Config::default();
    for (name, command) in [("unit", UNIT), ("lint", LINT), ("python AST: setup", SETUP)] {
        config
            .verification
            .commands
            .push(crate::config::types::VerificationCommand {
                name: name.into(),
                command: command.into(),
                file_extensions: vec![],
                timeout_secs: 30,
            });
    }
    config.verification.behavioral_checks.push("unit".into());
    config
}

#[test]
fn reports_typed_statuses_and_records_evidence_final_verification_reads() {
    let root = tempfile::tempdir().unwrap();
    let config = config();
    let mut agent = hermetic_agent(&config, root.path());
    agent.step_checks.mutations = 1;
    let out = agent.verify_tool(&json!({}), &mut NullUi);
    assert!(out.is_error, "a non-passing check is a failed observation");
    assert!(
        out.text.contains(&format!("passed: unit\n  $ {UNIT}")),
        "{}",
        out.text
    );
    assert!(out.text.contains("code_failed: lint"), "{}", out.text);
    assert!(
        out.text.contains("lint.rs:1: error: lint rule broken"),
        "{}",
        out.text
    );
    assert!(
        out.text
            .contains("environment_unavailable: python AST: setup"),
        "{}",
        out.text
    );
    assert!(out.text.contains("Verification environment unavailable"));

    // The ledger final verification reads holds the same typed results at this revision.
    let revision = agent.step_checks.revision();
    let ledger = &agent.step_checks.evidence;
    assert_eq!(ledger.current_status(UNIT, revision), "passed");
    assert_eq!(ledger.current_status(LINT, revision), "code_failed");
    assert_eq!(
        ledger.current_status(SETUP, revision),
        "environment_unavailable"
    );
    assert_eq!(ledger.passing_behavioral(revision), 1);
    let evidence = agent.completion_evidence(TurnOutcome::Completed);
    assert_eq!(evidence["checks"]["current_checks"], 3);
    assert_eq!(evidence["checks"]["passing_checks"], 1);
    assert_eq!(evidence["verification_coverage"], "failed");
    // The gate retains the non-passing checks for its next pass.
    assert!(agent.step_checks.failed);
    assert_eq!(agent.step_checks.failed_checks.len(), 2);

    // A later edit makes every result stale rather than reusable.
    agent.step_checks.mutations += 1;
    let revision = agent.step_checks.revision();
    assert_eq!(
        agent.step_checks.evidence.current_status(UNIT, revision),
        "stale"
    );
}

#[test]
fn failed_only_reruns_code_failures_and_a_pass_clears_the_retained_failure() {
    let root = tempfile::tempdir().unwrap();
    let mut config = config();
    config
        .verification
        .commands
        .retain(|check| check.name != "python AST: setup");
    let mut agent = hermetic_agent(&config, root.path());
    agent.step_checks.mutations = 1;
    let nothing = agent.verify_tool(&json!({"targets":["failed"]}), &mut NullUi);
    assert!(!nothing.is_error);
    assert!(nothing.text.contains("nothing run"), "{}", nothing.text);

    agent.verify_tool(&json!({}), &mut NullUi);
    assert!(agent.step_checks.failed);
    std::fs::write(root.path().join("fixed"), "").unwrap();
    let rerun = agent.verify_tool(&json!({"targets":["failed"]}), &mut NullUi);
    assert!(!rerun.is_error, "{}", rerun.text);
    assert!(rerun.text.contains("passed: lint"), "{}", rerun.text);
    assert!(
        !rerun.text.contains("unit"),
        "only the failure reran: {}",
        rerun.text
    );
    assert_eq!(
        rerun.data.as_ref().unwrap()["results"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert!(agent.step_checks.failed_checks.is_empty());
    assert!(!agent.step_checks.failed);
    let revision = agent.step_checks.revision();
    assert_eq!(
        agent.step_checks.evidence.current_status(LINT, revision),
        "passed"
    );
}

#[test]
fn a_check_outlasting_the_auto_background_threshold_finishes_in_the_foreground() {
    let root = tempfile::tempdir().unwrap();
    let mut config = Config::default();
    config.shell.auto_background_secs = 1;
    let command = "sleep 2 && echo 'test result: ok. 1 passed'";
    config
        .verification
        .commands
        .push(crate::config::types::VerificationCommand {
            name: "slow".into(),
            command: command.into(),
            file_extensions: vec![],
            timeout_secs: 30,
        });
    let mut agent = hermetic_agent(&config, root.path());
    // The off-thread runner, and with it auto-backgrounding, applies only outside hermetic runs.
    agent.hermetic = false;
    agent.set_approval(crate::config::types::Approval::Auto);
    agent.step_checks.mutations = 1;
    let out = agent.verify_tool(&json!({}), &mut NullUi);
    assert!(
        !out.text.contains("background job"),
        "a check must not move to bg: {}",
        out.text
    );
    assert!(out.text.contains("passed: slow"), "{}", out.text);
    assert!(!out.is_error, "{}", out.text);
    assert!(!agent.step_checks.failed);
}

#[test]
fn before_any_change_it_lists_checks_and_runs_only_a_named_baseline() {
    let root = tempfile::tempdir().unwrap();
    let config = config();
    let mut agent = hermetic_agent(&config, root.path());
    let listed = agent.verify_tool(&json!({}), &mut NullUi);
    assert!(!listed.is_error);
    assert!(listed.text.contains("No changes yet"), "{}", listed.text);
    assert!(listed.text.contains("unit; lint"), "{}", listed.text);
    assert_eq!(agent.step_checks.evidence.latest_status(UNIT), None);

    let unknown = agent.verify_tool(&json!({"targets":["nope"]}), &mut NullUi);
    assert!(unknown.is_error);
    assert!(
        unknown.text.contains("Check names: unit"),
        "{}",
        unknown.text
    );

    let baseline = agent.verify_tool(&json!({"targets":["unit"]}), &mut NullUi);
    assert!(!baseline.is_error, "{}", baseline.text);
    assert_eq!(
        agent.step_checks.evidence.latest_status(UNIT),
        Some(CheckStatus::Passed)
    );
    assert_eq!(agent.step_checks.evidence.latest_status(LINT), None);
}

#[test]
fn mixed_target_refusal_preserves_requested_identities_and_retries_only_those_checks() {
    let root = tempfile::tempdir().unwrap();
    let mut config = config();
    config.experimental.check_predictions = true;
    let mut agent = hermetic_agent(&config, root.path());
    let baseline = agent.verify_tool(&repro_args("bug", REPRO), &mut NullUi);
    assert!(!baseline.is_error, "{}", baseline.text);
    std::fs::write(root.path().join("probe.py"), "print('ok')\n").unwrap();
    let revision = agent.step_checks.revision();
    let evidence = agent.step_checks.evidence.snapshot(revision);
    let failures = agent.step_checks.failed_checks.clone();
    let observed = agent.verifications.len();

    let refused = agent.verify_tool(
        &json!({"targets":["missing.py::test_widget", "bug", "unit", "./probe.py", "cargo test widget"], "expect":"pass"}),
        &mut NullUi,
    );
    assert!(refused.is_error, "{}", refused.text);
    assert!(refused.text.contains("missing.py::test_widget"));
    assert_eq!(agent.step_checks.revision(), revision);
    assert_eq!(agent.step_checks.evidence.snapshot(revision), evidence);
    assert_eq!(agent.step_checks.failed_checks, failures);
    assert_eq!(agent.verifications.len(), observed);
    let data = refused.data.expect("structured selection refusal");
    assert_eq!(data["results"], json!([]));
    assert!(data.get("prediction").is_none());
    assert_eq!(
        data["recognized_targets"],
        json!([
            {"target":"bug","check":"repro: bug"},
            {"target":"unit","check":"unit"},
            {"target":"./probe.py","check":"verify: ./probe.py (exit status only)"}
        ])
    );
    let unresolved = data["unresolved_targets"].as_array().unwrap();
    assert_eq!(unresolved.len(), 2);
    assert_eq!(unresolved[0]["target"], "missing.py::test_widget");
    assert_eq!(unresolved[1]["target"], "cargo test widget");
    assert!(
        unresolved[1]["reason"]
            .as_str()
            .unwrap()
            .contains("looks like a shell command")
    );
    let retry = &data["retry_args"];
    assert_eq!(
        retry,
        &json!({"targets":["bug","unit","./probe.py"],"expect":"pass"})
    );
    assert!(
        refused.text.contains(&retry.to_string()),
        "{}",
        refused.text
    );

    std::fs::write(root.path().join("fixed"), "").unwrap();
    let rerun = agent.verify_tool(retry, &mut NullUi);
    assert!(!rerun.is_error, "{}", rerun.text);
    let data = rerun.data.unwrap();
    let results = data["results"].as_array().unwrap();
    assert_eq!(
        results
            .iter()
            .map(|result| result["name"].as_str().unwrap())
            .collect::<Vec<_>>(),
        [
            "repro: bug",
            "unit",
            "verify: ./probe.py (exit status only)"
        ]
    );
    assert!(
        results
            .iter()
            .all(|result| result["ran"] == true && result["status"] == "passed")
    );
    assert!(agent.step_checks.failed_checks.is_empty());
}

#[test]
fn refusal_offers_no_retry_that_broadens_selection_or_registers_a_repro() {
    let root = tempfile::tempdir().unwrap();
    let config = config();
    let mut agent = hermetic_agent(&config, root.path());
    for (args, recognized, retry) in [
        (json!({"targets":["missing"]}), json!([]), None),
        (
            json!({"targets":["failed","missing"]}),
            json!([{"target":"failed","check":null}]),
            None,
        ),
        (
            json!({"targets":["lint","missing","failed"]}),
            json!([{"target":"lint","check":"lint"}, {"target":"failed","check":null}]),
            Some(json!({"targets":["lint","failed"]})),
        ),
        (
            json!({"targets":["bug","missing","unit"],"repro":{"name":"bug","command":REPRO}}),
            json!([{"target":"bug","check":"repro: bug"}, {"target":"unit","check":"unit"}]),
            None,
        ),
    ] {
        let refused = agent.verify_tool(&args, &mut NullUi);
        assert!(refused.is_error, "{}", refused.text);
        let data = refused.data.expect("structured selection refusal");
        assert_eq!(data["recognized_targets"], recognized);
        assert_eq!(data.get("retry_args"), retry.as_ref());
        assert!(agent.verifications.is_empty());
        assert!(agent.step_checks.evidence.repros().is_empty());
    }
}

/// `targets: []` is the omitted selection, not an error: before any change both run nothing,
/// report the same selection and record no pass or prediction.
#[test]
fn empty_targets_mean_the_gate_selection_and_cannot_report_a_pass_or_a_prediction() {
    let root = tempfile::tempdir().unwrap();
    let mut config = config();
    config.experimental.check_predictions = true;
    let mut agent = hermetic_agent(&config, root.path());
    let before = agent
        .step_checks
        .evidence
        .snapshot(agent.step_checks.revision());
    let empty = agent.verify_tool(&json!({"targets":[], "expect":"pass"}), &mut NullUi);
    let omitted = agent.verify_tool(&json!({"expect":"pass"}), &mut NullUi);
    assert_eq!(empty.text, omitted.text);
    assert_eq!(empty.is_error, omitted.is_error);
    assert!(empty.text.contains("runs nothing"), "{}", empty.text);
    assert!(
        empty
            .data
            .as_ref()
            .is_none_or(|data| data.get("prediction").is_none()),
        "no execution or prediction occurred: {:?}",
        empty.data
    );
    assert_eq!(
        agent
            .step_checks
            .evidence
            .snapshot(agent.step_checks.revision()),
        before
    );
}

#[test]
fn no_applicable_checks_points_to_artifact_acceptance_without_claiming_a_pass() {
    for mutations in [0, 1] {
        let root = tempfile::tempdir().unwrap();
        let config = Config::default();
        let mut agent = hermetic_agent(&config, root.path());
        agent.step_checks.mutations = mutations;
        let before = agent
            .step_checks
            .evidence
            .snapshot(agent.step_checks.revision());
        let out = agent.verify_tool(&json!({}), &mut NullUi);
        assert!(!out.is_error, "{}", out.text);
        assert!(
            out.text.contains("nothing ran; this is not a pass"),
            "{}",
            out.text
        );
        assert!(
            out.text.contains("acceptance: {name, command}"),
            "{}",
            out.text
        );
        assert!(
            out.text.contains("Do not repeat an unchanged verify"),
            "{}",
            out.text
        );
        let data = out.data.as_ref().unwrap();
        assert_eq!(data["scope"]["applicable_checks"], 0);
        assert_eq!(data["results"], json!([]));
        assert_eq!(
            agent
                .step_checks
                .evidence
                .snapshot(agent.step_checks.revision()),
            before,
            "guidance must not create verification evidence"
        );
    }
}

#[test]
fn standalone_artifact_acceptance_checks_actual_format_and_constraints() {
    let command = "awk -F, 'NR == 1 { if ($0 != \"name,count\") exit 1; next } { if (NF != 2 || $1 != \"widget\" || $2 !~ /^[0-9]+$/ || $2 < 1 || $2 > 5) exit 1 } END { if (NR != 2) exit 1 }' report.csv || { echo 'assertion failed: report format or count constraint'; exit 1; }";
    for (content, expected) in [
        ("name,count\nwidget,3\n", "passed"),
        ("name;count\nwidget;3\n", "code_failed"),
        ("name,count\nwidget,9\n", "code_failed"),
    ] {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("report.csv"), content).unwrap();
        let config = Config::default();
        let mut agent = hermetic_agent(&config, root.path());
        agent.step_checks.mutations = 1;
        let empty = agent.verify_tool(&json!({}), &mut NullUi);
        assert_eq!(empty.data.as_ref().unwrap()["results"], json!([]));
        assert_eq!(agent.step_checks.evidence.latest_status(command), None);

        let out = agent.verify_tool(
            &json!({"acceptance":{"name":"report format and count","command":command}}),
            &mut NullUi,
        );
        assert_eq!(out.is_error, expected != "passed", "{}", out.text);
        let data = out.data.as_ref().unwrap();
        assert_eq!(data["origin"], "model_registered");
        assert_eq!(data["results"].as_array().unwrap().len(), 1);
        assert_eq!(data["results"][0]["status"], expected, "{}", out.text);
        assert_eq!(data["results"][0]["ran"], true);
        assert_eq!(
            agent
                .step_checks
                .evidence
                .current_status(command, agent.step_checks.revision()),
            expected
        );
        assert!(agent.config.verification.commands.is_empty());
    }
}

#[test]
fn empty_check_selection_still_runs_an_explicit_reproduction() {
    let root = tempfile::tempdir().unwrap();
    let config = Config::default();
    let mut agent = hermetic_agent(&config, root.path());
    let mut args = repro_args("bug", REPRO);
    args["targets"] = json!([]);
    let out = agent.verify_tool(&args, &mut NullUi);
    let results = out.data.as_ref().unwrap()["results"].as_array().unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0]["command"], REPRO);
    assert_eq!(results[0]["status"], "code_failed");
    assert_eq!(results[0]["ran"], true);
    assert!(agent.step_checks.failed);
}

#[test]
fn predictions_are_offered_only_under_the_flag_and_mismatches_are_reported() {
    assert!(
        schema(false)
            .pointer("/function/parameters/properties/expect")
            .is_none()
    );
    assert!(
        schema(true)
            .pointer("/function/parameters/properties/expect")
            .is_some()
    );
    let root = tempfile::tempdir().unwrap();
    let mut config = config();
    config
        .verification
        .commands
        .retain(|check| check.name == "unit");
    // Off: the argument is inert.
    let mut agent = hermetic_agent(&config, root.path());
    agent.step_checks.mutations = 1;
    let off = agent.verify_tool(&json!({"expect":"fail"}), &mut NullUi);
    assert!(off.data.as_ref().unwrap().get("prediction").is_none());
    assert!(!off.text.contains("Prediction mismatch"), "{}", off.text);

    let mut config = config.clone();
    config.experimental.check_predictions = true;
    let mut agent = hermetic_agent(&config, root.path());
    agent.step_checks.mutations = 1;
    let invalid = agent.verify_tool(&json!({"expect":"maybe"}), &mut NullUi);
    assert!(invalid.is_error);
    let missed = agent.verify_tool(&json!({"targets":["unit"],"expect":"fail"}), &mut NullUi);
    assert!(!missed.is_error, "the check itself passed");
    assert_eq!(
        missed.data.as_ref().unwrap()["prediction"],
        json!({"expected":"fail","observed":"pass","matched":false})
    );
    assert!(
        missed
            .text
            .contains("Prediction mismatch: expected fail, observed pass")
    );
    let matched = agent.verify_tool(&json!({"targets":["unit"],"expect":"pass"}), &mut NullUi);
    assert_eq!(
        matched.data.as_ref().unwrap()["prediction"]["matched"],
        true
    );
    assert!(!matched.text.contains("Prediction mismatch"));
}

#[test]
fn check_is_offered_by_default_and_on_the_small_tier_and_revert_edit_stays_loadable() {
    use crate::agent::run::tool_exposure::default_offer_tests::with_agent;
    for overlay in ["", "context_window=16384"] {
        with_agent(overlay, |agent| {
            let offered = agent.offered();
            assert!(
                offered.iter().any(|name| name == NAME),
                "{overlay}: {offered:?}"
            );
            assert!(
                !offered.iter().any(|name| name == "revert_edit"),
                "{overlay}: {offered:?}"
            );
            assert!(agent.catalog().iter().any(|name| name == "revert_edit"));
            assert!(agent.schemas(&offered).is_ok());
        });
    }
    with_agent("[verification]\nenabled=false", |agent| {
        assert!(!agent.catalog().iter().any(|name| name == NAME));
    });
}

const REPRO: &str = "test -f fixed || { echo 'assertion failed: bug present'; exit 1; }";

fn repro_args(name: &str, command: &str) -> Value {
    json!({"repro":{"name":name,"command":command}})
}

#[test]
fn failed_selector_reruns_a_reproduction_even_after_a_matching_shell_pass() {
    for repaired in [true, false] {
        let root = tempfile::tempdir().unwrap();
        let mut config = Config::default();
        config.verification.automatic_checks = false;
        let mut agent = hermetic_agent(&config, root.path());
        agent.step_checks.mutations = 1;
        let first = agent.verify_tool(&repro_args("bug", REPRO), &mut NullUi);
        assert!(
            first.text.contains("code_failed: repro: bug"),
            "{}",
            first.text
        );

        let fixed = root.path().join("fixed");
        std::fs::write(&fixed, "").unwrap();
        agent.step_checks.mutations += 1;
        agent.step_checks.evidence.observe(
            REPRO,
            "shell-run",
            CheckStatus::Passed,
            agent.step_checks.revision(),
            false,
        );
        if !repaired {
            std::fs::remove_file(fixed).unwrap();
        }
        agent.step_checks.mutations += 1;
        agent.hermetic = false;
        let blocker = agent.completion_blockers().unwrap_err();
        assert!(blocker.contains("repro: bug"), "{blocker}");
        agent.hermetic = true;

        let rerun = agent.verify_tool(&json!({"targets":["failed"]}), &mut NullUi);
        assert_eq!(
            rerun.data.as_ref().map(|data| &data["results"][0]["name"]),
            Some(&json!("repro: bug")),
            "{}",
            rerun.text
        );
        assert_eq!(rerun.is_error, !repaired, "{}", rerun.text);
        agent.hermetic = false;
        assert_eq!(agent.completion_blockers().is_ok(), repaired);
        let revision = agent.step_checks.revision();
        assert_eq!(
            agent.step_checks.evidence.passing_behavioral(revision),
            usize::from(repaired)
        );
    }
}

#[test]
fn a_registered_reproduction_earns_behavioral_credit_only_after_fail_then_fix() {
    let root = tempfile::tempdir().unwrap();
    let config = Config::default();
    let mut agent = hermetic_agent(&config, root.path());
    // Registration runs it at once, even before any change: this is the pre-fix observation.
    let first = agent.verify_tool(&repro_args("bug", REPRO), &mut NullUi);
    assert!(!first.is_error, "{}", first.text);
    assert!(first.text.contains("failed as expected"), "{}", first.text);
    assert!(
        first.text.contains("code_failed: repro: bug"),
        "{}",
        first.text
    );
    assert!(first.text.contains("reproduces the bug"), "{}", first.text);
    assert_eq!(
        first.data.as_ref().unwrap()["results"][0]["reproduction"],
        "not_passing"
    );
    // The completion gate now selects it like any other check, and retains its failure.
    assert!(
        agent
            .current_focused_checks()
            .iter()
            .any(|check| check.name == "repro: bug" && check.command == REPRO)
    );
    assert!(agent.step_checks.failed);

    // Rerunning with no change is not a fix, even if it now passes.
    std::fs::write(root.path().join("fixed"), "").unwrap();
    let unchanged = agent.verify_tool(&json!({"targets":["repro: bug"]}), &mut NullUi);
    assert!(!unchanged.is_error, "{}", unchanged.text);
    assert!(
        unchanged.text.contains("no behavioral credit"),
        "{}",
        unchanged.text
    );
    let revision = agent.step_checks.revision();
    assert_eq!(agent.step_checks.evidence.passing_behavioral(revision), 0);

    // A change after the failure, then a pass at the final revision, earns credit.
    std::fs::remove_file(root.path().join("fixed")).unwrap();
    agent.verify_tool(&json!({"targets":["repro: bug"]}), &mut NullUi);
    std::fs::write(root.path().join("fixed"), "").unwrap();
    agent.step_checks.mutations += 1;
    let fixed = agent.verify_tool(&json!({"targets":["failed"]}), &mut NullUi);
    assert!(!fixed.is_error, "{}", fixed.text);
    assert!(fixed.text.contains("passes now"), "{}", fixed.text);
    let revision = agent.step_checks.revision();
    assert_eq!(agent.step_checks.evidence.passing_behavioral(revision), 1);
    let evidence = agent.completion_evidence(TurnOutcome::Completed);
    assert_eq!(evidence["checks"]["passing_behavioral_checks"], 1);
    assert_eq!(evidence["checks"]["reproductions"][0]["state"], "fixed");
    assert!(!agent.step_checks.failed);

    // A later edit makes the pass stale and withholds the credit until a fresh run.
    agent.step_checks.mutations += 1;
    let revision = agent.step_checks.revision();
    assert_eq!(agent.step_checks.evidence.passing_behavioral(revision), 0);
    assert_eq!(
        agent.completion_evidence(TurnOutcome::Completed)["checks"]["reproductions"][0]["state"],
        "stale"
    );
}

#[test]
fn a_fresh_reproduction_failing_as_expected_is_not_an_error_but_stays_an_obligation() {
    let root = tempfile::tempdir().unwrap();
    let config = Config::default();
    let mut agent = hermetic_agent(&config, root.path());
    let out = agent.verify_tool(&repro_args("bug", REPRO), &mut NullUi);
    assert!(!out.is_error, "{}", out.text);
    assert!(out.text.contains("failed as expected"), "{}", out.text);
    assert!(out.text.contains("code_failed: repro: bug"), "{}", out.text);
    let result = &out.data.as_ref().unwrap()["results"][0];
    assert_eq!(result["status"], "code_failed");
    assert_eq!(result["registration"], "failed_as_expected");
    // Gate semantics are unchanged: the failure is retained and the reproduction stays selected.
    assert!(agent.step_checks.failed);
    assert!(agent.step_checks.reproduced);
    assert!(
        agent
            .current_focused_checks()
            .iter()
            .any(|check| check.name == "repro: bug")
    );
}

#[test]
fn failures_other_than_a_fresh_reproductions_first_failure_keep_the_error_status() {
    // A configured check failing in the same call is a real failure.
    let root = tempfile::tempdir().unwrap();
    let config = config();
    let mut agent = hermetic_agent(&config, root.path());
    let mut args = repro_args("bug", REPRO);
    args["targets"] = json!(["lint"]);
    let out = agent.verify_tool(&args, &mut NullUi);
    assert!(out.is_error, "{}", out.text);
    assert!(out.text.contains("code_failed: lint"), "{}", out.text);
    assert!(!out.text.contains("failed as expected"), "{}", out.text);

    // A reproduction registered after a change is not a pre-fix observation.
    let root = tempfile::tempdir().unwrap();
    let config = Config::default();
    let mut agent = hermetic_agent(&config, root.path());
    agent.step_checks.mutations = 1;
    let out = agent.verify_tool(&repro_args("bug", REPRO), &mut NullUi);
    assert!(out.is_error, "{}", out.text);
    assert!(!out.text.contains("failed as expected"), "{}", out.text);

    // Rerunning a registered reproduction that still fails is an error.
    let root = tempfile::tempdir().unwrap();
    let mut agent = hermetic_agent(&config, root.path());
    let first = agent.verify_tool(&repro_args("bug", REPRO), &mut NullUi);
    assert!(!first.is_error, "{}", first.text);
    let rerun = agent.verify_tool(&json!({"targets":["repro: bug"]}), &mut NullUi);
    assert!(rerun.is_error, "{}", rerun.text);
    assert!(!rerun.text.contains("failed as expected"), "{}", rerun.text);

    // A reproduction that passed after a fix and now fails again is a regression.
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("fixed"), "").unwrap();
    let mut agent = hermetic_agent(&config, root.path());
    agent.step_checks.mutations = 1;
    let passed = agent.verify_tool(&repro_args("bug", REPRO), &mut NullUi);
    assert!(!passed.is_error, "{}", passed.text);
    std::fs::remove_file(root.path().join("fixed")).unwrap();
    let regressed = agent.verify_tool(&json!({"targets":["repro: bug"]}), &mut NullUi);
    assert!(regressed.is_error, "{}", regressed.text);
    assert!(
        !regressed.text.contains("failed as expected"),
        "{}",
        regressed.text
    );
}

#[test]
fn a_reproduction_that_never_failed_is_reported_and_earns_no_behavioral_credit() {
    let root = tempfile::tempdir().unwrap();
    let config = Config::default();
    let mut agent = hermetic_agent(&config, root.path());
    agent.step_checks.mutations = 1;
    let out = agent.verify_tool(&repro_args("bug", "echo fine"), &mut NullUi);
    assert!(!out.is_error, "{}", out.text);
    assert!(out.text.contains("passed: repro: bug"), "{}", out.text);
    assert!(out.text.contains("not shown to reproduce"), "{}", out.text);
    assert!(out.text.contains("Post-fix check passed"), "{}", out.text);
    let result = &out.data.as_ref().unwrap()["results"][0];
    assert_eq!(result["status"], "passed");
    assert_eq!(result["ran"], true);
    assert_eq!(result["reproduction"], "not_shown_to_reproduce");
    let revision = agent.step_checks.revision();
    assert_eq!(agent.step_checks.evidence.passing_behavioral(revision), 0);
    let evidence = agent.completion_evidence(TurnOutcome::Completed);
    assert_eq!(
        evidence["checks"]["reproductions"][0]["state"],
        "not_shown_to_reproduce"
    );
    // Like any observed check it still counts as a current passing check.
    assert_eq!(evidence["checks"]["passing_checks"], 1);
}

#[test]
fn a_reproduction_that_passes_before_any_change_is_refused_and_not_rerun_by_the_gate() {
    let root = tempfile::tempdir().unwrap();
    let config = Config::default();
    let mut agent = hermetic_agent(&config, root.path());
    // Inverted exit logic: passes while the bug is present, so the gate would fail it once fixed.
    let out = agent.verify_tool(&repro_args("inverted", "echo bug present"), &mut NullUi);
    assert!(out.is_error, "{}", out.text);
    assert!(
        out.text
            .contains("Not registered: repro: inverted passed before any change"),
        "{}",
        out.text
    );
    assert_eq!(
        out.data.as_ref().unwrap()["results"][0]["registration"],
        "refused"
    );
    assert_eq!(out.data.as_ref().unwrap()["scope"]["applicable_checks"], 0);
    assert_eq!(out.data.as_ref().unwrap()["scope"]["pending_count"], 0);
    assert!(agent.step_checks.evidence.repros().is_empty());
    assert!(!agent.step_checks.failed);
    assert!(
        !agent
            .current_focused_checks()
            .iter()
            .any(|check| check.name.starts_with("repro: "))
    );
    // A corrected command that fails before the fix registers normally.
    let corrected = agent.verify_tool(&repro_args("inverted", REPRO), &mut NullUi);
    assert!(
        corrected.text.contains("reproduces the bug"),
        "{}",
        corrected.text
    );
    assert_eq!(agent.step_checks.evidence.repros().len(), 1);
}

#[test]
fn invalid_reproduction_selection_preserves_registration_and_failed_evidence() {
    for replace_existing in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let config = Config::default();
        let mut agent = hermetic_agent(&config, root.path());
        if replace_existing {
            let first = agent.verify_tool(&repro_args("bug", REPRO), &mut NullUi);
            assert!(!first.is_error, "{}", first.text);
            assert!(agent.step_checks.failed);
        }
        let before = agent
            .step_checks
            .evidence
            .snapshot(agent.step_checks.revision());
        let failures = agent.step_checks.failed_checks.clone();
        let mut args = repro_args("bug", "touch unexpected");
        args["targets"] = json!(["missing"]);
        let refused = agent.verify_tool(&args, &mut NullUi);
        assert!(refused.is_error, "{}", refused.text);
        assert!(refused.text.contains("not run:"), "{}", refused.text);
        assert_eq!(
            agent
                .step_checks
                .evidence
                .snapshot(agent.step_checks.revision()),
            before,
            "invalid selection must not register or replace a reproduction"
        );
        assert_eq!(agent.step_checks.failed_checks, failures);
        assert_eq!(agent.step_checks.failed, replace_existing);
        assert!(!root.path().join("unexpected").exists());
        assert_eq!(
            agent
                .current_focused_checks()
                .iter()
                .any(|check| check.command == REPRO),
            replace_existing,
            "the final gate must retain the original failed reproduction"
        );
    }
}

#[test]
fn failed_only_reproduction_registration_is_refused_without_changing_evidence() {
    for replace_existing in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let config = Config::default();
        let mut agent = hermetic_agent(&config, root.path());
        if replace_existing {
            let first = agent.verify_tool(&repro_args("bug", REPRO), &mut NullUi);
            assert!(!first.is_error, "{}", first.text);
        }
        let before = agent
            .step_checks
            .evidence
            .snapshot(agent.step_checks.revision());
        let failures = agent.step_checks.failed_checks.clone();
        let mut args = repro_args("bug", "touch unexpected");
        args["targets"] = json!(["failed"]);
        let refused = agent.verify_tool(&args, &mut NullUi);
        assert!(refused.is_error, "{}", refused.text);
        assert!(refused.text.contains("`failed`"), "{}", refused.text);
        assert_eq!(
            agent
                .step_checks
                .evidence
                .snapshot(agent.step_checks.revision()),
            before
        );
        assert_eq!(agent.step_checks.failed_checks, failures);
        assert_eq!(agent.step_checks.failed, replace_existing);
        assert!(!root.path().join("unexpected").exists());
    }
}

#[test]
fn explicit_selection_runs_a_replacement_and_other_named_checks() {
    let root = tempfile::tempdir().unwrap();
    let mut config = config();
    config
        .verification
        .commands
        .retain(|check| check.name == "unit");
    let mut agent = hermetic_agent(&config, root.path());
    let first = agent.verify_tool(&repro_args("bug", REPRO), &mut NullUi);
    assert!(!first.is_error, "{}", first.text);
    let replacement = "echo 'replacement.rs:1: error: bug remains'; exit 1";
    let mut args = repro_args("bug", replacement);
    args["targets"] = json!(["unit", "repro: bug"]);
    let result = agent.verify_tool(&args, &mut NullUi);
    let results = result.data.as_ref().unwrap()["results"].as_array().unwrap();
    assert_eq!(results.len(), 2, "{}", result.text);
    assert!(
        results
            .iter()
            .any(|check| check["command"] == UNIT && check["status"] == "passed")
    );
    assert!(
        results
            .iter()
            .any(|check| check["command"] == replacement && check["status"] == "code_failed")
    );
    assert_eq!(agent.step_checks.evidence.latest_status(REPRO), None);
    assert!(agent.step_checks.failed);
    assert_eq!(agent.step_checks.failed_checks.len(), 1);
    assert_eq!(agent.step_checks.failed_checks[0].command, replacement);
    assert!(
        !agent
            .current_focused_checks()
            .iter()
            .any(|check| check.command == REPRO)
    );
}

#[test]
fn reproductions_are_capped_validated_and_cannot_relabel_selected_checks() {
    let root = tempfile::tempdir().unwrap();
    let config = config();
    let mut agent = hermetic_agent(&config, root.path());
    agent.step_checks.mutations = 1;
    for index in 0..MAX_REPROS {
        // Naming only the reproduction keeps the run to it; lint fails in this fixture.
        let mut args = repro_args(&format!("r{index}"), &format!("echo {index}"));
        args["targets"] = json!([format!("repro: r{index}")]);
        let out = agent.verify_tool(&args, &mut NullUi);
        assert!(!out.is_error, "{}", out.text);
    }
    let over = agent.verify_tool(&repro_args("extra", "echo extra"), &mut NullUi);
    assert!(over.is_error);
    assert!(over.text.contains("at most 4"), "{}", over.text);
    // Reusing a name replaces it within the cap.
    let mut args = repro_args("r0", "echo replaced");
    args["targets"] = json!(["repro: r0"]);
    let replaced = agent.verify_tool(&args, &mut NullUi);
    assert!(!replaced.is_error, "{}", replaced.text);
    assert!(agent.step_checks.evidence.is_repro("echo replaced"));
    assert!(!agent.step_checks.evidence.is_repro("echo 0"));
    assert_eq!(agent.step_checks.evidence.repros().len(), MAX_REPROS);
    // Names are prefixed `repro: `, so only the command can collide with a selected check.
    for (args, expected) in [
        (repro_args("mine", UNIT), "already a selected check"),
        (
            repro_args("dup", "echo 1"),
            "already registered as repro: r1",
        ),
        (repro_args("", "echo x"), "repro.name"),
        (repro_args("x", "  "), "repro.command"),
    ] {
        let out = agent.verify_tool(&args, &mut NullUi);
        assert!(out.is_error, "{args}");
        assert!(out.text.contains(expected), "{args}: {}", out.text);
    }
    // Registration is turn state: a new turn's StepChecks starts without any.
    agent.step_checks = StepChecks::default();
    assert!(agent.step_checks.evidence.repros().is_empty());
    assert!(
        !agent
            .current_focused_checks()
            .iter()
            .any(|check| check.name.starts_with("repro: "))
    );
}

#[test]
fn reproductions_take_the_shell_approval_path_not_the_generated_check_boundary() {
    use crate::agent::safety::approval::{Effect, PermissionRule};
    use crate::config::types::Approval;
    let root = tempfile::tempdir().unwrap();
    let config = Config::default();
    let mut agent = hermetic_agent(&config, root.path());
    agent.hermetic = false;
    agent.step_checks.mutations = 1;
    let marker = root.path().join("ran");
    // A generated check runs unprompted under Ask; a reproduction asks, and NullUi refuses.
    agent.set_approval(Approval::Ask);
    let asked = agent.verify_tool(&repro_args("bug", "touch ran"), &mut NullUi);
    assert!(asked.is_error);
    assert_eq!(asked.data.as_ref().unwrap()["results"][0]["ran"], false);
    assert_eq!(asked.data.as_ref().unwrap()["counts"]["failed"], 0);
    assert_eq!(asked.data.as_ref().unwrap()["counts"]["unverified"], 1);
    assert!(
        asked.text.contains("permission_denied: repro: bug"),
        "{}",
        asked.text
    );
    assert!(!marker.exists());
    // Write mode: like bash, a non-destructive workspace command runs without a prompt.
    agent.set_approval(Approval::Write);
    let ran = agent.verify_tool(&json!({"targets":["repro: bug"]}), &mut NullUi);
    assert!(!ran.is_error, "{}", ran.text);
    assert_eq!(ran.data.as_ref().unwrap()["results"][0]["ran"], true);
    assert!(marker.exists());
    // Its run is an opaque, disclosed shell effect and stales earlier evidence.
    assert_eq!(agent.step_checks.effects.uncheckpointed_shell_commands, 1);
    assert!(!agent.step_checks.uncheckpointed_pending());
    assert_eq!(agent.step_checks.revision(), [1, 1, 0]);
    // Deny rules and read-only mode hold.
    std::fs::remove_file(&marker).unwrap();
    agent.always.push(PermissionRule {
        effect: Effect::Deny,
        tool: "bash".into(),
        command_prefix: vec!["touch".into()],
        paths: vec![],
    });
    let denied = agent.verify_tool(&json!({"targets":["repro: bug"]}), &mut NullUi);
    assert!(denied.text.contains("permission_denied"), "{}", denied.text);
    agent.always.clear();
    agent.set_approval(Approval::Readonly);
    let readonly = agent.verify_tool(&json!({"targets":["repro: bug"]}), &mut NullUi);
    assert!(
        readonly.text.contains("permission_denied"),
        "{}",
        readonly.text
    );
    assert!(!marker.exists());
    // Permission denials are not code failures, so the reproduction is still not shown.
    let revision = agent.step_checks.revision();
    assert_eq!(
        agent
            .step_checks
            .evidence
            .repro_state("touch ran", revision),
        crate::agent::verify::evidence::ReproState::NotShownToReproduce
    );
}

#[test]
fn mutating_reproduction_stales_required_checks_and_delivered_visual_evidence() {
    let root = tempfile::tempdir().unwrap();
    let mut config = config();
    config.verification.requirements.insert(
        "behavior".into(),
        crate::config::types::VerificationRequirement {
            checks: vec!["unit".into()],
            ..Default::default()
        },
    );
    let mut agent = hermetic_agent(&config, root.path());
    agent.step_checks.mutations = 1;
    let baseline = agent.verify_tool(&json!({"targets":["unit"]}), &mut NullUi);
    assert!(!baseline.is_error);
    agent.step_checks.record_checked();
    let before = agent.step_checks.revision();
    agent.step_checks.visual.require_rendered();
    agent.step_checks.visual.captured(before, true);
    agent.step_checks.visual.delivered();
    assert_eq!(agent.step_checks.visual.status(before), "observed");

    let mut args = repro_args("mutates", "printf changed > source.rs");
    args["targets"] = json!(["repro: mutates"]);
    let out = agent.verify_tool(&args, &mut NullUi);
    assert!(!out.is_error, "{}", out.text);
    assert_eq!(
        std::fs::read_to_string(root.path().join("source.rs")).unwrap(),
        "changed"
    );
    let after = agent.step_checks.revision();
    assert_ne!(after, before);
    assert_eq!(out.data.as_ref().unwrap()["revision"], json!(after));
    assert_eq!(
        agent.step_checks.evidence.current_status(UNIT, after),
        "stale"
    );
    assert_eq!(agent.step_checks.visual.status(after), "missing");
    assert!(!agent.step_checks.checks_current());
    let evidence = agent.completion_evidence(TurnOutcome::Completed);
    assert_eq!(evidence["checks"]["passing_behavioral_checks"], 0);
    assert_eq!(
        evidence["checks"]["latest"]["printf changed > source.rs"]["revision"],
        json!(after)
    );
}

#[test]
fn acceptance_labels_round_trip_and_opaque_helpers_precede_ordinary_evidence() {
    let root = tempfile::tempdir().unwrap();
    let config = config();
    let mut agent = hermetic_agent(&config, root.path());
    let command = "printf changed > source.rs";
    let out = agent.verify_tool(
        &json!({"acceptance":{"name":"acceptance: source ready","command":command}}),
        &mut NullUi,
    );
    assert!(!out.is_error, "{}", out.text);
    assert_eq!(
        out.data.unwrap()["results"][0]["name"],
        "acceptance: source ready"
    );
    let revision = agent.step_checks.revision();
    let duplicate = agent.verify_tool(
        &json!({"acceptance":{"name":"duplicate","command":command}}),
        &mut NullUi,
    );
    assert!(duplicate.is_error);
    assert_eq!(agent.step_checks.revision(), revision);
    for label in [
        "source ready",
        "acceptance: source ready",
        "acceptance:source ready",
    ] {
        let out = agent.verify_tool(&json!({"targets":["unit", label]}), &mut NullUi);
        assert!(!out.is_error, "{label}: {}", out.text);
        let data = out.data.unwrap();
        assert_eq!(data["results"][0]["command"], command);
        assert_eq!(data["results"][1]["command"], UNIT);
        assert_eq!(data["results"][1]["current_status"], "passed");
    }
    let refused = agent.verify_tool(&json!({"targets":["repro: source ready"]}), &mut NullUi);
    assert!(refused.is_error);
    assert_eq!(refused.data.unwrap()["results"], json!([]));
}

#[test]
fn registering_a_reproduction_after_a_change_runs_the_remaining_checks_in_the_same_call() {
    let root = tempfile::tempdir().unwrap();
    let mut config = Config::default();
    config
        .verification
        .commands
        .push(crate::config::types::VerificationCommand {
            name: "unit".into(),
            command: UNIT.into(),
            file_extensions: vec![],
            timeout_secs: 30,
        });
    let mut agent = hermetic_agent(&config, root.path());
    agent.step_checks.mutations = 1;
    // A benchmark run registered a repro, read "1 applicable check(s) lack a current pass" and
    // spent another request on a plain `check`. One call now covers both.
    let out = agent.verify_tool(&repro_args("bug", "echo fixed"), &mut NullUi);
    assert!(!out.is_error, "{}", out.text);
    assert!(out.text.contains("passed: unit"), "{}", out.text);
    assert!(out.text.contains("passed: repro: bug"), "{}", out.text);
    assert!(!out.text.contains("lack a current pass"), "{}", out.text);
    let revision = agent.step_checks.revision();
    assert_eq!(
        agent.step_checks.evidence.current_status(UNIT, revision),
        "passed"
    );
    // Before any change the reproduction still runs alone as a baseline.
    let mut fresh = hermetic_agent(&config, root.path());
    let baseline = fresh.verify_tool(&repro_args("bug", REPRO), &mut NullUi);
    assert!(!baseline.text.contains("passed: unit"), "{}", baseline.text);
}

#[test]
fn unsafe_reproduction_rerun_cannot_earn_its_own_fix_credit() {
    let root = tempfile::tempdir().unwrap();
    let config = Config::default();
    let mut agent = hermetic_agent(&config, root.path());
    let command = "if test -f ran; then exit 0; else touch ran; echo 'AssertionError: first run fails'; exit 1; fi";
    let first = agent.verify_tool(&repro_args("stateful", command), &mut NullUi);
    assert!(!first.is_error, "{}", first.text);
    assert_eq!(
        first.data.as_ref().unwrap()["results"][0]["reproduction"],
        "not_passing"
    );
    let rerun = agent.verify_tool(&json!({"targets":["repro: stateful"]}), &mut NullUi);
    assert!(!rerun.is_error, "{}", rerun.text);
    assert_eq!(
        rerun.data.as_ref().unwrap()["results"][0]["reproduction"],
        "not_shown_fixed"
    );
    assert_eq!(agent.step_checks.revision(), [0, 2, 0]);
    assert_eq!(rerun.data.as_ref().unwrap()["revision"], json!([0, 2, 0]));
    assert_eq!(
        agent
            .step_checks
            .evidence
            .passing_behavioral(agent.step_checks.revision()),
        0
    );
}

#[test]
fn a_reproduction_runs_first_and_its_short_name_selects_it() {
    let root = tempfile::tempdir().unwrap();
    let mut config = Config::default();
    config
        .verification
        .commands
        .push(crate::config::types::VerificationCommand {
            name: "unit".into(),
            command: UNIT.into(),
            file_extensions: vec![],
            timeout_secs: 30,
        });
    let mut agent = hermetic_agent(&config, root.path());
    agent.step_checks.mutations = 1;
    // An opaque reproduction advances the shell revision. Run after `unit`, it left that
    // check's pass reported as both "passed" and "stale" in the same receipt.
    let command = "if test -f ran; then exit 0; else touch ran; echo 'AssertionError: first run fails'; exit 1; fi";
    let first = agent.verify_tool(&repro_args("stateful", command), &mut NullUi);
    assert!(first.is_error, "{}", first.text);
    assert!(first.text.contains("passed: unit"), "{}", first.text);
    assert!(!first.text.contains("unit (stale)"), "{}", first.text);
    // The short name given at registration selects the reproduction, alone or with others.
    let rerun = agent.verify_tool(&json!({"targets":["stateful", "unit"]}), &mut NullUi);
    assert!(!rerun.is_error, "{}", rerun.text);
    let results = &rerun.data.as_ref().unwrap()["results"];
    assert_eq!(results[0]["name"], "repro: stateful");
    assert_eq!(results[1]["name"], "unit");
    assert!(
        !rerun.text.contains("lack a current pass"),
        "{}",
        rerun.text
    );
    let revision = agent.step_checks.revision();
    assert_eq!(
        agent.step_checks.evidence.current_status(UNIT, revision),
        "passed"
    );
    // Unknown names are still refused.
    let refused = agent.verify_tool(&json!({"targets":["missing"]}), &mut NullUi);
    assert!(refused.text.contains("not run:"), "{}", refused.text);
}

#[test]
fn a_top_level_command_is_refused_with_the_repro_contract_and_runs_nothing() {
    let root = tempfile::tempdir().unwrap();
    let config = Config::default();
    let mut agent = hermetic_agent(&config, root.path());
    let refused = agent.verify_tool(&json!({"command": REPRO}), &mut NullUi);
    assert!(refused.is_error, "{}", refused.text);
    assert!(refused.text.contains("repro"), "{}", refused.text);
    assert!(refused.text.contains("non-zero"), "{}", refused.text);
    // No reproduction was registered, so nothing was executed or recorded for this turn.
    assert!(agent.step_checks.evidence.repros().is_empty());
}

#[test]
fn a_repro_that_is_not_an_object_names_the_shape_error_and_runs_nothing() {
    let root = tempfile::tempdir().unwrap();
    let config = Config::default();
    let mut agent = hermetic_agent(&config, root.path());
    // A JSON-encoded repro with a surplus closing brace, as a model produced in a benchmark run.
    let malformed = format!("{}}}", json!({"name": "page_count", "command": REPRO}));
    for repro in [json!(malformed), json!(["page_count", REPRO])] {
        let refused = agent.verify_tool(&json!({ "repro": repro }), &mut NullUi);
        assert!(refused.is_error, "{}", refused.text);
        assert!(
            refused.text.starts_with("repro must be an object"),
            "{}",
            refused.text
        );
        assert!(!refused.text.contains("repro.name"), "{}", refused.text);
    }
    assert!(agent.step_checks.evidence.repros().is_empty());
}
