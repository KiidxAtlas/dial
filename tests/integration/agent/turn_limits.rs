//! Step budgets, failure streaks and stalled rounds.
use super::*;

#[test]
fn zero_step_limit_runs_past_64_and_overrides_a_finite_admitted_harness() {
    for unlimited in [false, true] {
        let mut replies = Vec::new();
        for n in 0..65 {
            replies.push(Reply::IdentifiedCall(
                "read",
                json!({"path":format!("f{n}.txt")}),
                format!("read-{n}"),
            ));
        }
        replies.push(Reply::Text("done"));
        let server = serve(replies);
        let mut e = env(&server.url, "auto");
        e.config.harness.tools = vec!["read".into()];
        // Isolate the step limit from the independent lean-route exploration cap.
        e.config.assistance.lean_local = dial::config::types::LeanLocal::Off;
        e.config.harness.max_steps = 2;
        let store = Store::open(&e.layout.state_dir, "scripted", "t", &e.config.harness).unwrap();
        if unlimited {
            e.config.harness.max_steps = 0;
        }
        for n in 0..65 {
            std::fs::write(
                e.project.path().join(format!("f{n}.txt")),
                format!("value {n}"),
            )
            .unwrap();
        }
        let mut a = agent_with(&e, Some(&store), Arc::new(AtomicBool::new(false)));
        assert_eq!(a.version().harness.max_steps, 2);
        let report = a
            .turn(
                "Read the numbered files and report the result.",
                &mut Recorder::default(),
            )
            .unwrap();
        if unlimited {
            assert_eq!(
                (report.text.as_str(), report.outcome),
                ("done", TurnOutcome::Completed)
            );
            assert_eq!(server.requests.lock().len(), 66);
            assert_eq!(
                a.session()
                    .messages()
                    .iter()
                    .filter(|m| m["role"] == "tool")
                    .count(),
                65,
                "all 65 requested reads ran"
            );
        } else {
            assert_eq!(report.outcome, TurnOutcome::Incomplete);
            assert!(report.text.contains("2-step limit"), "{}", report.text);
            assert_eq!(server.requests.lock().len(), 2);
        }
    }
}

#[test]
fn zero_step_limit_keeps_sealed_evaluation_finite() {
    let mut replies: Vec<_> = (0..25)
        .map(|n| Reply::Call("read", json!({"path":format!("f{n}.txt")})))
        .collect();
    replies.push(Reply::Text("done"));
    let server = serve(replies);
    let mut e = env(&server.url, "auto");
    e.config.harness.tools = vec!["read".into()];
    e.config.harness.max_steps = 0;
    let version = dial::config::types::Version {
        id: 1,
        parent: None,
        kind: "initial".into(),
        harness: e.config.harness.clone(),
        adapter: None,
        status: "active".into(),
    };
    let files = (0..25)
        .map(|n| (format!("f{n}.txt"), format!("value {n}")))
        .collect();
    let passed = dial::agent::check_case(
        &mut dial::agent::Runtime::new(),
        &e.config,
        &version,
        "Read the numbered files and report the result.",
        &files,
        &dial::learn::verify::Check::FileEquals {
            path: "f0.txt".into(),
            content: "value 0".into(),
        },
    )
    .unwrap();
    assert!(!passed);
    assert_eq!(server.requests.lock().len(), 24);
}

#[test]
fn cut_off_replies_do_not_spend_the_step_budget() {
    // Two truncated generations, then one tool step and the answer: two real steps. With a budget of two, every
    // model call used to count and this ended at the step limit.
    let server = serve(vec![
        Reply::Cut,
        Reply::Cut,
        Reply::Call("read", json!({"path":"f.txt"})),
        Reply::Text("done"),
    ]);
    let mut e = env(&server.url, "auto");
    e.config.harness.max_steps = 2;
    std::fs::write(e.project.path().join("f.txt"), "x").unwrap();
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let report = a.turn("read f.txt", &mut Recorder::default()).unwrap();
    assert_eq!(
        (report.text.as_str(), report.outcome),
        ("done", TurnOutcome::Completed)
    );
    assert_eq!(server.requests.lock().len(), 4);
}

#[test]
fn a_tool_that_keeps_failing_with_a_new_guess_each_time_is_warned_then_the_turn_ends_incomplete() {
    // Read a distinct range each round so this exercises the failing-tool streak,
    // independently of the unchanged-observation guard. No whole round fails.
    let guesses = (1..=12)
        .map(|n| {
            Reply::Calls(vec![
                ("read", json!({"path":format!("f.txt:{n}-{n}")})),
                (
                    "edit",
                    json!({"path":"f.txt","old_string":format!("guess number {n}"),"new_string":"x"}),
                ),
            ])
        })
        .collect();
    let server = serve(guesses);
    let mut e = env(&server.url, "auto");
    e.config.reliability.auto_continue_rounds = 0; // this test exercises the stop itself
    e.config.edit_mode_override = Some(dial::config::types::EditMode::Replace);
    std::fs::write(e.project.path().join("f.txt"), "the real text\n".repeat(12)).unwrap();
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = Recorder::default();
    let report = a
        .turn("fix f.txt", &mut ui)
        .expect("a stalled turn reports itself instead of erroring");
    assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
    let requests = server.requests.lock();
    assert!(
        requests.last().unwrap()["messages"]
            .to_string()
            .contains("Escalation: `edit` failed 10 times in a row")
    );
    assert!(
        !requests[4]["messages"]
            .to_string()
            .contains("5 times in a row"),
        "not before the fifth failure"
    );
    assert!(
        requests[5]["messages"]
            .to_string()
            .contains("`edit` failed 5 times in a row"),
        "warned on the fifth"
    );
    assert_eq!(
        std::fs::read_to_string(e.project.path().join("f.txt")).unwrap(),
        "the real text\n".repeat(12)
    );
    assert_eq!(a.metrics().turns_completed, 1);
}

#[test]
fn rounds_in_which_nothing_worked_end_the_turn_even_when_no_single_tool_streak_does() {
    // Eight different reads of files that do not exist: each tool call is a new guess and the `read` streak (8) is
    // below its own limit, but eight whole rounds without one success is a model that is not getting anywhere.
    let server = serve(
        (1..=12)
            .map(|n| Reply::Call("read", json!({"path":format!("missing-{n}.txt")})))
            .collect(),
    );
    let mut e = env(&server.url, "auto");
    e.config.reliability.auto_continue_rounds = 0; // this test exercises the stop itself
    e.config.reliability.enabled = false; // Isolate the round guard from earlier rejected checkpoint calls.
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let report = a.turn("read the notes", &mut Recorder::default()).unwrap();
    assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
    let requests = server.requests.lock();
    assert!(
        requests[8]["messages"]
            .to_string()
            .contains("all calls failed for 8 rounds")
    );
    let after_fourth = requests[4]["messages"].as_array().unwrap();
    assert!(
        after_fourth.iter().any(|m| m["role"] == "user"
            && m["content"]
                .as_str()
                .is_some_and(|c| c.contains("4 rounds failed completely"))),
        "warned after the fourth round"
    );
    assert!(
        !requests[3]["messages"]
            .to_string()
            .contains("4 rounds failed completely")
    );
    assert!(
        !requests[5]["messages"]
            .to_string()
            .contains("4 rounds failed completely"),
        "the warning reaches one request without persisting in history"
    );
}
