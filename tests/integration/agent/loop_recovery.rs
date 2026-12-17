//! Loop checkpoints and recovery from repeated reads and failed edits.
use super::*;

#[test]
fn loop_checkpoint_withholds_reads_rejects_ignored_feedback_and_restores_after_progress() {
    let read = |id: &str| Reply::IdentifiedCall("read", json!({"path":"marker.txt"}), id.into());
    let server = serve(vec![
        open_todo(),
        read("original"),
        read("duplicate"),
        read("ignored"),
        Reply::IdentifiedCall(
            "search",
            json!({"action":"text","path":"marker.txt","pattern":"original"}),
            "different-check".into(),
        ),
        Reply::Call("write", json!({"path":"marker.txt","content":"repaired\n"})),
        Reply::Call(
            "plan",
            json!({"action":"finish","outcome":"blocked","summary":"Inspected the value","reason":"Which value should replace original?"}),
        ),
    ]);
    let e = env(&server.url, "auto");
    std::fs::write(e.project.path().join("marker.txt"), "original\n").unwrap();
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let report = a
        .turn("Investigate marker.txt", &mut Recorder::default())
        .unwrap();
    assert_eq!(report.outcome, TurnOutcome::Blocked);
    let requests = server.requests.lock();
    let offered = |index: usize, name: &str| {
        requests[index]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["function"]["name"] == name)
    };
    assert!(
        offered(3, "read") && offered(4, "read"),
        "only repeated arguments are withheld"
    );
    assert!(offers_action(&requests[4], "search", "text"));
    assert!(offers_action(&requests[4], "plan", "finish"));
    assert!(
        offered(5, "read"),
        "a narrower read must remain available even before a mutation"
    );
    assert!(offered(6, "read"), "an actual repair restores read");
    // Withheld calls are refused in their own tool result, not by a separate advisory note.
    assert!(
        !requests[3]["messages"]
            .to_string()
            .contains("Recovery checkpoint from Dial")
    );
    let rejected = a
        .session()
        .messages()
        .into_iter()
        .find(|m| m["tool_call_id"] == "ignored")
        .unwrap();
    assert!(
        rejected["content"]
            .as_str()
            .unwrap()
            .contains("This call was not executed")
    );
}

#[test]
fn user_steering_can_override_a_recovery_checkpoint() {
    #[derive(Default)]
    struct SteeringUi {
        queued: bool,
    }
    impl Ui for SteeringUi {
        fn notice(&mut self, text: &str) {
            if text.contains("unchanged observation") {
                self.queued = true;
            }
        }
        // The recovery checkpoint is bookkeeping the TUI hides; the hook still observes it.
        fn diagnostic(&mut self, text: &str) {
            self.notice(text);
        }
        fn take_steering(&mut self) -> Vec<String> {
            if std::mem::take(&mut self.queued) {
                vec!["Read another.txt instead".into()]
            } else {
                vec![]
            }
        }
    }
    let server = serve(vec![
        open_todo(),
        // A duplicate read is a quiet pointer, not a recovery diagnostic. Use a repeated
        // search to establish the actual recovery checkpoint this test steers out of.
        Reply::IdentifiedCall(
            "search",
            json!({"action":"text","path":"marker.txt", "pattern":"original"}),
            "original".into(),
        ),
        Reply::IdentifiedCall(
            "search",
            json!({"action":"text","path":"marker.txt", "pattern":"original"}),
            "duplicate".into(),
        ),
        Reply::IdentifiedCall("read", json!({"path":"another.txt"}), "steered".into()),
        Reply::Call(
            "plan",
            json!({"action":"finish","outcome":"blocked","summary":"Read the requested file","reason":"Which value should change?"}),
        ),
    ]);
    let e = env(&server.url, "auto");
    std::fs::write(e.project.path().join("marker.txt"), "original\n").unwrap();
    std::fs::write(e.project.path().join("another.txt"), "STEERED_SOURCE\n").unwrap();
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    assert_eq!(
        a.turn("Inspect marker.txt", &mut SteeringUi::default())
            .unwrap()
            .outcome,
        TurnOutcome::Blocked
    );
    let requests = server.requests.lock();
    assert!(
        requests[3]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["function"]["name"] == "read")
    );
    assert!(
        requests[3]["messages"]
            .to_string()
            .contains("Read another.txt instead")
    );
    assert!(
        requests[4]["messages"]
            .to_string()
            .contains("STEERED_SOURCE")
    );
}

