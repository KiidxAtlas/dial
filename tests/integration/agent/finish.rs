//! Turn settlement, clarification, blockers and explicit finish calls.
use super::*;

#[test]
fn text_only_acknowledgements_do_not_repeat_completion_reminders() {
    let server = serve(vec![
        open_todo(),
        Reply::Text("Marker work is pending."),
        Reply::Text("Still pending."),
        Reply::Text("Still pending."),
        Reply::Text("Still pending."),
    ]);
    let e = env(&server.url, "auto");
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let report = a.turn("create marker", &mut Recorder::default()).unwrap();
    assert!(
        report.text.contains("Execution steps remain open"),
        "{}",
        report.text
    );
    assert_eq!(report.outcome, TurnOutcome::Incomplete);
    assert_eq!(server.requests.lock().len(), 3);
    assert_eq!(a.metrics().turns_completed, 0);
    assert_eq!(
        a.todo().tasks()[0].status,
        dial::agent::todo::Status::InProgress
    );
}

#[test]
fn explicit_blockers_preserve_open_todos() {
    let server = serve(vec![
        open_todo(),
        Reply::Call(
            "plan",
            json!({"action":"finish",
                "outcome":"blocked",
                "summary":"Need the destination.",
                "reason":"Which directory should contain marker.txt?"
            }),
        ),
    ]);
    let e = env(&server.url, "auto");
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let report = a.turn("create marker", &mut Recorder::default()).unwrap();
    assert!(report.text.contains("Which directory"));
    assert_eq!(report.outcome, TurnOutcome::Blocked);
    assert_eq!(server.requests.lock().len(), 2);
    assert_eq!(a.metrics().turns_completed, 0);
    assert_eq!(
        a.todo().tasks()[0].status,
        dial::agent::todo::Status::InProgress
    );
}

#[test]
fn finish_needs_input_waits_and_continues_with_the_user_answer() {
    #[derive(Default)]
    struct AnswerUi {
        title: String,
        question: String,
        options: Vec<String>,
    }
    impl Ui for AnswerUi {
        fn ask_user(&mut self, title: &str, question: &str, options: &[String]) -> Option<String> {
            self.title = title.to_owned();
            self.question = question.to_owned();
            self.options = options.to_vec();
            Some("a custom destination".to_owned())
        }
    }

    let server = serve(vec![
        Reply::Call(
            "plan",
            json!({"action":"finish",
                "outcome":"needs_input",
                "summary":"Need the destination.",
                "reason":"Where should marker.txt go?",
                "options":["Project root", "Temporary directory"]
            }),
        ),
        Reply::Text("Custom destination accepted."),
    ]);
    let e = env(&server.url, "auto");
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = AnswerUi::default();
    let report = a.turn("create marker", &mut ui).unwrap();

    assert_eq!(report.outcome, TurnOutcome::Completed);
    let tool_results = server.requests.lock()[1]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|message| message["role"] == "tool")
        .map(|message| message["content"].as_str().unwrap_or_default().to_owned())
        .collect::<Vec<_>>();
    assert_eq!(
        ui.title, "Need the destination.",
        "tool results: {tool_results:?}"
    );
    assert_eq!(ui.question, "Where should marker.txt go?");
    assert_eq!(ui.options, vec!["Project root", "Temporary directory"]);
    assert_eq!(server.requests.lock().len(), 2);
    assert!(
        server.requests.lock()[1]["messages"]
            .to_string()
            .contains("User response: a custom destination")
    );
}

#[test]
fn plain_clarification_preserves_todos_without_continuation_or_false_completion() {
    let server = serve(vec![
        open_todo(),
        Reply::Text("Could you clarify which directory should contain marker.txt?"),
    ]);
    let e = env(&server.url, "auto");
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = Recorder::default();
    let report = a.turn("create marker", &mut ui).unwrap();
    assert_eq!(report.outcome, TurnOutcome::NeedsInput);
    assert!(report.text.contains("Could you clarify"));
    assert_eq!(server.requests.lock().len(), 2);
    assert_eq!(a.metrics().turns_completed, 0);
    assert_eq!(
        a.todo().tasks()[0].status,
        dial::agent::todo::Status::InProgress
    );
    assert!(!ui.notices.iter().any(|n| n.contains("Continuing: todo")));
}

