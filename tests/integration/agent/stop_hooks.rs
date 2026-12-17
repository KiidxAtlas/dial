//! Stop-hook blockers, cancellation, continuation and repair budgets.
use super::*;

#[test]
fn coherent_runtime_stop_hooks_keep_blockers_and_input_waits_truthful() {
    let always_block = dial::config::types::HookConfig { event:"stop".into(), matcher:None, command:vec!["sh".into(),"-c".into(),r#"cat >/dev/null; printf '{"decision":"block","reason":"Missing acceptance condition."}'"#.into()], timeout_secs:5, fail_closed:None };
    let server = serve(vec![
        Reply::Text("Report complete."),
        Reply::Text("Report complete."),
        Reply::Text("Report complete."),
        Reply::Text("Report complete."),
    ]);
    let mut e = env(&server.url, "auto");
    e.config.reliability.auto_continue_rounds = 0; // this test exercises the stop itself
    e.config.hooks.push(always_block.clone());
    let mut agent = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let report = agent
        .turn("Produce a report", &mut Recorder::default())
        .unwrap();
    assert_eq!(report.outcome, TurnOutcome::Blocked);
    assert!(report.text.contains("Missing acceptance condition"));
    assert!(report.text.contains("Candidate work summary"));
    assert!(report.text.contains("Report complete."));
    assert_eq!(server.requests.lock().len(), 4);
    assert_eq!(agent.metrics().turns_completed, 0);
    assert!(agent.session().runtime().snapshots().iter().any(
        |node| node.kind == "completion" && node.result.phase == dial::runtime::Phase::Blocked
    ));

    let server = serve(vec![Reply::Call(
        "plan",
        json!({"action":"finish","outcome":"needs_input","summary":"Choose a destination","reason":"Which directory?"}),
    )]);
    let mut e = env(&server.url, "auto");
    e.config.hooks.push(always_block);
    let mut agent = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let report = agent
        .turn("Create the file", &mut Recorder::default())
        .unwrap();
    assert_eq!(report.outcome, TurnOutcome::NeedsInput);
    assert_eq!(
        server.requests.lock().len(),
        1,
        "A stop hook cannot resume a turn waiting for the user"
    );
}

#[test]
fn cancellation_during_stop_hook_keeps_candidate_summary_without_resuming() {
    struct CancellingHookUi {
        cancel: Arc<AtomicBool>,
        started: std::path::PathBuf,
    }
    impl Ui for CancellingHookUi {
        fn heartbeat(&mut self) {
            if self.started.exists() {
                self.cancel.store(true, Ordering::SeqCst);
                dial::platform::wake::signal();
            }
        }
    }
    let server = serve(vec![Reply::Text("Report complete.")]);
    let mut e = env(&server.url, "auto");
    e.config.hooks.push(dial::config::types::HookConfig {
        event: "stop".into(),
        matcher: None,
        command: vec![
            "sh".into(),
            "-c".into(),
            "cat >/dev/null; touch hook-started; sleep 5".into(),
        ],
        timeout_secs: 10,
        fail_closed: None,
    });
    let cancel = Arc::new(AtomicBool::new(false));
    let mut agent = agent_with(&e, None, cancel.clone());
    let mut ui = CancellingHookUi {
        cancel,
        started: e.project.path().join("hook-started"),
    };
    let report = agent.turn("Produce a report", &mut ui).unwrap();
    assert_eq!(report.outcome, TurnOutcome::Interrupted);
    assert!(report.interrupted);
    assert!(report.text.contains("Candidate work summary"));
    assert!(report.text.contains("Report complete."));
    assert_eq!(server.requests.lock().len(), 1);
    assert_eq!(agent.metrics().turns_completed, 0);
}

#[test]
fn stop_hook_reentry_cannot_reset_an_exhausted_turn_budget() {
    let server = serve(vec![
        Reply::Text("Report complete."),
        Reply::Text("Report complete."),
    ]);
    let mut e = env(&server.url, "auto");
    e.config.harness.max_steps = 1;
    e.config.hooks.push(dial::config::types::HookConfig {
        event: "stop".into(),
        matcher: None,
        command: vec!["sh".into(), "-c".into(), r#"cat >/dev/null; printf '{"decision":"block","reason":"Missing acceptance condition."}'"#.into()],
        timeout_secs: 5,
        fail_closed: None,
    });
    let mut agent = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let report = agent
        .turn("Produce a report", &mut Recorder::default())
        .unwrap();
    assert_eq!(report.outcome, TurnOutcome::Incomplete);
    assert_eq!(report.steps, 1);
    assert_eq!(server.requests.lock().len(), 1);
    assert_eq!(agent.metrics().turns_completed, 0);
    assert!(report.text.contains("Candidate work summary"));
    assert!(report.text.contains("Report complete."));
}

#[test]
fn stop_hook_edits_reenter_verification_and_keep_the_turn_repair_bound() {
    if skip_without_sandbox() {
        return;
    }
    for fails_again in [false, true] {
        let mut replies = vec![
            Reply::Call("write", json!({"path":"marker.txt","content":"bad"})),
            Reply::Text("Initial marker written."),
            Reply::Call("write", json!({"path":"marker.txt","content":"fixed"})),
            Reply::Text("Initial marker repaired."),
            Reply::Call(
                "write",
                json!({"path":"marker.txt","content":if fails_again { "bad again" } else { "fixed again" }}),
            ),
            Reply::Text("Hook-requested marker update written."),
        ];
        // This request must never run: a hook cannot replenish the repair allowance.
        replies.push(Reply::Text("Unexpected extra repair."));
        let server = serve(replies);
        let mut e = env(&server.url, "auto");
        e.config.harness.max_steps = 8;
        e.config.verification.automatic_checks = true;
        e.config.verification.repair_attempts = 1;
        e.config.verification.commands.push(VerificationCommand {
            name: "marker-fixed".into(),
            command: "grep -q fixed marker.txt || { echo 'assertion failed: marker is not fixed'; exit 1; }".into(),
            file_extensions: vec![],
            timeout_secs: 5,
        });
        e.config.hooks.push(dial::config::types::HookConfig {
            event: "stop".into(),
            matcher: None,
            command: vec!["sh".into(), "-c".into(), r#"payload=$(cat); case "$payload" in *'"stop_hook_active":false'*) printf '{"decision":"block","reason":"Update marker once more."}';; *) printf '{}';; esac"#.into()],
            timeout_secs: 5,
            fail_closed: None,
        });
        let mut agent = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
        let mut ui = Recorder::default();
        let report = agent.turn("Create marker", &mut ui).unwrap();
        assert_eq!(
            report.outcome,
            if fails_again {
                TurnOutcome::Failed
            } else {
                TurnOutcome::Completed
            }
        );
        assert_eq!(report.steps, 6);
        assert_eq!(server.requests.lock().len(), 6);
        assert_eq!(agent.metrics().repair_attempts, 1);
        assert_eq!(
            ui.calls.iter().filter(|name| *name == "bash").count(),
            3,
            "initial candidate, repair and hook update must each be checked"
        );
        let state = agent.session().control_state();
        assert_eq!(
            state["reliability"]["verification_results"][0]["status"],
            if fails_again { "code_failed" } else { "passed" }
        );
        if fails_again {
            assert!(report.text.contains("verification still fails"));
            assert!(report.text.contains("Candidate work summary"));
            assert!(
                report
                    .text
                    .contains("Hook-requested marker update written.")
            );
        }
    }
}

#[test]
fn refunded_replies_preserve_stop_hook_continuation_allowance() {
    let server = serve(vec![
        Reply::DroppedCall,
        Reply::DroppedCall,
        Reply::Text("Initial report."),
        Reply::Call("read", json!({"path":"target.txt"})),
        Reply::Text("Final report with the requested evidence."),
    ]);
    let mut e = env(&server.url, "auto");
    e.config.harness.max_steps = 3;
    e.config.hooks.push(dial::config::types::HookConfig {
        event: "stop".into(),
        matcher: None,
        command: vec!["sh".into(), "-c".into(), r#"payload=$(cat); case "$payload" in *'"stop_hook_active":false'*) printf '{"decision":"block","reason":"Read target.txt before finishing."}';; *) printf '{}';; esac"#.into()],
        timeout_secs: 5,
        fail_closed: None,
    });
    std::fs::write(e.project.path().join("target.txt"), "requested evidence").unwrap();
    let mut agent = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let report = agent
        .turn("Produce a report", &mut Recorder::default())
        .unwrap();
    assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
    assert_eq!(
        report.steps, 5,
        "raw attempts include both refunded replies"
    );
    assert_eq!(server.requests.lock().len(), 5);
    assert!(report.text.contains("Final report"));
}