#[test]
fn recovery_consumes_prefetched_reads_without_relabeling_or_shifting_results() {
    let server = serve(vec![
        open_todo(),
        Reply::Calls(vec![
            ("read", json!({"path":"marker.txt"})),
            ("read", json!({"path":"marker.txt"})),
            ("read", json!({"path":"marker.txt"})),
            ("read", json!({"path":"another.txt"})),
        ]),
        Reply::Call(
            "plan",
            json!({"action":"finish","outcome":"blocked","summary":"Inspected both files","reason":"Which value should change?"}),
        ),
    ]);
    let e = env(&server.url, "auto");
    std::fs::write(e.project.path().join("marker.txt"), "ORIGINAL_SOURCE\n").unwrap();
    std::fs::write(e.project.path().join("another.txt"), "ANOTHER_SOURCE\n").unwrap();
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    assert_eq!(
        a.turn("Inspect both files", &mut Recorder::default())
            .unwrap()
            .outcome,
        TurnOutcome::Blocked
    );
    let messages = a.session().messages();
    let third = messages
        .iter()
        .find(|m| m["tool_call_id"] == "call_2")
        .unwrap();
    let third_content = third["content"].as_str().unwrap();
    assert!(
        third_content.starts_with("[Unchanged read]"),
        "{third_content}"
    );
    assert!(third_content.contains("tool call call_0"));
    assert!(!third_content.contains("ORIGINAL_SOURCE"));
    assert!(!third_content.contains("This call was not executed"));
    let fourth = messages
        .iter()
        .find(|m| m["tool_call_id"] == "call_3")
        .unwrap();
    assert!(
        fourth["content"]
            .as_str()
            .unwrap()
            .contains("ANOTHER_SOURCE")
    );
    assert!(
        !fourth["content"]
            .as_str()
            .unwrap()
            .contains("This call was not executed")
    );
}

#[test]
fn repeated_edit_failures_allow_corrected_arguments_without_a_dummy_mutation() {
    let edit = |id: &str, old: &str| {
        Reply::IdentifiedCall(
            "edit",
            json!({"path":"marker.txt","old_string":old,"new_string":"fixed\n"}),
            id.into(),
        )
    };
    let server = serve(vec![
        open_todo(),
        Reply::IdentifiedCall("read", json!({"path":"marker.txt"}), "original".into()),
        edit("bad-1", "wrong"),
        edit("bad-2", "wrong"),
        edit("bad-3", "wrong"),
        edit("withheld", "original\n"),
        Reply::IdentifiedCall("read", json!({"path":"marker.txt"}), "fresh-check".into()),
        Reply::Call("write", json!({"path":"marker.txt","content":"repaired\n"})),
        edit("corrected", "repaired\n"),
        Reply::Call(
            "plan",
            json!({"action":"finish","outcome":"blocked","summary":"Updated the value","reason":"Which build command should verify this change?"}),
        ),
    ]);
    let mut e = env(&server.url, "auto");
    e.config.edit_mode_override = Some(dial::config::types::EditMode::Replace);
    std::fs::write(e.project.path().join("marker.txt"), "original\n").unwrap();
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    assert_eq!(
        a.turn("Update marker.txt", &mut Recorder::default())
            .unwrap()
            .outcome,
        TurnOutcome::Blocked
    );
    let corrected = a
        .session()
        .messages()
        .into_iter()
        .find(|m| m["tool_call_id"] == "withheld")
        .unwrap();
    assert!(
        !corrected["content"]
            .as_str()
            .unwrap()
            .contains("This call was not executed")
    );
    assert!(
        a.session().messages().iter().any(|message| {
            message["tool_call_id"] == "fresh-check"
                && message["content"]
                    .as_str()
                    .is_some_and(|text| text.contains("fixed"))
        }),
        "the corrected edit must change the file before any later write"
    );
    let requests = server.requests.lock();
    let offered = |index: usize, name: &str| {
        requests[index]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["function"]["name"] == name)
    };
    assert!(offered(5, "edit") && offered(6, "edit"));
    assert!(
        offered(7, "edit"),
        "corrected edit arguments remain available without an unrelated repair"
    );
    assert!(offered(8, "edit"), "a confirmed repair restores edit");
    assert!(
        offered(9, "read"),
        "successful mutation restores verification reads"
    );
    assert_eq!(
        std::fs::read_to_string(e.project.path().join("marker.txt")).unwrap(),
        "fixed\n"
    );
}

