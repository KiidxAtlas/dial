//! Completion promises, silent providers and bounded inference retries.
use super::*;

#[test]
fn consistent_ux_promised_actions_stop_incomplete_after_bounded_recovery() {
    let server = serve(vec![
        Reply::Text("I will run the tests next."),
        Reply::Text("Let me inspect the parser."),
        Reply::Text("I will fix the parser."),
        Reply::Text("I will check the result."),
    ]);
    let e = env(&server.url, "auto");
    std::fs::write(e.project.path().join("parser.rs"), "broken source").unwrap();
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let report = a.turn("Fix the parser", &mut Recorder::default()).unwrap();
    assert_eq!(report.outcome, TurnOutcome::Incomplete);
    assert_eq!(a.metrics().turns_completed, 0);
    assert_eq!(server.requests.lock().len(), 2);
}

#[test]
fn stats_session_announcements_continue_into_real_work() {
    let server = serve(vec![
        open_todo(),
        Reply::Text("Now the full Stats page:"),
        Reply::Call(
            "write",
            json!({"path":"stats.txt", "content":"implemented\n"}),
        ),
        close_todo(),
        Reply::Text("Created stats.txt."),
    ]);
    let mut e = env(&server.url, "auto");
    e.config.harness.max_steps = 0;
    let mut agent = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let report = agent
        .turn("Create stats.txt", &mut Recorder::default())
        .unwrap();
    assert_eq!(report.outcome, TurnOutcome::Completed);
    assert_eq!(server.requests.lock().len(), 5);
    assert_eq!(
        std::fs::read_to_string(e.project.path().join("stats.txt")).unwrap(),
        "implemented\n"
    );
}

#[test]
fn stats_session_announcements_exhaust_recovery_without_false_completion() {
    let server = serve(vec![
        open_todo(),
        Reply::Text("Now the Stats page itself. It gets the new tabs and charts:"),
        Reply::Text("Now the full Stats page:"),
        Reply::Text("Writing the complete page now."),
        Reply::Text("I'm updating the page now."),
    ]);
    let mut e = env(&server.url, "auto");
    e.config.harness.max_steps = 0;
    let mut agent = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let report = agent
        .turn("Create stats.txt", &mut Recorder::default())
        .unwrap();
    assert_eq!(report.outcome, TurnOutcome::Incomplete);
    assert_eq!(server.requests.lock().len(), 3);
    assert_eq!(agent.metrics().turns_completed, 0);
    assert!(!e.project.path().join("stats.txt").exists());
}

#[test]
fn consistent_ux_quoted_and_optional_actions_finish_without_an_extra_request() {
    for answer in [
        "Example string: \"I'll check that\".",
        "All tests passed. Next, I'll leave the optional cleanup for later.",
    ] {
        let server = serve(vec![Reply::Text(answer)]);
        let e = env(&server.url, "auto");
        let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
        assert_eq!(
            a.turn("Explain the result", &mut Recorder::default())
                .unwrap()
                .outcome,
            TurnOutcome::Completed
        );
        assert_eq!(server.requests.lock().len(), 1);
    }
}

#[test]
fn repeated_silence_can_retry_by_explicit_user_direction() {
    #[derive(Default)]
    struct RecoveryUi {
        asked: usize,
        phases: Vec<dial::agent::RequestPhase>,
    }
    impl Ui for RecoveryUi {
        fn interactive_input(&self) -> bool {
            true
        }
        fn request_phase(&mut self, phase: dial::agent::RequestPhase) {
            self.phases.push(phase);
        }
        fn ask_user(&mut self, _: &str, _: &str, choices: &[String]) -> Option<String> {
            self.asked += 1;
            Some(choices[0].clone())
        }
    }
    let server = serve(vec![
        Reply::Think {
            reasoning: "thinking".into(),
            pause: Duration::from_secs(2),
        },
        Reply::Think {
            reasoning: "thinking".into(),
            pause: Duration::from_secs(2),
        },
        Reply::Text("Resumed after explicit user direction."),
    ]);
    let mut e = env(&server.url, "auto");
    e.config.request_recovery.silence_secs = 1;
    let interrupt = Arc::new(AtomicBool::new(false));
    let mut a = agent_with(&e, None, interrupt.clone());
    let mut ui = RecoveryUi::default();
    let report = a
        .turn("Finish the task without losing its context", &mut ui)
        .unwrap();
    assert_eq!(report.outcome, TurnOutcome::Completed);
    assert_eq!(report.text, "Resumed after explicit user direction.");
    assert_eq!(ui.asked, 1);
    use dial::agent::RequestPhase;
    assert_eq!(
        ui.phases
            .iter()
            .filter(|phase| **phase == RequestPhase::Cancelling)
            .count(),
        2
    );
    assert_eq!(
        ui.phases
            .iter()
            .filter(|phase| **phase == RequestPhase::Waiting)
            .count(),
        3
    );
    assert!(ui.phases.contains(&RequestPhase::Generating));
    assert_eq!(server.requests.lock().len(), 3);
    assert!(!interrupt.load(Ordering::SeqCst));
    assert!(!e.project.path().join("gate-leak.txt").exists());
}

