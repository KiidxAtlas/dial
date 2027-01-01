//! Behavioral failures, repairs and verified turn outcomes.
use super::*;

#[test]
fn behavioral_repairs_retain_failure_and_pass_without_marking_task_success() {
    if skip_without_sandbox() {
        return;
    }
    let command = "test \"$(cat value.txt)\" = fixed || { echo 'assertion failed: value is not fixed'; exit 1; }";
    let server = serve(vec![
        Reply::Call("shell", json!({"action":"run","command":command})),
        Reply::Call("read", json!({"path":"value.txt"})),
        Reply::Call("write", json!({"path":"value.txt","content":"fixed\n"})),
        Reply::Call("shell", json!({"action":"run","command":command})),
        Reply::Text("The declared behavioral check passes."),
    ]);
    let mut e = env(&server.url, "auto");
    e.config.verification.automatic_checks = true;
    e.config.verification.commands.push(VerificationCommand {
        name: "value_behavior".into(),
        command: command.into(),
        file_extensions: vec!["txt".into()],
        timeout_secs: 5,
    });
    e.config
        .verification
        .behavioral_checks
        .push("value_behavior".into());
    std::fs::write(e.project.path().join("value.txt"), "broken\n").unwrap();
    let store = Store::open(&e.layout.state_dir, "scripted", "coding", &e.config.harness).unwrap();
    let mut a = agent_with(&e, Some(&store), Arc::new(AtomicBool::new(false)));
    a.turn("Fix the value", &mut Recorder::default()).unwrap();
    let records = store
        .recent_executable_repairs(
            &e.project.path().canonicalize().unwrap().to_string_lossy(),
            10,
        )
        .unwrap();
    assert_eq!(records.len(), 1, "{records:?}");
    let record = &records[0].1;
    assert_eq!(record["kind"], "behavioral");
    assert_eq!(record["before"]["exit_code"], 1);
    assert_eq!(record["after"]["exit_code"], 0);
    assert_ne!(
        record["changes"][0]["before_sha256"],
        record["changes"][0]["after_sha256"]
    );
    let before_ref = record["changes"][0]["before_ref"].as_str().unwrap();
    let artifacts =
        dial::storage::artifact::ArtifactStore::new(&e.layout.state_dir.join("artifacts")).unwrap();
    assert!(
        artifacts
            .retrieve(before_ref, 1, 10)
            .unwrap()
            .contains("1:broken\n")
    );
}

#[test]
fn harness_records_behavioral_failure_before_the_model_edits() {
    if skip_without_sandbox() {
        return;
    }
    let command = "test \"$(cat value.txt)\" = fixed || { echo 'assertion failed: value is not fixed'; exit 1; }";
    let server = serve(vec![
        Reply::Call("read", json!({"path":"value.txt"})),
        Reply::Call("write", json!({"path":"value.txt","content":"fixed\n"})),
        Reply::Text("Fixed."),
    ]);
    let mut e = env(&server.url, "auto");
    e.config.verification.automatic_checks = true;
    e.config.verification.commands.push(VerificationCommand {
        name: "behavior".into(),
        command: command.into(),
        file_extensions: vec!["txt".into()],
        timeout_secs: 60,
    });
    e.config
        .verification
        .behavioral_checks
        .push("behavior".into());
    std::fs::write(e.project.path().join("value.txt"), "broken\n").unwrap();
    let store = Store::open(&e.layout.state_dir, "scripted", "coding", &e.config.harness).unwrap();
    let mut a = agent_with(&e, Some(&store), Arc::new(AtomicBool::new(false)));
    a.turn("Fix the value", &mut Recorder::default()).unwrap();
    assert!(
        server.requests.lock()[0]["messages"]
            .to_string()
            .contains("failures predate this turn")
    );
    let records = store
        .recent_executable_repairs(
            &e.project.path().canonicalize().unwrap().to_string_lossy(),
            10,
        )
        .unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].1["before"]["exit_code"], 1);
    assert_eq!(records[0].1["after"]["exit_code"], 0);
}

#[test]
fn finish_cannot_accept_or_reuse_failed_behavioral_verification() {
    let server = serve(vec![
        Reply::Call("write", json!({"path":"value.txt","content":"broken"})),
        Reply::Call(
            "plan",
            json!({"action":"finish","outcome":"completed","summary":"Fixed"}),
        ),
        Reply::Call(
            "plan",
            json!({"action":"finish","outcome":"completed","summary":"Fixed"}),
        ),
    ]);
    let mut e = env(&server.url, "auto");
    e.config.verification.automatic_checks = true;
    e.config.verification.commands.push(VerificationCommand {
        name: "value_behavior".into(),
        command: "test \"$(cat value.txt)\" = fixed || { echo 'assertion failed: value is not fixed'; exit 1; }".into(),
        file_extensions: vec!["txt".into()],
        timeout_secs: 5,
    });
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let report = a.turn("Fix the value", &mut Recorder::default()).unwrap();
    assert_eq!(report.outcome, TurnOutcome::Failed);
    let requests = server.requests.lock();
    assert_eq!(requests.len(), 3);
    assert!(
        requests[2]["messages"]
            .to_string()
            .contains("focused verification failed")
    );
    drop(requests);
    assert!(
        a.session().control_state()["reliability"]["automatic_failing_checks"]
            .as_u64()
            .unwrap()
            > 0
    );
}

fn behavioral_outcome_turn(
    content: &str,
    check_passes: bool,
) -> (Store, Scripted, Option<dial::agent::TurnReport>) {
    let command = "test \"$(cat value.txt)\" = fixed";
    let server = serve(vec![
        Reply::Call("read", json!({"path":"value.txt"})),
        Reply::Call("write", json!({"path":"value.txt","content":content})),
        Reply::Text(if check_passes {
            "Fixed and the behavioral check passes."
        } else {
            "Done."
        }),
    ]);
    let mut e = env(&server.url, "auto");
    e.config.verification.automatic_checks = true;
    e.config.verification.commands.push(VerificationCommand {
        name: "value_behavior".into(),
        command: command.into(),
        file_extensions: vec!["txt".into()],
        timeout_secs: 5,
    });
    e.config
        .verification
        .behavioral_checks
        .push("value_behavior".into());
    std::fs::write(e.project.path().join("value.txt"), "broken\n").unwrap();
    let store = Store::open(&e.layout.state_dir, "scripted", "coding", &e.config.harness).unwrap();
    let mut a = agent_with(&e, Some(&store), Arc::new(AtomicBool::new(false)));
    let report = a.turn("Fix the value", &mut Recorder::default()).ok();
    drop(a);
    (store, server, report)
}

#[test]
fn clean_turn_with_passing_behavioral_check_records_a_verified_outcome() {
    if skip_without_sandbox() {
        return;
    }
    let (store, _server, report) = behavioral_outcome_turn("fixed\n", true);
    assert_eq!(report.map(|r| r.outcome), Some(TurnOutcome::Completed));
    assert_eq!(store.verified_live_turns().unwrap(), 1);
}

#[test]
fn turn_with_failing_behavioral_check_records_no_verified_outcome() {
    if skip_without_sandbox() {
        return;
    }
    let (store, _server, _report) = behavioral_outcome_turn("broken\n", false);
    assert_eq!(store.verified_live_turns().unwrap(), 0);
}