#[test]
fn third_identical_read_reports_two_withheld_retries_not_three_executions() {
    let missing = || Reply::Call("read", json!({"path": "missing.txt"}));
    let server = serve(vec![
        missing(),
        missing(),
        missing(),
        Reply::Text("giving up"),
    ]);
    let e = env(&server.url, "ask");
    let mut backend = make_backend(&e.config).unwrap();
    let mut a = agent(&e, &mut backend, None);
    let report = a
        .turn("read missing.txt", &mut Recorder::default())
        .unwrap();
    assert_eq!(report.text, "giving up");
    let requests = server.requests.lock();
    let second = requests[2]["messages"].to_string();
    assert!(second.contains("already failed and was not executed again"));
    assert!(!second.contains("Failed 2 times in a row"));
    let third = requests[3]["messages"].to_string();
    assert!(third.contains("Failed 2 times in a row. Identical failed call withheld"));
    assert_eq!(
        third
            .matches("already failed and was not executed again")
            .count(),
        2
    );
    assert!(!third.contains("failed 3 times with the same arguments"));
}

#[test]
fn malformed_read_gets_immediate_guidance_and_corrected_read_continues() {
    let server = serve(vec![
        Reply::Call("read", json!({"path":"f.txt:1- five"})),
        Reply::Call("read", json!({"path":"f.txt:1-2"})),
        Reply::Text("Recovered and read the requested lines."),
    ]);
    let mut e = env(&server.url, "ask");
    // File handles are off on the local-model profile; this asserts the hosted contract.
    e.config.assistance.local.enabled = false;
    std::fs::write(e.project.path().join("f.txt"), "one\ntwo\n").unwrap();
    let mut backend = make_backend(&e.config).unwrap();
    let mut a = agent(&e, &mut backend, None);
    let report = a
        .turn(
            "Read the first two lines of f.txt",
            &mut Recorder::default(),
        )
        .unwrap();
    assert_eq!(report.text, "Recovered and read the requested lines.");
    let requests = server.requests.lock();
    let feedback = requests[1]["messages"].to_string();
    assert!(feedback.contains("Invalid line selector"), "{feedback}");
    assert!(feedback.contains("Read recovery"), "{feedback}");
    assert!(feedback.contains("offset/limit"), "{feedback}");
    let evidence = requests[2]["messages"].to_string();
    assert!(evidence.contains("[@f1#"), "{evidence}");
}

#[test]
fn malformed_edit_feedback_reaches_the_next_parent_and_child_request() {
    let bad = || {
        Reply::Call(
            "edit",
            json!({"input":"[marker.txt#1234]\nPUT 1.=:\n+fixed\n"}),
        )
    };
    let assert_feedback = |request: &Value| {
        let messages = request["messages"].as_array().unwrap();
        let feedback = messages
            .iter()
            .find(|m| {
                m["role"] == "tool"
                    && m["content"]
                        .as_str()
                        .is_some_and(|s| s.contains("range end:"))
            })
            .expect("the failed tool result must be in the next request");
        let text = feedback["content"].as_str().unwrap();
        assert!(text.contains("PUT 1.=1:"), "{text}");
        assert!(
            text.contains("fix the patch target, not the file"),
            "{text}"
        );
    };

    let parent = serve(vec![
        bad(),
        Reply::Text("Need to correct the patch target."),
    ]);
    let e = env(&parent.url, "auto");
    std::fs::write(e.project.path().join("marker.txt"), "original\n").unwrap();
    run_turn(&e, &mut Recorder::default());
    assert_feedback(&parent.requests.lock()[1]);
    assert_eq!(
        std::fs::read_to_string(e.project.path().join("marker.txt")).unwrap(),
        "original\n"
    );

    let main = serve(vec![
        Reply::Call(
            "agent",
            json!({"action":"run","role":"worker","task":"fix marker.txt","solution_space":"s"}),
        ),
        Reply::Text("Received the failure diagnosis."),
    ]);
    let side = serve(vec![
        bad(),
        Reply::Text("Need to correct the patch target."),
    ]);
    let mut e = env(&main.url, "auto");
    std::fs::write(e.project.path().join("marker.txt"), "original\n").unwrap();
    with_subagent_role(&mut e, &side.url);
    run_turn(&e, &mut Recorder::default());
    assert_feedback(&side.requests.lock()[1]);
    assert_eq!(
        std::fs::read_to_string(e.project.path().join("marker.txt")).unwrap(),
        "original\n"
    );
}