#[test]
fn managed_restart_never_targets_an_external_endpoint() {
    let server = serve(vec![]);
    let e = env(&server.url, "auto");
    let mut agent = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    assert!(agent.restart_managed_model().is_err());
    assert!(server.requests.lock().is_empty());
}

#[test]
fn silent_request_retries_only_inference_and_preserves_completed_work() {
    let server = serve(vec![
        Reply::Call(
            "write",
            json!({"path":"kept.txt","content":"completed work"}),
        ),
        Reply::Think {
            reasoning: "thinking".into(),
            pause: Duration::from_secs(2),
        },
        Reply::Text("Recovered with completed work preserved."),
    ]);
    let mut e = env(&server.url, "auto");
    e.config.request_recovery.silence_secs = 1;
    let interrupt = Arc::new(AtomicBool::new(false));
    let mut a = agent_with(&e, None, interrupt.clone());
    let mut ui = Recorder::default();
    let report = a
        .turn(
            "Write kept.txt, then finish without replaying completed work",
            &mut ui,
        )
        .unwrap();
    assert_eq!(report.outcome, TurnOutcome::Completed);
    assert_eq!(
        std::fs::read_to_string(e.project.path().join("kept.txt")).unwrap(),
        "completed work"
    );
    assert!(
        !e.project.path().join("gate-leak.txt").exists(),
        "late tool from discarded request must never execute"
    );
    assert!(
        !interrupt.load(Ordering::SeqCst),
        "request recovery is not a whole-turn user interrupt"
    );
    assert_eq!(
        ui.results
            .iter()
            .filter(|(name, _, _)| name == "write")
            .count(),
        1
    );
    assert!(
        ui.notices
            .iter()
            .any(|notice| notice.contains("same context"))
    );
    assert_eq!(report.text, "Recovered with completed work preserved.");
    let requests = server.requests.lock();
    assert_eq!(
        requests.len(),
        3,
        "write, silent attempt, one retry; the final diff review rides on the first request after the write"
    );
    assert_eq!(
        requests[1]["messages"], requests[2]["messages"],
        "retry must reuse the same request context"
    );
}

#[test]
fn repeated_silence_reports_incomplete_without_erasing_the_task_or_files() {
    let server = serve(vec![
        Reply::Call(
            "plan",
            json!({"action":"create","tasks":[{"content":"Preserve the unfinished objective"}]}),
        ),
        Reply::Call(
            "write",
            json!({"path":"kept.txt","content":"completed work"}),
        ),
        Reply::Think {
            reasoning: "thinking".into(),
            pause: Duration::from_secs(2),
        },
        Reply::Think {
            reasoning: "thinking".into(),
            pause: Duration::from_secs(2),
        },
    ]);
    let mut e = env(&server.url, "auto");
    e.config.request_recovery.silence_secs = 1;
    let interrupt = Arc::new(AtomicBool::new(false));
    let mut a = agent_with(&e, None, interrupt.clone());
    let report = a
        .turn(
            "Preserve existing work and report unfinished recovery honestly",
            &mut Recorder::default(),
        )
        .unwrap();
    assert_eq!(report.outcome, TurnOutcome::Incomplete);
    assert!(a.todo().has_open());
    assert_eq!(
        std::fs::read_to_string(e.project.path().join("kept.txt")).unwrap(),
        "completed work"
    );
    assert!(!e.project.path().join("gate-leak.txt").exists());
    assert!(!interrupt.load(Ordering::SeqCst));
    assert_eq!(
        server.requests.lock().len(),
        4,
        "only one automatic retry is allowed"
    );
}