#[test]
fn explicit_finish_requires_explicit_execution_step_settlement() {
    let server = serve(vec![
        open_todo(),
        Reply::Call("write", json!({"path":"marker.txt","content":"done"})),
        close_todo(),
        Reply::Call(
            "plan",
            json!({"action":"finish","outcome":"completed","summary":"Marker created."}),
        ),
    ]);
    let e = env(&server.url, "auto");
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let report = a.turn("Create marker", &mut Recorder::default()).unwrap();
    assert_eq!(report.outcome, TurnOutcome::Completed);
    assert_eq!(
        std::fs::read_to_string(e.project.path().join("marker.txt")).unwrap(),
        "done"
    );
    assert!(!a.todo().has_open());
    assert_eq!(server.requests.lock().len(), 4);
}

#[test]
fn stopping_with_only_blocked_todos_ends_the_turn_blocked_without_reminders() {
    let server = serve(vec![
        open_todo(),
        Reply::Call(
            "plan",
            json!({"action":"update","op":"block","reason":"no write access to the target"}),
        ),
        Reply::Text("Blocked on write access."),
    ]);
    let e = env(&server.url, "auto");
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let report = a.turn("create marker", &mut Recorder::default()).unwrap();
    assert_eq!(report.outcome, TurnOutcome::Blocked);
    assert_eq!(report.text, "Blocked on write access.");
    assert_eq!(
        server.requests.lock().len(),
        3,
        "blocked work earns no continuation reminder"
    );
    assert_eq!(a.metrics().turns_completed, 0);
}

#[test]
fn unfinished_todos_survive_session_resume_and_finish_with_verification() {
    let server = serve(vec![
        open_todo(),
        Reply::Call(
            "plan",
            json!({"action":"finish","outcome":"blocked","summary":"Need a destination","reason":"Which directory?"}),
        ),
        Reply::Call("write", json!({"path":"marker.txt","content":"done"})),
        close_todo(),
        Reply::Call(
            "plan",
            json!({"action":"finish","outcome":"completed","summary":"Created marker."}),
        ),
    ]);
    let e = env(&server.url, "auto");
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    assert_eq!(
        a.turn("create marker", &mut Recorder::default())
            .unwrap()
            .outcome,
        TurnOutcome::Blocked
    );
    let path = a.session().path().unwrap().to_owned();
    drop(a);
    let resumed = Session::open(&path).unwrap();
    let mut a = Agent::interactive(
        &e.config,
        make_backend(&e.config).unwrap(),
        e.layout.clone(),
        resumed,
        None,
        None,
        Arc::new(AtomicBool::new(false)),
    )
    .unwrap();
    assert_eq!(a.todo().tasks().len(), 1);
    let report = a
        .turn("Use this project directory", &mut Recorder::default())
        .unwrap();
    assert_eq!(report.outcome, TurnOutcome::Completed);
    assert_eq!(
        a.todo().tasks()[0].status,
        dial::agent::todo::Status::Completed
    );
    assert_eq!(a.session().control_state()["turn_outcome"], "completed");
}

#[test]
fn failed_call_in_a_batch_prevents_finish_completed() {
    let server = serve(vec![Reply::Calls(vec![
        ("read", json!({"path":"missing.txt"})),
        (
            "plan",
            json!({"action":"finish","outcome":"completed","summary":"Done"}),
        ),
    ])]);
    let e = env(&server.url, "auto");
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let report = a
        .turn("inspect missing.txt", &mut Recorder::default())
        .unwrap();
    // The refused completion ends the turn honestly with its unmet prerequisite.
    assert_eq!(report.outcome, TurnOutcome::Incomplete);
    assert_eq!(server.requests.lock().len(), 1);
    assert!(
        report
            .text
            .contains("Completion cannot follow a failed or refused call")
            && report.text.starts_with("Incomplete:"),
        "{}",
        report.text
    );
    assert_eq!(a.metrics().turns_completed, 0);
}