#[test]
fn rereads_do_not_allow_identical_failed_edits_to_loop_forever() {
    let bad = || {
        Reply::Call(
            "edit",
            json!({"input":"[marker.txt#1234]\nPUT 1.=1:\n+x\nunprefixed\n"}),
        )
    };
    let reread = || Reply::Call("read", json!({"path":"marker.txt"}));
    let server = serve(vec![
        bad(),
        reread(),
        bad(),
        reread(),
        bad(),
        reread(),
        bad(),
        Reply::Text("false success"),
    ]);
    let mut e = env(&server.url, "auto");
    e.config.reliability.auto_continue_rounds = 0; // this test exercises the stop itself
    e.config.reliability.enabled = false; // Exercise the existing identical-call guard independently of the earlier contract-round gate.
    std::fs::write(e.project.path().join("marker.txt"), "original\n").unwrap();
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = Recorder::default();
    let report = a
        .turn("fix marker", &mut ui)
        .expect("a stuck turn is reported, not raised as an error");
    assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
    assert_eq!(server.requests.lock().len(), 8);
    assert_eq!(
        std::fs::read_to_string(e.project.path().join("marker.txt")).unwrap(),
        "original\n"
    );
    let messages = a.session().messages();
    assert_eq!(
        messages.iter().filter(|m| m["role"] == "tool").count(),
        7,
        "every tool result is persisted"
    );
}

#[test]
fn repeated_narration_gets_loop_feedback_even_with_different_tool_calls() {
    const NARRATION: &str = "I can see the current version. Let me verify the current state and check the UI header integration.";
    let mut script = (0..3)
        .map(|n| Reply::NarratedCall(NARRATION, "read", json!({"path":format!("source-{n}.txt")})))
        .collect::<Vec<_>>();
    script.push(Reply::Text("The sources are inspected."));
    let server = serve(script);
    let e = env(&server.url, "auto");
    for n in 0..3 {
        std::fs::write(
            e.project.path().join(format!("source-{n}.txt")),
            format!("evidence {n}"),
        )
        .unwrap();
    }
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    a.turn("Inspect three sources", &mut Recorder::default())
        .unwrap();
    assert!(
        server.requests.lock()[3]["messages"]
            .to_string()
            .contains("kind=\\\"repeated_")
    );
}

#[test]
fn completed_edit_preview_rejections_are_bounded_without_a_step_limit() {
    let mut replies: Vec<_> = (0..12)
        .map(|_| {
            Reply::Calls(vec![
                (
                    "write",
                    json!({"path":"must-not-exist.txt","content":"not executed"}),
                ),
                (
                    "edit",
                    json!({"path":"target.txt","old_string":"missing","new_string":"changed"}),
                ),
            ])
        })
        .collect();
    replies.push(Reply::Text("Unexpected completion."));
    let server = serve(replies);
    let mut e = env(&server.url, "auto");
    e.config.harness.max_steps = 0;
    e.config.edit.streaming_abort = true;
    e.config.edit_mode_override = Some(dial::config::types::EditMode::Replace);
    std::fs::write(e.project.path().join("target.txt"), "original\n").unwrap();
    let mut agent = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = Recorder::default();
    let report = agent.turn("Update target.txt", &mut ui).unwrap();
    assert_eq!(report.outcome, TurnOutcome::Incomplete);
    assert!(report.text.contains("8 completed edit previews"));
    assert_eq!(report.steps, 8);
    assert_eq!(server.requests.lock().len(), 8);
    assert!(ui.calls.is_empty(), "the entire rejected batch is withheld");
    assert!(!e.project.path().join("must-not-exist.txt").exists());
    assert_eq!(
        std::fs::read_to_string(e.project.path().join("target.txt")).unwrap(),
        "original\n"
    );
    assert_eq!(agent.metrics().turns_completed, 0);
}

#[test]
fn completed_edit_preview_recovery_keeps_valid_edits_available() {
    let server = serve(vec![
        Reply::Call(
            "edit",
            json!({"path":"target.txt","old_string":"missing","new_string":"changed"}),
        ),
        Reply::Call("read", json!({"path":"target.txt"})),
        Reply::Call(
            "edit",
            json!({"path":"target.txt","old_string":"original","new_string":"changed"}),
        ),
        Reply::Text("Updated target.txt."),
    ]);
    let mut e = env(&server.url, "auto");
    e.config.harness.max_steps = 0;
    e.config.edit.streaming_abort = true;
    e.config.edit_mode_override = Some(dial::config::types::EditMode::Replace);
    std::fs::write(e.project.path().join("target.txt"), "original\n").unwrap();
    let mut agent = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = Recorder::default();
    let report = agent.turn("Update target.txt", &mut ui).unwrap();
    assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
    assert_eq!(server.requests.lock().len(), 4);
    assert_eq!(report.steps, 4, "public steps retain raw attempts");
    assert_eq!(ui.calls, ["read", "edit"]);
    assert_eq!(
        std::fs::read_to_string(e.project.path().join("target.txt")).unwrap(),
        "changed\n"
    );
}
