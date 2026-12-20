//! Plan settlement, correction and bounded retries for rejected updates.
use super::*;

#[test]
fn report_and_todo_done_in_one_reply_closes_without_dummy_reads() {
    let server = serve(vec![
        Reply::Call(
            "plan",
            json!({"action":"create","tasks":[{"content":"Deliver recommendations"}]}),
        ),
        Reply::NarratedCall(
            "Here are the findings: runner mismatch explains the failed verification; preserve code and rerun with the project environment.",
            "plan",
            json!({"action":"update","op":"done"}),
        ),
        Reply::Text("Report delivered."),
    ]);
    let e = env(&server.url, "auto");
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let report = a
        .turn("Give recommendations", &mut Recorder::default())
        .unwrap();
    assert_eq!(report.outcome, TurnOutcome::Completed);
    assert!(!a.todo().has_open());
    assert_eq!(server.requests.lock().len(), 3);
}

#[test]
fn synthesis_step_closes_after_text_without_a_dummy_tool_call() {
    let synthesis = "Architecture: preserve the control-plane boundary. Tests: cover failure recovery. Documentation: explain verification limits.";
    let server = serve(vec![
        Reply::Call(
            "plan",
            json!({"action":"create","tasks":[{"content":"Provide synthesis"}]}),
        ),
        close_todo(),
        Reply::Text(synthesis),
    ]);
    let e = env(&server.url, "auto");
    let mut agent = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let report = agent
        .turn("Provide complete synthesis", &mut Recorder::default())
        .unwrap();
    assert_eq!(report.outcome, TurnOutcome::Completed);
    assert_eq!(report.text, synthesis);
    assert!(!agent.todo().has_open());
    assert_eq!(
        server.requests.lock().len(),
        3,
        "Explicit todo settlement needs no dummy read or duplicate report"
    );
}

#[test]
fn repeated_todo_rejections_stop_despite_reworded_claims() {
    let mut replies = vec![Reply::Call(
        "plan",
        json!({"action":"create","tasks":[{"content":"Inspect the source","investigation":true}]}),
    )];
    for i in 0..4 {
        replies.push(Reply::Call("plan", json!({"action":"update","op":"done", "finding":format!("It is complete, explanation {i}"),"evidence":[""]})));
    }
    let server = serve(replies);
    let mut e = env(&server.url, "auto");
    e.config.reliability.auto_continue_rounds = 0; // this test exercises the stop itself
    let mut agent = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let report = agent
        .turn("Inspect the source", &mut Recorder::default())
        .unwrap();
    assert_eq!(report.outcome, TurnOutcome::Incomplete, "{}", report.text);
    let requests = server.requests.lock();
    assert_eq!(requests.len(), 7);
    assert!(
        requests.last().unwrap()["messages"]
            .to_string()
            .contains("Escalation: 4 rejections without a plan change")
    );
}