/// With no fallback model to take over, a fallback-class provider failure ends the turn the same
/// way every other provider failure does: with the recovery guidance, and with its cause and
/// class saved in the turn summary so the failure stays diagnosable after the transcript is gone.
#[test]
fn a_provider_failure_without_a_fallback_keeps_its_cause_in_the_turn_summary() {
    let server = serve(vec![Reply::Http(401, "invalid api key")]);
    let e = env(&server.url, "auto");
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let Err(error) = a.turn("Answer the question", &mut Recorder::default()) else {
        panic!("a rejected credential must fail the turn");
    };
    assert!(
        format!("{error:#}").contains("failed before tool dispatch"),
        "{error:#}"
    );
    let summary = a.session().control_state()["turn_summary"].clone();
    assert_eq!(summary["outcome"], "failed", "{summary}");
    assert_eq!(summary["error_class"], "auth", "{summary}");
    let cause = summary["error"].as_str().unwrap_or_default();
    assert!(
        cause.contains("HTTP 401") && !cause.contains("Recovery state"),
        "{summary}"
    );
    assert_eq!(server.requests.lock().len(), 1);
}

#[test]
fn an_empty_length_stop_retries_with_a_larger_output_budget() {
    // A reasoning model can spend its whole budget thinking and return nothing with finish_reason=length.
    let server = serve(vec![Reply::Cut, Reply::Text("finished")]);
    let mut e = env(&server.url, "ask");
    // An explicit budget below the context window leaves room to double on retry.
    e.config.harness.max_tokens = 8192;
    let mut backend = make_backend(&e.config).unwrap();
    let mut a = agent(&e, &mut backend, None);
    let mut ui = Recorder::default();
    let report = a.turn("do the thing", &mut ui).unwrap();
    assert_eq!(
        report.text, "finished",
        "the cut reply must not end the turn"
    );
    let requests = server.requests.lock();
    let (first, second) = (
        requests[0]["max_tokens"].as_u64().unwrap(),
        requests[1]["max_tokens"].as_u64().unwrap(),
    );
    assert_eq!(second, first * 2, "the retry asks for a bigger budget");
    assert!(
        ui.notices.iter().any(|n| n.contains("output limit")),
        "{:?}",
        ui.notices
    );
}

#[test]
fn default_investigation_uses_configured_output_budget_without_retry() {
    let server = serve(vec![Reply::Text("Located the relevant code.")]);
    let mut e = env(&server.url, "ask");
    e.config.harness.max_tokens = 8192;
    let mut backend = make_backend(&e.config).unwrap();
    let mut a = agent(&e, &mut backend, None);
    let mut ui = Recorder::default();
    let report = a.turn("Locate the relevant code", &mut ui).unwrap();
    assert_eq!(report.text, "Located the relevant code.");
    let requests = server.requests.lock();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["max_tokens"], e.config.harness.max_tokens);
    assert!(!ui.notices.iter().any(|n| n.contains("output limit")));
}

#[test]
fn user_cancellation_during_reasoning_is_not_retried() {
    let server = serve(vec![Reply::Think {
        reasoning: "thinking".into(),
        pause: Duration::from_millis(1800),
    }]);
    let e = env(&server.url, "auto");
    let cancel = Arc::new(AtomicBool::new(false));
    struct CancelUi(Arc<AtomicBool>);
    impl Ui for CancelUi {
        fn reasoning_delta(&mut self, _text: &str) {
            self.0.store(true, Ordering::SeqCst);
        }
    }
    let mut a = agent_with(&e, None, cancel.clone());
    let report = a.turn("act", &mut CancelUi(cancel)).unwrap();
    assert_eq!(report.outcome, TurnOutcome::Interrupted);
    assert_eq!(server.requests.lock().len(), 1);
}
