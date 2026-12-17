//! Automatic verification, cancellation and bounded repairs.
use super::*;

#[test]
fn automatic_focused_checks_keep_pumping_the_ui() {
    if skip_without_sandbox() {
        return;
    }
    struct ResponsiveUi {
        heartbeats: usize,
    }
    impl Ui for ResponsiveUi {
        fn heartbeat(&mut self) {
            self.heartbeats += 1;
        }
    }
    let server = serve(vec![
        Reply::Call("write", json!({"path":"marker.txt","content":"ok"})),
        Reply::Text("done"),
    ]);
    let mut e = env(&server.url, "auto");
    e.config.verification.automatic_checks = true;
    e.config.verification.commands.push(VerificationCommand {
        name: "slow-check".into(),
        command: "sleep 0.4".into(),
        file_extensions: vec![],
        timeout_secs: 10,
    });
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = ResponsiveUi { heartbeats: 0 };
    a.turn("create marker", &mut ui).unwrap();
    assert!(
        ui.heartbeats >= 3,
        "automatic verification must pump input while the check runs; got {} heartbeats",
        ui.heartbeats
    );
    assert_eq!(
        server.requests.lock().len(),
        2,
        "successful checks must not start a repair request; the final diff review rides on the request after the write"
    );
}

#[test]
fn cancellation_during_automatic_checks_stops_without_a_repair_turn() {
    if skip_without_sandbox() {
        return;
    }
    struct CancellingUi {
        cancel: Arc<AtomicBool>,
        checking: bool,
    }
    impl Ui for CancellingUi {
        fn tool_call(&mut self, _: &str, summary: &str) {
            self.checking |= summary.starts_with("Verify ");
        }
        fn heartbeat(&mut self) {
            if self.checking {
                self.cancel.store(true, Ordering::SeqCst);
                dial::platform::wake::signal();
            }
        }
    }
    let server = serve(vec![
        Reply::Call("write", json!({"path":"marker.txt","content":"ok"})),
        Reply::Text("done"),
    ]);
    let mut e = env(&server.url, "auto");
    e.config.verification.automatic_checks = true;
    e.config.verification.commands.push(VerificationCommand {
        name: "slow-check".into(),
        command: "sleep 5".into(),
        file_extensions: vec![],
        timeout_secs: 10,
    });
    let cancel = Arc::new(AtomicBool::new(false));
    let mut a = agent_with(&e, None, cancel.clone());
    let mut ui = CancellingUi {
        cancel,
        checking: false,
    };
    let start = std::time::Instant::now();
    let report = a.turn("create marker", &mut ui).unwrap();
    assert!(report.interrupted);
    assert_eq!(report.outcome, TurnOutcome::Interrupted);
    assert!(report.text.contains("Candidate work summary"));
    assert!(report.text.ends_with("done"));
    assert!(
        start.elapsed() < Duration::from_secs(3),
        "cancelled checks must end promptly"
    );
    assert_eq!(
        server.requests.lock().len(),
        2,
        "cancellation must not start a repair request"
    );
}

#[test]
fn failed_focused_check_repairs_boundedly_and_never_reports_success() {
    let server = serve(vec![
        Reply::Call("write", json!({"path":"marker.txt","content":"bad"})),
        Reply::Text("done"),
        Reply::Call("write", json!({"path":"marker.txt","content":"fixed"})),
        Reply::Text("fixed"),
    ]);
    let mut e = env(&server.url, "auto");
    // Zero repair attempts selects the bounded default; this check never passes, so pin the count explicitly.
    e.config.verification.repair_attempts = 1;
    e.config.verification.automatic_checks = true;
    e.config.verification.commands.push(VerificationCommand {
        name: "always-fails".into(),
        command: "echo 'assertion failed: check always fails'; exit 1".into(),
        file_extensions: vec![],
        timeout_secs: 10,
    });
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = Recorder::default();
    let report = a.turn("create marker", &mut ui).unwrap();
    assert!(report.text.contains("Candidate work summary"));
    assert!(report.text.ends_with("fixed"));
    assert_eq!(
        report.outcome,
        TurnOutcome::Failed,
        "A failed final check must not become a successful turn"
    );
    assert_eq!(
        std::fs::read_to_string(e.project.path().join("marker.txt")).unwrap(),
        "fixed"
    );
    assert!(
        ui.notices
            .iter()
            .any(|notice| notice.contains("verification still fails"))
    );
    let rollback = a.checkpoints().unwrap().rollback(1).unwrap();
    assert_eq!(rollback.removed, ["marker.txt"]);
    assert!(!e.project.path().join("marker.txt").exists());
}