#[test]
fn finish_requires_a_reason_and_must_be_last_in_its_batch() {
    let server = serve(vec![
        Reply::Call(
            "plan",
            json!({"action":"finish","outcome":"needs_input","summary":"Need details"}),
        ),
        Reply::Calls(vec![
            (
                "plan",
                json!({"action":"finish","outcome":"completed","summary":"Done"}),
            ),
            ("plan", json!({"action":"view"})),
        ]),
        Reply::Call(
            "plan",
            json!({"action":"finish","outcome":"blocked","summary":"Need a destination","reason":"Which directory?"}),
        ),
    ]);
    let e = env(&server.url, "ask");
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = Recorder::default();
    assert_eq!(
        a.turn("create marker", &mut ui).unwrap().outcome,
        TurnOutcome::Blocked
    );
    let requests = server.requests.lock();
    assert!(
        requests[1]["messages"]
            .to_string()
            .contains("requires reason")
    );
    assert!(
        requests[2]["messages"]
            .to_string()
            .contains("must be the last call")
    );
    assert!(
        ui.approvals.is_empty(),
        "finish and todo only change session state"
    );
}

#[test]
fn finish_completed_waits_for_live_task_results() {
    let main = serve(vec![
        Reply::Call(
            "plan",
            json!({"action":"finish","outcome":"completed","summary":"Done"}),
        ),
        Reply::Call(
            "plan",
            json!({"action":"finish","outcome":"blocked","summary":"Waiting on investigation","reason":"The live investigation is still running."}),
        ),
    ]);
    // The child must still be running when the main turn calls `finish`; under a loaded parallel
    // test run the turn setup alone has exceeded 400 ms, so keep a wide margin.
    let side = serve_fn(
        Arc::new(|_| {
            thread::sleep(Duration::from_millis(3000));
            Reply::Text("investigation result")
        }),
        None,
        None,
    );
    let mut e = env(&main.url, "auto");
    with_subagent_role(&mut e, &side.url);
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = Recorder::default();
    a.start_subagents(
        &json!({"task":"inspect the project","solution_space":"s"}),
        &mut ui,
    )
    .unwrap();
    assert!(
        !a.release_idle_models(),
        "a live child must retain the foreground compute reservation"
    );
    let report = a.turn("finish investigation", &mut ui).unwrap();
    assert_eq!(report.outcome, TurnOutcome::Blocked);
    // The completion waited for the live child and was deferred so its result can be used.
    assert!(
        main.requests.lock()[1]["messages"]
            .to_string()
            .contains("Completion deferred: running work produced an event")
    );
    assert_eq!(a.metrics().turns_completed, 0);
}

#[test]
fn cancellation_during_a_completion_reminder_stops_continuation() {
    struct Cancelling {
        interrupt: Arc<AtomicBool>,
    }
    impl Ui for Cancelling {
        fn notice(&mut self, text: &str) {
            if text.starts_with("Completion deferred:") {
                self.interrupt.store(true, Ordering::SeqCst);
            }
        }
    }
    let server = serve(vec![open_todo(), Reply::Text("Marker work is pending.")]);
    let e = env(&server.url, "auto");
    let interrupt = Arc::new(AtomicBool::new(false));
    let mut a = agent_with(&e, None, interrupt.clone());
    let report = a
        .turn("create marker", &mut Cancelling { interrupt })
        .unwrap();
    assert!(report.interrupted);
    assert_eq!(report.outcome, TurnOutcome::Interrupted);
    assert_eq!(server.requests.lock().len(), 2);
}