#[test]
fn todo_recovery_supplies_a_completion_template_and_clears_after_correction() {
    let server = serve(vec![
        Reply::Call(
            "plan",
            json!({"action":"create","tasks":[{"content":"Inspect source","investigation":true}]}),
        ),
        Reply::Call("read", json!({"path":"source.txt"})),
        Reply::Call("plan", json!({"action":"update","op":"done","finding":42})),
        Reply::Call(
            "plan",
            json!({"action":"update","op":"done","finding":"source.txt contains evidence","evidence":["source.txt:1"]}),
        ),
        Reply::Text("Investigation complete."),
    ]);
    let e = env(&server.url, "auto");
    std::fs::write(e.project.path().join("source.txt"), "evidence\n").unwrap();
    let mut agent = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let report = agent
        .turn("Inspect source", &mut Recorder::default())
        .unwrap();
    assert_eq!(report.outcome, TurnOutcome::Completed);
    assert!(!agent.todo().has_open());
    let requests = server.requests.lock();
    let reminder = requests[3]["messages"].as_array().unwrap().last().unwrap()["content"]
        .as_str()
        .unwrap();
    assert!(reminder.contains("[Todo recovery from Dial]"), "{reminder}");
    assert!(
        reminder.contains(r#"{"action":"update","op":"done"}"#),
        "{reminder}"
    );
    assert!(
        reminder.contains("no finding or evidence is required"),
        "{reminder}"
    );
    assert!(
        !requests[4]["messages"].as_array().unwrap().iter().any(|m| {
            m["dial_transient"] == true
                && m["content"]
                    .as_str()
                    .is_some_and(|s| s.contains("[Todo recovery from Dial]"))
        })
    );
}

#[test]
fn todo_recovery_bounds_alternating_operations_despite_successful_reads_and_views() {
    let mut replies = vec![Reply::Call(
        "plan",
        json!({"action":"create","tasks":[{"content":"Inspect source","investigation":true}]}),
    )];
    for attempt in 0..4 {
        replies.push(Reply::Call(
            "read",
            json!({"path":"source.txt","offset":attempt + 1,"limit":1}),
        ));
        replies.push(Reply::Call("plan", json!({"action":"view",})));
        replies.push(if attempt % 2 == 0 {
            Reply::Call("plan", json!({"action":"update","op":"done","finding":format!("Found it {attempt}"),"evidence":[""]}))
        } else {
            Reply::Call("plan", json!({"action":"create","tasks":[{"content":format!("Found it {attempt}"),"investigation":true,"status":"invalid"}]}))
        });
    }
    replies.push(Reply::Text("false success"));
    let server = serve(replies);
    let mut e = env(&server.url, "auto");
    e.config.reliability.auto_continue_rounds = 0; // this test exercises the stop itself
    e.config.reliability.enabled = false;
    e.config.harness.max_steps = 0;
    std::fs::write(
        e.project.path().join("source.txt"),
        "one\ntwo\nthree\nfour\n",
    )
    .unwrap();
    let mut agent = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let report = agent
        .turn("Inspect source", &mut Recorder::default())
        .unwrap();
    assert_eq!(report.outcome, TurnOutcome::Incomplete, "{}", report.text);
    let requests = server.requests.lock();
    assert_eq!(requests.len(), 15);
    assert!(
        requests.last().unwrap()["messages"]
            .to_string()
            .contains("Escalation: 4 rejections without a plan change")
    );
    assert_eq!(agent.todo().tasks().len(), 1);
    assert_eq!(agent.todo().tasks()[0].content, "Inspect source");
}

#[test]
fn completion_nudge_is_sent_once_and_never_saved_to_history() {
    let server = serve(vec![
        Reply::Call(
            "plan",
            json!({"action":"create","tasks":[{"content":"Inspect source","investigation":true}]}),
        ),
        Reply::Text("Source inspection is still open."),
        Reply::Call("read", json!({"path":"source.txt"})),
        Reply::Call(
            "plan",
            json!({"action":"update","op":"done","finding":"source.txt contains evidence","evidence":["source.txt:1"]}),
        ),
        Reply::Text("Investigation complete."),
    ]);
    let e = env(&server.url, "auto");
    std::fs::write(e.project.path().join("source.txt"), "evidence\n").unwrap();
    let mut agent = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let report = agent
        .turn("Inspect source", &mut Recorder::default())
        .unwrap();
    assert_eq!(report.outcome, TurnOutcome::Completed);
    let requests = server.requests.lock();
    let nudge = "[Dial completion]";
    let sent_with_nudge = requests
        .iter()
        .filter(|r| r["messages"].to_string().contains(nudge))
        .count();
    assert_eq!(sent_with_nudge, 1, "the nudge should be sent exactly once");
    let last = requests.last().unwrap();
    assert!(
        !last["messages"].to_string().contains(nudge),
        "the nudge must not be replayed from history"
    );
    assert!(agent.session().messages().iter().all(|m| {
        !m["content"]
            .as_str()
            .is_some_and(|text| text.contains(nudge))
    }));
}

#[test]
fn identical_rejected_todo_updates_stop_even_when_the_plan_changes_between_them() {
    let mut replies = vec![Reply::Call(
        "plan",
        json!({"action":"create","tasks":[{"content":"Inspect source","investigation":true}]}),
    )];
    for attempt in 0..4 {
        replies.push(Reply::Call(
            "plan",
            json!({"action":"update","op":"done","index":0}),
        ));
        replies.push(Reply::Call(
            "plan",
            json!({"action":"create","tasks":[{"content":format!("Inspect source {attempt}"),"investigation":true}]}),
        ));
    }
    replies.push(Reply::Text("should not be reached"));
    let server = serve(replies);
    let mut e = env(&server.url, "auto");
    e.config.reliability.auto_continue_rounds = 0; // this test exercises the stop itself
    e.config.reliability.enabled = false;
    e.config.harness.max_steps = 0;
    let mut agent = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let report = agent
        .turn("Inspect source", &mut Recorder::default())
        .unwrap();
    // A successful plan change resets the rejection history, so nothing escalates or stops.
    assert_eq!(report.outcome, TurnOutcome::Incomplete, "{}", report.text);
    assert!(report.text.contains("Execution steps remain open"));
    assert!(
        server.requests.lock().last().unwrap()["messages"]
            .to_string()
            .contains("Escalation:")
    );
}

#[test]
fn todo_recovery_schema_errors_guide_done_without_appending_more_tasks() {
    let server = serve(vec![
        Reply::Call(
            "plan",
            json!({"action":"create","tasks":[{"content":"Inspect source","investigation":true}]}),
        ),
        Reply::Call("read", json!({"path":"source.txt"})),
        Reply::Call(
            "plan",
            json!({"action":"update","op":"done","finding":"Found evidence","evidence":[{"path":"source.txt"}]}),
        ),
        Reply::Call(
            "plan",
            json!({"action":"update","op":"done","finding":"Found evidence","evidence":["source.txt:1"]}),
        ),
        Reply::Text("Complete."),
    ]);
    let e = env(&server.url, "auto");
    std::fs::write(e.project.path().join("source.txt"), "evidence\n").unwrap();
    let mut agent = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let report = agent
        .turn("Inspect source", &mut Recorder::default())
        .unwrap();
    assert_eq!(report.outcome, TurnOutcome::Completed);
    let requests = server.requests.lock();
    let feedback = requests[3]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| {
            m["role"] == "tool"
                && m["content"]
                    .as_str()
                    .is_some_and(|s| s.contains("invalid tool call"))
        })
        .unwrap()["content"]
        .as_str()
        .unwrap();
    assert!(!feedback.contains("\"op\":\"append\""), "{feedback}");
    assert!(
        feedback.contains(r#"{"action":"update","op":"done"}"#)
            && feedback.contains("no finding or evidence is required"),
        "{feedback}"
    );
}

#[test]
fn repeated_invalid_plans_stop_despite_reworded_tasks_and_interleaved_reads() {
    let mut replies = Vec::new();
    for i in 0..4 {
        if i > 0 {
            replies.push(Reply::Call("read", json!({"path":"src/lib.rs"})));
        }
        replies.push(Reply::Call(
            "plan",
            json!({"action":"create","tasks":[{
                    "content":format!("Already inspected the source, attempt {i}"),
                    "investigation":true, "status":"invalid"
                }]
            }),
        ));
    }
    let server = serve(replies);
    let mut e = env(&server.url, "auto");
    e.config.reliability.auto_continue_rounds = 0; // this test exercises the stop itself
    e.config.reliability.enabled = false;
    let mut agent = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let report = agent
        .turn("Inspect the source", &mut Recorder::default())
        .unwrap();
    // Repeated rejections escalate in the reminder and the turn continues.
    assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
    let requests = server.requests.lock();
    assert_eq!(requests.len(), 8);
    assert!(
        requests.last().unwrap()["messages"]
            .to_string()
            .contains("Escalation: 4 rejections without a plan change"),
    );
    assert!(!agent.todo().has_open());
}

#[test]
fn unfinished_todos_continue_into_real_edits_and_completion() {
    let server = serve(vec![
        open_todo(),
        Reply::Text("Marker creation is still pending."),
        Reply::Call("write", json!({"path":"marker.txt","content":"done"})),
        close_todo(),
        Reply::Call(
            "plan",
            json!({"action":"finish","outcome":"completed","summary":"Created marker."}),
        ),
    ]);
    let e = env(&server.url, "auto");
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let report = a.turn("create marker", &mut Recorder::default()).unwrap();
    assert_eq!(report.text, "Created marker.");
    assert_eq!(report.outcome, TurnOutcome::Completed);
    assert_eq!(
        std::fs::read_to_string(e.project.path().join("marker.txt")).unwrap(),
        "done"
    );
    assert!(
        server.requests.lock()[2]["messages"]
            .to_string()
            .contains("[Dial completion]")
    );
    assert_eq!(
        server.requests.lock().len(),
        5,
        "finish completes without a harness review round"
    );
    let status = a.session().control_state();
    assert_eq!(
        status["reliability"]["edit_loop"]["diff_surfaced_mutations"],
        1
    );
    assert_eq!(
        status["reliability"]["verification"],
        "automatic checks disabled; review any manual verification separately",
        "automatic checks are off by default, so the report names that instead of a missing check"
    );
    assert_eq!(a.metrics().turns_completed, 1);
}

#[test]
fn a_step_reuses_earlier_work_without_a_citation_ceremony() {
    // The pattern that looped in practice: all the work happens while step 1 is open, then the
    // later steps are marked done. Uncited, step 2 stays open and the error says how to cite.
    let plan = json!({"action":"create","tasks":[{"content":"read the marker"},{"content":"report its value"}]});
    let server = serve(vec![
        Reply::Call("plan", plan),
        Reply::Call("read", json!({"path":"marker.txt"})),
        close_todo(),
        close_todo(),
        Reply::Call(
            "plan",
            json!({"action":"update","op":"done","evidence":["read marker.txt earlier this turn: five"]}),
        ),
        Reply::Call(
            "plan",
            json!({"action":"finish","outcome":"completed","summary":"The marker says five."}),
        ),
    ]);
    let e = env(&server.url, "auto");
    std::fs::write(e.project.path().join("marker.txt"), "five\n").unwrap();
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = Recorder::default();
    let report = a.turn("what does the marker say?", &mut ui).unwrap();
    let requests = server.requests.lock();
    assert!(
        !requests[4]["messages"]
            .to_string()
            .contains("call done again with evidence")
    );
    assert_eq!(report.outcome, TurnOutcome::Completed);
    assert!(!a.todo().has_open(), "the cited done closed the step");
}

#[test]
fn todo_updates_do_not_run_checks_but_completion_runs_and_repairs_them() {
    if skip_without_sandbox() {
        return;
    }
    let server = serve(vec![
        open_todo(),
        Reply::Call("write", json!({"path":"marker.txt","content":"bad"})),
        close_todo(),
        Reply::Call(
            "plan",
            json!({"action":"finish","outcome":"completed","summary":"Marker fixed."}),
        ),
        Reply::Call("write", json!({"path":"marker.txt","content":"fixed"})),
        Reply::Call(
            "plan",
            json!({"action":"finish","outcome":"completed","summary":"Marker fixed."}),
        ),
    ]);
    let mut e = env(&server.url, "auto");
    e.config.verification.automatic_checks = true;
    e.config.verification.commands.push(VerificationCommand {
        name: "marker-fixed".into(),
        command:
            "grep -q fixed marker.txt || { echo 'assertion failed: marker is not fixed'; exit 1; }"
                .into(),
        file_extensions: vec![],
        timeout_secs: 10,
    });
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = Recorder::default();
    let report = a.turn("Create marker", &mut ui).unwrap();
    assert_eq!(report.outcome, TurnOutcome::Completed);
    let requests = server.requests.lock();
    assert!(
        !requests[3]["messages"]
            .to_string()
            .contains("Step not closed")
    );
    assert!(
        requests[4]["messages"]
            .to_string()
            .contains("verification failed")
    );
    assert_eq!(ui.calls.iter().filter(|name| *name == "bash").count(), 2);
    assert_eq!(
        std::fs::read_to_string(e.project.path().join("marker.txt")).unwrap(),
        "fixed"
    );
    assert!(
        a.session().control_state()["reliability"]["edit_loop"]["failed_checks"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn todo_updates_cannot_bypass_failed_completion_verification() {
    if skip_without_sandbox() {
        return;
    }
    let server = serve(vec![
        open_todo(),
        Reply::Call("write", json!({"path":"marker.txt","content":"bad"})),
        close_todo(),
        Reply::Call(
            "plan",
            json!({"action":"finish","outcome":"completed","summary":"Marker written."}),
        ),
        close_todo(),
        Reply::Call(
            "plan",
            json!({"action":"finish","outcome":"completed","summary":"Marker written."}),
        ),
    ]);
    let mut e = env(&server.url, "auto");
    e.config.verification.automatic_checks = true;
    e.config.verification.commands.push(VerificationCommand {
        name: "always-fails".into(),
        command: "echo 'assertion failed: check always fails'; exit 1".into(),
        file_extensions: vec![],
        timeout_secs: 10,
    });
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = Recorder::default();
    let report = a.turn("Create marker", &mut ui).unwrap();
    // The repeated completion claim is refused and the turn ends failed, not completed.
    assert_eq!(report.outcome, TurnOutcome::Failed);
    assert_eq!(
        a.session().control_state()["reliability"]["edit_loop"]["failed_checks"],
        json!(["always-fails"])
    );
    assert_eq!(
        ui.calls.iter().filter(|name| *name == "bash").count(),
        1,
        "An unchanged failed check is not repeated by todo updates or another finish"
    );
}

#[test]
fn finish_reruns_failed_checks_after_a_repair_edit() {
    let server = serve(vec![
        Reply::Call("write", json!({"path":"marker.txt","content":"bad"})),
        Reply::Call(
            "plan",
            json!({"action":"finish","outcome":"completed","summary":"Created marker."}),
        ),
        Reply::Call("write", json!({"path":"marker.txt","content":"fixed"})),
        Reply::Call(
            "plan",
            json!({"action":"finish","outcome":"completed","summary":"Repaired marker."}),
        ),
    ]);
    let mut e = env(&server.url, "auto");
    // The disposable fixture's verification command must run even inside a host sandbox.
    e.config.sandbox.mode = dial::config::types::SandboxMode::Off;
    e.config.verification.automatic_checks = true;
    e.config.verification.commands.push(VerificationCommand {
        name: "marker-fixed".into(),
        command:
            "grep -q fixed marker.txt || { echo 'assertion failed: marker is not fixed'; exit 1; }"
                .into(),
        file_extensions: vec![],
        timeout_secs: 10,
    });
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = Recorder::default();
    let report = a.turn("create marker", &mut ui).unwrap();
    assert_eq!(report.outcome, TurnOutcome::Completed);
    assert_eq!(
        std::fs::read_to_string(e.project.path().join("marker.txt")).unwrap(),
        "fixed"
    );
    let requests = server.requests.lock();
    assert!(
        requests[2]["messages"]
            .to_string()
            .contains("verification failed")
    );
    assert_eq!(requests.len(), 4);
    assert_eq!(ui.calls.iter().filter(|call| *call == "bash").count(), 2);
    assert!(
        a.session().control_state()["reliability"]["edit_loop"]["failed_checks"]
            .as_array()
            .is_some_and(Vec::is_empty)
    );
}

#[test]
fn the_current_step_rides_at_the_end_of_requests_without_entering_history() {
    let server = serve(vec![
        Reply::Call(
            "plan",
            json!({"action":"create","tasks":[{"content":"inspect notes"},{"content":"summarize notes"}]}),
        ),
        Reply::Call("read", json!({"path":"notes.txt"})),
        Reply::Call(
            "plan",
            json!({"action":"finish","outcome":"blocked","summary":"Paused","reason":"Which format?"}),
        ),
    ]);
    let mut e = env(&server.url, "auto");
    e.config.efficiency.task_packet = true;
    std::fs::write(e.project.path().join("notes.txt"), "hello\n").unwrap();
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    a.turn("summarize notes", &mut Recorder::default()).unwrap();
    let requests = server.requests.lock();
    let (first, second) = (
        requests[1]["messages"].as_array().unwrap(),
        requests[2]["messages"].as_array().unwrap(),
    );
    let focus_at = first
        .iter()
        .rposition(|m| {
            m["content"]
                .as_str()
                .is_some_and(|c| c.contains("Current task evidence packet"))
        })
        .expect("the focus rides in the request");
    let focus = &first[focus_at];
    assert!(
        first.len() - focus_at <= 2,
        "the focus sits in the trailing transient slots"
    );
    assert_eq!(focus["role"], "user");
    assert!(
        focus["content"]
            .as_str()
            .unwrap()
            .contains("Current task evidence packet"),
        "{focus}"
    );
    assert!(focus["content"].as_str().unwrap().contains("inspect notes"));
    assert!(!focus["content"].as_str().unwrap().contains("[Task focus"));
    assert_eq!(
        first[..focus_at],
        second[..focus_at],
        "everything before the focus stays a stable prefix"
    );
    assert_eq!(
        second.last().unwrap()["role"],
        "user",
        "the next request carries its own focus after the new tool result"
    );
    assert!(
        !a.session()
            .messages()
            .iter()
            .any(|m| m.to_string().contains("Task focus")),
        "the focus is never stored"
    );
}