#[cfg(unix)]
#[test]
fn automatic_verification_prerequisite_failures_do_not_request_code_repairs() {
    if skip_without_sandbox() {
        return;
    }
    for (name, command, status) in [
        (
            "python AST: probe",
            "printf 'No module named pytest\\n'; exit 1",
            "environment_unavailable",
        ),
        ("empty-suite", "printf 'Ran 0 tests\\n'", "unverified"),
    ] {
        let server = serve(vec![
            Reply::Call(
                "write",
                json!({"path":"marker.txt","content":"original work"}),
            ),
            Reply::Text("Marker written."),
            Reply::Call(
                "write",
                json!({"path":"marker.txt","content":"unrequested repair"}),
            ),
        ]);
        let mut e = env(&server.url, "auto");
        e.config.verification.automatic_checks = true;
        e.config.verification.commands.push(VerificationCommand {
            name: name.into(),
            command: command.into(),
            file_extensions: vec![],
            // Covers the embedded-shell host's cold first start on macOS; the command is instant.
            timeout_secs: 30,
        });
        let mut agent = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
        let report = agent
            .turn("Create marker", &mut Recorder::default())
            .unwrap();
        assert_eq!(report.outcome, TurnOutcome::Failed);
        assert!(report.text.contains("Candidate work summary"));
        assert!(report.text.contains("Marker written."));
        assert_eq!(
            server.requests.lock().len(),
            2,
            "{status} must not prompt a code repair"
        );
        assert_eq!(agent.metrics().repair_attempts, 0);
        assert_eq!(
            agent.session().control_state()["reliability"]["verification_results"][0]["status"],
            status
        );
        assert_eq!(
            std::fs::read_to_string(e.project.path().join("marker.txt")).unwrap(),
            "original work"
        );
    }
}

#[test]
fn automatic_verification_repairs_share_the_turn_request_budget() {
    if skip_without_sandbox() {
        return;
    }
    for max_steps in [2, 3] {
        let server = serve(vec![
            Reply::Call("write", json!({"path":"marker.txt","content":"bad"})),
            Reply::Text("Marker written."),
            Reply::Text("The check still fails."),
            Reply::Call(
                "write",
                json!({"path":"marker.txt","content":"beyond budget"}),
            ),
        ]);
        let mut e = env(&server.url, "auto");
        e.config.harness.max_steps = max_steps;
        e.config.verification.automatic_checks = true;
        e.config.verification.commands.push(VerificationCommand {
            name: "code-failure".into(),
            command: "echo 'assertion failed: check always fails'; exit 1".into(),
            file_extensions: vec![],
            timeout_secs: 5,
        });
        let mut agent = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
        let report = agent
            .turn("Create marker", &mut Recorder::default())
            .unwrap();
        assert_eq!(report.outcome, TurnOutcome::Failed);
        assert_eq!(server.requests.lock().len(), max_steps as usize);
        assert_eq!(
            report.steps, max_steps,
            "report includes the initial and repair requests"
        );
        assert_eq!(agent.metrics().repair_attempts, u64::from(max_steps - 2));
        assert_eq!(
            std::fs::read_to_string(e.project.path().join("marker.txt")).unwrap(),
            "bad"
        );
    }
}

#[test]
fn approval_denied_edit_does_not_trigger_focused_checks() {
    let server = serve(vec![
        Reply::Call("write", json!({"path":"marker.txt","content":"no"})),
        Reply::Text("unchanged"),
    ]);
    let mut e = env(&server.url, "ask");
    e.config.verification.automatic_checks = true;
    e.config.verification.commands.push(VerificationCommand {
        name: "always-fails".into(),
        command: "false".into(),
        file_extensions: vec![],
        timeout_secs: 10,
    });
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = Recorder {
        deny: true,
        ..Recorder::default()
    };
    a.turn("create marker", &mut ui)
        .unwrap_or_else(|error| panic!("{error:#}"));
    assert!(!e.project.path().join("marker.txt").exists());
    assert_eq!(ui.approvals, ["write"]);
    assert!(
        !ui.notices
            .iter()
            .any(|notice| notice.contains("verification still fails"))
    );
}
