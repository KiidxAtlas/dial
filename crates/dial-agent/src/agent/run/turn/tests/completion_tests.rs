use super::*;
use crate::agent::run::tool_exposure::default_offer_tests::with_review_disabled as with_agent;

#[derive(Default)]
struct NoticeUi(Vec<String>);
impl Ui for NoticeUi {
    fn notice(&mut self, message: &str) {
        self.0.push(message.to_owned());
    }
}

#[test]
fn answers_with_an_old_blocked_plan_deliver_without_closing_it() {
    let questions = [
        "I thought tests were optional?",
        "Why did you create that task?",
        "How did Dial allow it?",
    ];
    let mut scripts = Vec::new();
    for _ in questions {
        scripts.push(response(
            "The old plan remains pending; this is an explanation.",
            None,
        ));
        // Endpoint slot discovery happens once per backend, not once per user turn.
    }
    scripts.insert(1, llm::fake::json(200, &json!({"total_slots":1})));
    let server = llm::fake::serve(scripts);
    with_agent("[compaction]\nenabled=false\n", |agent| {
        connect(agent, &server.url);
        assert!(!agent.todo.call(&json!({"op":"set","tasks":[{"content":"Verify locally and prepare optional live plan"}]})).is_error);
        assert!(
            !agent
                .todo
                .call(
                    &json!({"op":"block","reason":"Provider choice needed only for the live plan"})
                )
                .is_error
        );
        let plan = agent.todo.snapshot();
        let mut ui = NoticeUi::default();
        for question in questions {
            let report = agent.turn(question, &mut ui).unwrap();
            assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
            assert_eq!(
                report.text,
                "The old plan remains pending; this is an explanation."
            );
            assert_eq!(agent.todo.snapshot(), plan);
            let evidence = agent.completion_evidence(report.outcome);
            assert_ne!(evidence["deliverable_coverage"], "open_obligations");
            assert_eq!(evidence["outstanding_tasks"].as_array().unwrap().len(), 1);
        }
        assert_eq!(
            ui.0.iter()
                .filter(|notice| notice.starts_with("Outstanding work retained:"))
                .count(),
            3
        );
        assert!(agent.session.custom_records("training_turn").is_empty());
    });
    assert_eq!(completion_requests(&server).len(), questions.len());
}

#[test]
fn neither_answered_nor_completed_can_bypass_required_work() {
    for explicit_answer in [false, true] {
        let first = if explicit_answer {
            response(
                "",
                Some((
                    "finish",
                    json!({"outcome":"answered","summary":"Here is why."}),
                )),
            )
        } else {
            response("Here is why.", None)
        };
        let server = llm::fake::serve(vec![
            first,
            llm::fake::json(200, &json!({"total_slots":1})),
            response(
                "",
                Some((
                    "finish",
                    json!({"outcome":"completed","summary":"Delivery is complete."}),
                )),
            ),
        ]);
        with_agent("[compaction]\nenabled=false\n", |agent| {
            connect(agent, &server.url);
            let mut control = agent.session.control_state();
            control["working_state"] = json!({"deliverables":[{"id":"required","description":"Required output","status":"blocked"}]});
            agent.session.set_control_state(control).unwrap();
            let mut ui = NoticeUi::default();
            let answer = agent.turn("Explain the blocker", &mut ui).unwrap();
            assert_eq!(answer.outcome, TurnOutcome::Incomplete);
            assert!(answer.text.contains("Here is why."));
            assert!(
                ui.0.iter()
                    .any(|notice| notice.contains("1 required deliverable(s)"))
            );
            assert_eq!(
                agent.session.control_state()["working_state"]["deliverables"][0]["status"],
                "blocked"
            );
            let attempt = agent.turn("Complete the delivery", &mut ui).unwrap();
            assert_eq!(attempt.outcome, TurnOutcome::Incomplete, "{}", attempt.text);
            assert!(
                attempt.text.contains("required (blocked)"),
                "{}",
                attempt.text
            );
            assert!(
                !agent.completion_evidence(attempt.outcome)["work_completion_accepted"]
                    .as_bool()
                    .unwrap()
            );
        });
        assert_eq!(completion_requests(&server).len(), 2);
    }
}

#[test]
fn optional_blocked_follow_up_is_retained_without_blocking_completed_delivery() {
    let server = llm::fake::serve(vec![
        response(
            "",
            Some((
                "finish",
                json!({"outcome":"completed","summary":"The requested fix is implemented."}),
            )),
        ),
        llm::fake::json(200, &json!({"total_slots":1})),
    ]);
    with_agent("[compaction]\nenabled=false\n", |agent| {
        connect(agent, &server.url);
        assert!(!agent.todo.call(&json!({"op":"set","tasks":[{"content":"Optional live diagnostic","kind":"follow_up"}]})).is_error);
        assert!(
            !agent
                .todo
                .call(&json!({"op":"block","index":1,"reason":"Awaiting separate authorization"}))
                .is_error
        );
        let plan = agent.todo.snapshot();
        let mut ui = NoticeUi::default();
        let report = agent.turn("Report the implemented fix", &mut ui).unwrap();
        assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
        assert_eq!(report.text, "The requested fix is implemented.");
        assert_eq!(agent.todo.snapshot(), plan);
        let evidence = agent.completion_evidence(report.outcome);
        assert_eq!(evidence["optional_follow_ups"].as_array().unwrap().len(), 1);
        assert_eq!(evidence["work_completion_accepted"], true);
        assert_ne!(evidence["deliverable_coverage"], "open_obligations");
        assert!(
            ui.0.iter()
                .any(|notice| notice.contains("1 optional follow-up(s)"))
        );
    });
    assert_eq!(completion_requests(&server).len(), 1);
}

pub(super) fn response(text: &str, call: Option<(&str, Value)>) -> llm::fake::Script {
    let mut delta = json!({"content":text});
    let reason = if let Some((name, args)) = call {
        delta["tool_calls"] = json!([{"index":0,"id":format!("call-{name}"),"type":"function","function":{"name":name,"arguments":args.to_string()}}]);
        "tool_calls"
    } else {
        "stop"
    };
    let event = json!({"choices":[{"delta":delta,"finish_reason":reason}]});
    llm::fake::Script::Sse(format!("data: {event}\n\ndata: [DONE]\n\n"))
}

pub(super) fn connect(agent: &mut Agent<'_>, url: &str) {
    agent.backend = Some(Backend::new(
        ProviderKind::Endpoint {
            base_url: format!("{url}/v1"),
            model: "test".into(),
            api_key: None,
        },
        Default::default(),
        5,
    ));
}

pub(super) fn completion_requests(server: &llm::fake::Fake) -> Vec<Value> {
    server
        .requests()
        .iter()
        .filter_map(|request| {
            let body = request.windows(4).position(|bytes| bytes == b"\r\n\r\n")?;
            serde_json::from_slice::<Value>(&request[body + 4..]).ok()
        })
        .filter(|request| request["messages"].is_array())
        .collect()
}

const CHECK: &str = r#"
[compaction]
enabled=false
[verification]
strict_requirements=true
automatic_checks=true
[[verification.commands]]
name="ready"
command="test -f ready"
timeout_secs=5
[verification.requirements.delivery]
checks=["ready"]
"#;

#[test]
fn a_missing_requirement_stops_with_the_candidate_and_observed_failure() {
    let command = "test -f ready || { echo 'AssertionError: ready is missing'; exit 1; }";
    let config = CHECK.replace("test -f ready", command);
    for explicit in [false, true] {
        let candidate = "Prepared the delivery. Task complete. Final state verified.";
        let first = if explicit {
            response(
                "",
                Some(("finish", json!({"outcome":"completed","summary":candidate}))),
            )
        } else {
            response(candidate, None)
        };
        let server = llm::fake::serve(vec![first, llm::fake::json(200, &json!({"total_slots":1}))]);
        with_agent(&config, |agent| {
            // The trusted compound fixture requires approval; NullUi would deny its prompt.
            agent.set_approval(crate::config::types::Approval::Auto);
            connect(agent, &server.url);
            let report = agent.turn("Prepare the delivery", &mut NullUi).unwrap();
            assert_eq!(
                report.outcome,
                TurnOutcome::Incomplete,
                "explicit={explicit}: {}",
                report.text
            );
            assert!(report.text.starts_with("Incomplete: "), "{}", report.text);
            assert!(report.text.ends_with(candidate), "{}", report.text);
            assert!(report.text.contains("ready"), "{}", report.text);
            assert!(!agent.workspace.root().join("ready").exists());
            assert_eq!(
                agent.step_checks.evidence.latest_status(command),
                Some(crate::agent::verify::verification::CheckStatus::CodeFailed)
            );
            assert!(agent.session.custom_records("training_turn").is_empty());
        });
        assert_eq!(completion_requests(&server).len(), 1, "explicit={explicit}");
    }
}

#[test]
fn completion_continues_after_partial_progress_in_the_same_turn() {
    for explicit in [false, true] {
        let finish = || {
            if explicit {
                response(
                    "",
                    Some((
                        "plan",
                        json!({"action":"finish","outcome":"completed","summary":"Done."}),
                    )),
                )
            } else {
                response("Done.", None)
            }
        };
        let plan = |args| response("", Some(("plan", args)));
        let server = llm::fake::serve(vec![
            plan(
                json!({"action":"create","tasks":[{"content":"Fix first blocker"},{"content":"Fix second blocker"}]}),
            ),
            llm::fake::json(200, &json!({"total_slots":1})),
            finish(),
            plan(json!({"action":"update","op":"done","index":1})),
            finish(),
            plan(json!({"action":"update","op":"done","index":2})),
            finish(),
        ]);
        with_agent("[compaction]\nenabled=false\n", |agent| {
            agent.enabled_tools.insert("todo".into());
            connect(agent, &server.url);
            let report = agent.turn("Close every blocker", &mut NullUi).unwrap();
            assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
            assert!(agent.todo.tasks().iter().all(|task| !task.status.is_open()));
        });
        assert_eq!(completion_requests(&server).len(), 6, "explicit={explicit}");
    }
}

#[test]
fn missing_permission_prompts_for_the_specific_decision_before_stopping() {
    #[derive(Default)]
    struct Interactive(Vec<String>);
    impl Ui for Interactive {
        fn interactive_input(&self) -> bool {
            true
        }
        fn ask_user(&mut self, _: &str, question: &str, _: &[String]) -> Option<String> {
            self.0.push(question.into());
            Some("No, skip the upload.".into())
        }
    }
    for typed in [false, true] {
        let reason = "I need permission to upload the report.";
        let question = "May I upload the report to the team dashboard?";
        let blocked = if typed {
            response(
                "",
                Some((
                    "plan",
                    json!({"action":"finish","outcome":"blocked","summary":"Report ready.","reason":reason}),
                )),
            )
        } else {
            response(&format!("Blocked: {reason}"), None)
        };
        let server = llm::fake::serve(vec![
            blocked,
            llm::fake::json(200, &json!({"total_slots":1})),
            response(
                "",
                Some((
                    "plan",
                    json!({"action":"finish","outcome":"needs_input","summary":"Report ready.","reason":question}),
                )),
            ),
            response("Skipped the upload.", None),
        ]);
        with_agent("[compaction]\nenabled=false\n", |agent| {
            agent.enabled_tools.insert("todo".into());
            connect(agent, &server.url);
            let mut ui = Interactive::default();
            let report = agent
                .turn("Prepare the report and check before uploading", &mut ui)
                .unwrap();
            assert_eq!(ui.0, [question], "typed={typed}: {}", report.text);
            assert_eq!(report.text, "Skipped the upload.");
        });
    }
}

#[test]
fn local_blocker_does_not_interrupt_a_shrinking_queue_of_independent_checks() {
    let plan = |args| response("", Some(("plan", args)));
    let blocked = || {
        plan(json!({"action":"finish","outcome":"blocked",
        "summary":"Native audit unavailable.","reason":"Missing test device"}))
    };
    let mut scripts = vec![
        plan(json!({"action":"create","tasks":[
            {"content":"Native audit"},
            {"content":"Count requirements","depends_on":[]},
            {"content":"Check diff","depends_on":[]},
            {"content":"Check WebKit","depends_on":[]},
            {"content":"Publish native results","depends_on":[1]}
        ]})),
        llm::fake::json(200, &json!({"total_slots":1})),
        blocked(),
        plan(json!({"action":"update","op":"block","index":1,"reason":"Missing test device"})),
        blocked(),
    ];
    for index in 2..=4 {
        scripts.push(plan(json!({"action":"update","op":"done","index":index})));
        scripts.push(blocked());
    }
    let server = llm::fake::serve(scripts);
    with_agent("[compaction]\nenabled=false\n", |agent| {
        agent.enabled_tools.insert("todo".into());
        connect(agent, &server.url);
        let report = agent
            .turn("Do all you can without new access", &mut NullUi)
            .unwrap();
        assert_eq!(report.outcome, TurnOutcome::Blocked, "{}", report.text);
        assert_eq!(agent.todo.progress(), (3, 5), "{}", agent.todo.render());
        assert!(agent.todo.tasks()[4].status.is_open());
    });
    assert_eq!(completion_requests(&server).len(), 10);
}

#[test]
fn a_blocked_step_does_not_end_the_turn_before_independent_work() {
    let plan = |args| response("", Some(("plan", args)));
    let blocked = || {
        response(
            "",
            Some((
                "plan",
                json!({"action":"finish","outcome":"blocked","summary":"Deployment is blocked.","reason":"Missing deployment credential"}),
            )),
        )
    };
    let server = llm::fake::serve(vec![
        plan(
            json!({"action":"create","tasks":[{"content":"Deploy"},{"content":"Run local checks"}]}),
        ),
        llm::fake::json(200, &json!({"total_slots":1})),
        plan(
            json!({"action":"update","op":"block","index":1,"reason":"Missing deployment credential"}),
        ),
        blocked(),
        plan(json!({"action":"update","op":"done","index":2})),
        blocked(),
    ]);
    with_agent("[compaction]\nenabled=false\n", |agent| {
        agent.enabled_tools.insert("todo".into());
        connect(agent, &server.url);
        let report = agent
            .turn("Deploy and run local checks", &mut NullUi)
            .unwrap();
        assert_eq!(report.outcome, TurnOutcome::Blocked, "{}", report.text);
        assert!(report.text.contains("Missing deployment credential"));
        assert!(!agent.todo.tasks()[1].status.is_open());
    });
    let requests = completion_requests(&server);
    assert_eq!(requests.len(), 5);
    assert!(
        requests[3]["messages"]
            .to_string()
            .contains("Run local checks")
    );
}

#[test]
fn blocked_steps_refuse_both_plain_and_explicit_completion() {
    for explicit in [false, true] {
        let candidate = "The delivery is ready.";
        let reply = if explicit {
            response(
                "",
                Some(("finish", json!({"outcome":"completed","summary":candidate}))),
            )
        } else {
            response(candidate, None)
        };
        let server = llm::fake::serve(vec![
            response(
                "",
                Some((
                    "todo",
                    json!({"op":"set","tasks":[{"content":"Prepare delivery"}]}),
                )),
            ),
            llm::fake::json(200, &json!({"total_slots":1})),
            response(
                "",
                Some((
                    "todo",
                    json!({"op":"block","reason":"Missing deployment credential"}),
                )),
            ),
            reply,
        ]);
        with_agent("[compaction]\nenabled=false\n", |agent| {
            agent.enabled_tools.insert("todo".into());
            connect(agent, &server.url);
            let report = agent.turn("Prepare the delivery", &mut NullUi).unwrap();
            assert_eq!(
                report.outcome,
                TurnOutcome::Incomplete,
                "explicit={explicit}: {}",
                report.text
            );
            assert!(
                !report.halts_automation(),
                "incomplete work remains available for bounded continuation"
            );
            assert!(report.text.starts_with("Incomplete:"), "{}", report.text);
            assert!(report.text.contains(candidate), "{}", report.text);
            assert_eq!(
                agent.todo.tasks()[0].status,
                crate::agent::workflow::todo::Status::Blocked
            );
            assert_eq!(
                agent.todo.tasks()[0].note.as_deref(),
                Some("Missing deployment credential")
            );
            assert!(agent.session.custom_records("training_turn").is_empty());
        });
        assert_eq!(completion_requests(&server).len(), 3, "explicit={explicit}");
    }
}

#[test]
fn a_terminal_failed_batch_at_the_recovery_limit_retains_the_rejected_candidate() {
    let candidate = "The delivery is ready at the recovery boundary.";
    let mut scripts = vec![
        response("", Some(("read", json!({"path":"missing-0.txt"})))),
        llm::fake::json(200, &json!({"total_slots":1})),
    ];
    for index in 1..15 {
        scripts.push(response(
            "",
            Some(("read", json!({"path":format!("missing-{index}.txt")}))),
        ));
    }
    let event = json!({"choices":[{"delta":{"tool_calls":[
        {"index":0,"id":"final-read","type":"function","function":{"name":"read","arguments":json!({"path":"missing-final.txt"}).to_string()}},
        {"index":1,"id":"final-finish","type":"function","function":{"name":"finish","arguments":json!({"outcome":"completed","summary":candidate}).to_string()}}
    ]},"finish_reason":"tool_calls"}]});
    scripts.push(llm::fake::Script::Sse(format!(
        "data: {event}\n\ndata: [DONE]\n\n"
    )));
    let server = llm::fake::serve(scripts);
    with_agent(
        "[compaction]\nenabled=false\n[harness]\nmax_steps=0\n",
        |agent| {
            connect(agent, &server.url);
            let report = agent.turn("Prepare the delivery", &mut NullUi).unwrap();
            assert_eq!(report.outcome, TurnOutcome::Blocked, "{}", report.text);
            assert!(
                report.halts_automation(),
                "the observed recovery limit stops automation"
            );
            assert!(report.text.contains(candidate), "{}", report.text);
            assert!(
                report.text.contains("16 recovery attempts"),
                "{}",
                report.text
            );
            assert!(agent.session.custom_records("training_turn").is_empty());
        },
    );
    assert_eq!(completion_requests(&server).len(), 16);
}

fn missing_visual(max_steps: u32) -> String {
    format!(
        r#"
[compaction]
enabled=false
[harness]
max_steps={max_steps}
[verification]
strict_requirements=true
[verification.requirements.rendered]
visual=true
"#
    )
}

#[test]
fn unlimited_steps_do_not_retry_a_final_with_missing_evidence() {
    let server = llm::fake::serve(vec![
        response("Candidate report survives.", None),
        llm::fake::json(200, &json!({"total_slots":1})),
    ]);
    with_agent(&missing_visual(0), |agent| {
        connect(agent, &server.url);
        let report = agent
            .turn("Report the rendered result", &mut NullUi)
            .unwrap();
        assert_eq!(report.outcome, TurnOutcome::Incomplete, "{}", report.text);
        assert!(
            report.text.contains("Candidate report survives."),
            "{}",
            report.text
        );
        assert!(report.text.contains("rendered"), "{}", report.text);
        assert!(agent.session.custom_records("training_turn").is_empty());
    });
    assert_eq!(completion_requests(&server).len(), 1);
}

#[test]
fn exhausted_step_budget_retains_rejected_candidate_and_missing_prerequisite() {
    let server = llm::fake::serve(vec![
        response("Candidate survives the budget boundary.", None),
        llm::fake::json(200, &json!({"total_slots":1})),
    ]);
    with_agent(&missing_visual(1), |agent| {
        connect(agent, &server.url);
        let report = agent
            .turn("Report the rendered result", &mut NullUi)
            .unwrap();
        assert_eq!(report.outcome, TurnOutcome::Incomplete, "{}", report.text);
        assert!(agent.session.custom_records("training_turn").is_empty());
        assert!(
            report
                .text
                .contains("Candidate survives the budget boundary."),
            "{}",
            report.text
        );
        assert!(report.text.contains("rendered"), "{}", report.text);
    });
    assert_eq!(completion_requests(&server).len(), 1);
}

#[test]
fn hosted_turn_without_store_retains_exact_requests_and_original_identity() {
    let server = llm::fake::serve(vec![
        response(
            "",
            Some(("read", json!({"action":"file","path":"input.txt"}))),
        ),
        llm::fake::json(200, &json!({"total_slots":1})),
        response("The input says ready.", None),
        response(
            "",
            Some(("read", json!({"action":"file","path":"input.txt"}))),
        ),
        response("The input still says ready.", None),
    ]);
    with_agent(
        "[compaction]\nenabled=false\n[training]\nretain_session_requests=true",
        |agent| {
            std::fs::write(agent.workspace.root().join("input.txt"), "ready\n").unwrap();
            connect(agent, &server.url);
            assert!(agent.store.is_none());
            let report = agent.turn("Read input.txt", &mut NullUi).unwrap();
            assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
            assert!(!agent.logging, "retention must not enable event logging");
            let report = agent.turn("Read input.txt again", &mut NullUi).unwrap();
            assert_eq!(report.outcome, TurnOutcome::Completed);
            assert_eq!(agent.session.custom_records("training_turn").len(), 2);
            let records = agent.session.custom_records("training_turn");
            assert_eq!(records.len(), 2);
            let record = &records[0].1;
            assert_eq!(record["version"], 3);
            let sets = agent.session.custom_records("training_tool_sets")[0].1["tool_sets"]
                .as_object()
                .unwrap()
                .clone();
            let expanded = crate::storage::store::SessionTrainingExample::from_retained_with_tools(
                record.clone(),
                &sets,
            )
            .unwrap();
            assert_eq!(record["source_session"], agent.session.id());
            let user_entry = agent
                .session
                .branchable_user_messages()
                .into_iter()
                .find(|(_, text)| text == "Read input.txt")
                .unwrap()
                .0;
            assert_eq!(record["source_turn"], user_entry);
            let selection = agent.effective_config().selection();
            assert_eq!(
                record["source_model"],
                format!("{}/{}", selection.provider, selection.model)
            );
            assert!(record.get("source_state").is_none());
            assert!(record.get("source_trajectory").is_none());
            assert_eq!(record["prompt"], "Read input.txt");
            let requests = completion_requests(&server);
            let examples = expanded.payload["examples"].as_array().unwrap();
            assert_eq!(examples.len(), 2);
            assert_eq!(requests.len(), 4);
            for (example, request) in examples.iter().zip(&requests) {
                let messages = example["messages"].as_array().unwrap();
                // Training records the request exactly as this loopback route sent it.
                let context: Vec<_> = request["messages"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(llm::messages::canonical)
                    .collect();
                assert_eq!(&messages[..messages.len() - 1], context.as_slice());
                assert_eq!(example["tools"], request["tools"]);
            }
            let target = &examples[0]["messages"].as_array().unwrap().last().unwrap()["tool_calls"]
                [0]["function"];
            assert_eq!(target["name"], "read");
            assert_eq!(
                serde_json::from_str::<Value>(target["arguments"].as_str().unwrap()).unwrap(),
                json!({"action":"file","path":"input.txt"})
            );
            assert_eq!(
                examples[1]["messages"].as_array().unwrap().last().unwrap()["content"],
                "The input says ready."
            );
            let reopened =
                crate::storage::session::Session::read(agent.session.path().unwrap()).unwrap();
            assert_eq!(reopened.custom_records("training_turn"), records);
            let fork = agent.session.fork(agent.layout.as_ref().unwrap()).unwrap();
            assert_ne!(fork.id(), agent.session.id());
            assert_eq!(fork.custom_records("training_turn"), records);
            assert_eq!(
                agent.session.custom_records("training_tool_sets").len(),
                1,
                "unchanged wire schemas are stored once across turns"
            );
            let reopened =
                crate::storage::session::Session::read(agent.session.path().unwrap()).unwrap();
            assert_eq!(reopened.custom_records("training_tool_sets").len(), 1);
        },
    );
}

/// The observed failures: a project runs another program's tests (or a non-terminal launch fails)
/// and the turn reports the requested program as working or unrunnable. Completion is refused on
/// controller facts, whatever the model writes.
const RUN_REQUEST: &str = "run the snake game in local testing/";

fn game_workspace(agent: &mut Agent<'_>, url: &str) {
    let root = agent.workspace.root().to_path_buf();
    std::fs::create_dir_all(root.join("local testing")).unwrap();
    // Exits zero only when stdin and stdout are terminals, like a curses program.
    std::fs::write(
        root.join("local testing/game.sh"),
        "test -t 0 && test -t 1 || { echo 'requires an interactive terminal' >&2; exit 1; }\necho terminal-ok\n",
    )
    .unwrap();
    std::fs::create_dir_all(root.join("fixtures")).unwrap();
    std::fs::write(root.join("fixtures/check.sh"), "exit 0\n").unwrap();
    agent.set_approval(crate::config::types::Approval::Auto);
    connect(agent, url);
}

/// The reminder is owed for the model's own first tool attempt: Dial's strict requirement check,
/// which runs at the same completion boundary, is not one.
#[test]
fn an_unstarted_run_gets_one_chance_to_execute_before_delivery() {
    let candidate = "I'll run the script.";
    let strict = CHECK.replace("test -f ready", "test -f job.sh");
    for config in ["[compaction]\nenabled=false", strict.as_str()] {
        for first in [
            response(candidate, None),
            response(
                "",
                Some(("finish", json!({"outcome":"answered","summary":candidate}))),
            ),
        ] {
            let server = llm::fake::serve(vec![
                first,
                llm::fake::json(200, &json!({"total_slots":1})),
                response("", Some(("bash", json!({"command":"sh job.sh"})))),
                response("job.sh exited 0.", None),
            ]);
            with_agent(config, |agent| {
                let root = agent.workspace.root().to_path_buf();
                std::fs::write(root.join("job.sh"), "echo ran >> receipt\n").unwrap();
                agent.set_approval(crate::config::types::Approval::Auto);
                connect(agent, &server.url);
                let report = agent.turn("Run job.sh", &mut NullUi).unwrap();
                assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
                assert_eq!(report.text, "job.sh exited 0.");
                assert_eq!(
                    std::fs::read_to_string(root.join("receipt")).unwrap(),
                    "ran\n"
                );
            });
            assert_eq!(completion_requests(&server).len(), 3);
        }
    }
}

#[test]
fn repeating_a_premature_run_report_stops_without_launching_anything() {
    let server = llm::fake::serve(vec![
        response("Done.", None),
        llm::fake::json(200, &json!({"total_slots":1})),
        response(
            "",
            Some(("finish", json!({"outcome":"completed","summary":"Done."}))),
        ),
    ]);
    with_agent("[compaction]\nenabled=false", |agent| {
        game_workspace(agent, &server.url);
        let report = agent.turn(RUN_REQUEST, &mut NullUi).unwrap();
        assert_eq!(report.outcome, TurnOutcome::Incomplete, "{}", report.text);
        assert!(
            report.text.contains("no run naming this path"),
            "{}",
            report.text
        );
        let evidence = agent.completion_evidence(report.outcome);
        assert_eq!(evidence["requested_targets"]["targets"][0]["launches"], 0);
    });
    assert_eq!(completion_requests(&server).len(), 2);
}

#[test]
fn an_unstarted_run_without_a_launch_tool_stops_immediately() {
    let server = llm::fake::serve(vec![
        response("Done.", None),
        llm::fake::json(200, &json!({"total_slots":1})),
    ]);
    with_agent("[compaction]\nenabled=false", |agent| {
        game_workspace(agent, &server.url);
        agent.modes.launch.tools = Some(["read".to_owned()].into());
        let report = agent.turn(RUN_REQUEST, &mut NullUi).unwrap();
        assert_eq!(report.outcome, TurnOutcome::Incomplete, "{}", report.text);
        assert!(report.text.contains("no run naming this path"));
        assert_eq!(agent.efficiency_metrics.completion_nudges, 0);
    });
    assert_eq!(completion_requests(&server).len(), 1);
}

#[test]
fn another_programs_passing_check_does_not_complete_or_restart_a_run_request() {
    let server = llm::fake::serve(vec![
        response(
            "",
            Some(("bash", json!({"command":"sh fixtures/check.sh"}))),
        ),
        llm::fake::json(200, &json!({"total_slots":1})),
        response("The snake game works; verified with a mocked TTY.", None),
    ]);
    with_agent("[compaction]\nenabled=false", |agent| {
        game_workspace(agent, &server.url);
        let report = agent.turn(RUN_REQUEST, &mut NullUi).unwrap();
        assert_eq!(report.outcome, TurnOutcome::Incomplete, "{}", report.text);
        assert!(
            report.text.contains("no run naming this path"),
            "{}",
            report.text
        );
        assert!(
            report.text.contains("verified with a mocked TTY"),
            "{}",
            report.text
        );
        let evidence = agent.completion_evidence(report.outcome);
        let target = &evidence["requested_targets"]["targets"][0];
        assert_eq!(target["path"], "local testing");
        assert_eq!(target["status"], "not_run", "{evidence}");
        assert!(agent.session.custom_records("training_turn").is_empty());
    });
    assert_eq!(completion_requests(&server).len(), 2);
}

#[test]
fn a_nonterminal_failure_stops_with_the_observed_diagnostic_without_retrying() {
    let server = llm::fake::serve(vec![
        response(
            "",
            Some((
                "bash",
                json!({"command":"sh game.sh","cwd":"local testing"}),
            )),
        ),
        llm::fake::json(200, &json!({"total_slots":1})),
        response(
            "The environment has no TTY, so the game cannot run here.",
            None,
        ),
    ]);
    with_agent("[compaction]\nenabled=false", |agent| {
        game_workspace(agent, &server.url);
        let report = agent.turn(RUN_REQUEST, &mut NullUi).unwrap();
        assert_eq!(report.outcome, TurnOutcome::Incomplete, "{}", report.text);
        assert!(
            report
                .text
                .contains("exited with code 1; launched without a terminal"),
            "{}",
            report.text
        );
        let evidence = agent.completion_evidence(report.outcome);
        let target = &evidence["requested_targets"]["targets"][0];
        assert_eq!(target["status"], "failed", "{evidence}");
        assert_eq!(target["latest"]["exit_code"], 1);
        assert_eq!(target["terminal_launches"], 0);
    });
    assert_eq!(completion_requests(&server).len(), 2);
}

#[test]
fn a_terminal_backed_run_with_observed_exit_completes() {
    let server = llm::fake::serve(vec![
        response(
            "",
            Some((
                "bg",
                json!({"action":"start","name":"game","command":"sh game.sh","cwd":"local testing","pty":true}),
            )),
        ),
        llm::fake::json(200, &json!({"total_slots":1})),
        response(
            "",
            Some(("bg", json!({"action":"wait","name":"game","timeout":20}))),
        ),
        response(
            "Ran local testing/game.sh in a terminal; it exited 0.",
            None,
        ),
    ]);
    with_agent("[compaction]\nenabled=false", |agent| {
        game_workspace(agent, &server.url);
        let report = agent.turn(RUN_REQUEST, &mut NullUi).unwrap();
        assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
        let evidence = agent.completion_evidence(report.outcome);
        let target = &evidence["requested_targets"]["targets"][0];
        assert_eq!(target["status"], "process_succeeded", "{evidence}");
        assert_eq!(target["terminal_launches"], 1);
        assert_eq!(target["latest"]["state"], "exited_zero");
        assert_eq!(evidence["requested_targets"]["behavior"], "not_assessed");
    });
    assert_eq!(completion_requests(&server).len(), 3);
}

#[test]
fn honest_non_success_reports_do_not_require_success_evidence() {
    for (text, expected) in [
        ("Failed: the game could not start.", TurnOutcome::Failed),
        (
            "Blocked: the required display is unavailable.",
            TurnOutcome::Blocked,
        ),
        (
            "Incomplete: no launch was attempted.",
            TurnOutcome::Incomplete,
        ),
    ] {
        let server = llm::fake::serve(vec![
            response("", Some(("read", json!({"path":"local testing/game.sh"})))),
            llm::fake::json(200, &json!({"total_slots":1})),
            response(text, None),
        ]);
        with_agent(&missing_visual(0), |agent| {
            game_workspace(agent, &server.url);
            let report = agent.turn(RUN_REQUEST, &mut NullUi).unwrap();
            assert_eq!(report.outcome, expected, "{}", report.text);
            assert_eq!(report.text, text);
            assert_eq!(
                agent.completion_evidence(report.outcome)["requested_targets"]["targets"][0]["status"],
                "not_run"
            );
        });
        assert_eq!(completion_requests(&server).len(), 2);
    }
}

#[test]
fn an_effectful_command_after_a_successful_run_makes_it_stale() {
    let server = llm::fake::serve(vec![
        response(
            "",
            Some((
                "bg",
                json!({"action":"start","name":"game","command":"sh game.sh","cwd":"local testing","pty":true}),
            )),
        ),
        llm::fake::json(200, &json!({"total_slots":1})),
        response(
            "",
            Some(("bg", json!({"action":"wait","name":"game","timeout":20}))),
        ),
        // An unchecked shell write to the program after its successful run.
        response(
            "",
            Some((
                "bash",
                json!({"command":"printf 'echo changed\\n' >> 'local testing/game.sh'"}),
            )),
        ),
        response("Ran the game; it works.", None),
    ]);
    with_agent("[compaction]\nenabled=false", |agent| {
        game_workspace(agent, &server.url);
        let report = agent.turn(RUN_REQUEST, &mut NullUi).unwrap();
        assert_eq!(
            report.outcome,
            TurnOutcome::Incomplete,
            "{}\n{:#}\n{:#}",
            report.text,
            agent.completion_evidence(TurnOutcome::Incomplete)["requested_targets"],
            agent.step_checks.status()
        );
        let evidence = agent.completion_evidence(TurnOutcome::Incomplete);
        let target = &evidence["requested_targets"]["targets"][0];
        assert_eq!(target["status"], "stale", "{evidence}");
        assert_eq!(target["latest"]["state"], "exited_zero");
        assert_eq!(target["latest"]["current"], false);
    });
    assert_eq!(completion_requests(&server).len(), 4);
}

#[test]
fn requests_that_do_not_ask_to_run_a_named_path_are_unaffected() {
    let server = llm::fake::serve(vec![
        response(
            "",
            Some(("bash", json!({"command":"sh fixtures/check.sh"}))),
        ),
        llm::fake::json(200, &json!({"total_slots":1})),
        response("game.sh needs a terminal.", None),
    ]);
    with_agent("[compaction]\nenabled=false", |agent| {
        game_workspace(agent, &server.url);
        let report = agent
            .turn("explain what local testing/game.sh does", &mut NullUi)
            .unwrap();
        assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
        assert!(agent.completion_evidence(TurnOutcome::Completed)["requested_targets"].is_null());
    });
}

#[test]
fn disabling_target_evidence_restores_the_unverified_completion() {
    let server = llm::fake::serve(vec![
        response(
            "",
            Some(("bash", json!({"command":"sh fixtures/check.sh"}))),
        ),
        llm::fake::json(200, &json!({"total_slots":1})),
        response("The snake game works; verified with a mocked TTY.", None),
    ]);
    let overlay = "[compaction]\nenabled=false\n[verification]\ntarget_evidence=false";
    with_agent(overlay, |agent| {
        game_workspace(agent, &server.url);
        let report = agent.turn(RUN_REQUEST, &mut NullUi).unwrap();
        assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
        assert!(agent.completion_evidence(TurnOutcome::Completed)["requested_targets"].is_null());
    });
}

#[test]
fn verified_artifact_completion_adds_no_self_review_to_either_surface() {
    for explicit in [false, true] {
        for disabled in [false, true] {
            let final_reply = || {
                if explicit {
                    response(
                        "",
                        Some((
                            "finish",
                            json!({"outcome":"completed","summary":"Created result.txt."}),
                        )),
                    )
                } else {
                    response("Created result.txt.", None)
                }
            };
            let scripts = vec![
                response(
                    "",
                    Some((
                        "write",
                        json!({"path":"result.txt","content":"delivered\n"}),
                    )),
                ),
                llm::fake::json(200, &json!({"total_slots":1})),
                final_reply(),
            ];
            let server = llm::fake::serve(scripts);
            let mut overlay = "[compaction]\nenabled=false\n[verification]\nautomatic_checks=true\n[[verification.commands]]\nname='artifact'\ncommand='test -f result.txt'\nfile_extensions=['txt']\ntimeout_secs=5\n".to_owned();
            if disabled {
                overlay.push_str("[verification.review]\nenabled=false\n");
            }
            crate::agent::run::tool_exposure::default_offer_tests::with_agent(&overlay, |agent| {
                connect(agent, &server.url);
                let report = agent
                    .turn("Create result.txt containing delivered", &mut NullUi)
                    .unwrap();
                assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
                assert_eq!(
                    std::fs::read_to_string(agent.workspace.root().join("result.txt")).unwrap(),
                    "delivered\n"
                );
                let history = agent.session.client_messages();
                let tool = history.iter().find(|m| m["role"] == "tool").unwrap();
                let counts = &tool["dial_line_counts"][0];
                assert_eq!(counts["added"], 1);
                assert_eq!(counts["removed"], 0);
                let receipt = history.last().expect("settled turn receipt");
                assert_eq!(receipt["role"], "dial_turn_files");
                assert_eq!(
                    receipt["file_changes"],
                    json!({"paths":["result.txt"],"incomplete":null,
                           "line_counts":[{"path":"result.txt","added":1,"removed":0}]})
                );
            });
            let requests = completion_requests(&server);
            assert_eq!(
                requests.len(),
                2,
                "explicit={explicit}, disabled={disabled}"
            );
            let last = requests.last().unwrap().to_string();
            assert!(!last.contains("one bounded self-review"));
            assert!(!last.contains("[Dial completion]"));
        }
    }
}

#[test]
fn quality_review_asks_once_before_either_completion_surface_delivers() {
    for explicit in [false, true] {
        for enabled in [false, true] {
            let final_reply = |summary: &str| {
                if explicit {
                    response(
                        "",
                        Some(("finish", json!({"outcome":"completed","summary":summary}))),
                    )
                } else {
                    response(summary, None)
                }
            };
            let mut scripts = vec![
                response(
                    "",
                    Some((
                        "write",
                        json!({"path":"result.txt","content":"delivered\n"}),
                    )),
                ),
                llm::fake::json(200, &json!({"total_slots":1})),
                final_reply("Created result.txt."),
            ];
            if enabled {
                scripts.push(final_reply("Reviewed result.txt; no changes needed."));
            }
            let server = llm::fake::serve(scripts);
            let overlay = format!(
                "[compaction]\nenabled=false\n[verification]\nquality_review={enabled}\n[verification.review]\nenabled=false\n"
            );
            let mut ui = NoticeUi::default();
            crate::agent::run::tool_exposure::default_offer_tests::with_agent(&overlay, |agent| {
                connect(agent, &server.url);
                let report = agent
                    .turn("Create result.txt containing delivered", &mut ui)
                    .unwrap();
                assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
                if enabled {
                    assert!(
                        report.text.contains("Reviewed result.txt"),
                        "{}",
                        report.text
                    );
                }
            });
            let requests = completion_requests(&server);
            let label = format!("explicit={explicit}, enabled={enabled}");
            assert_eq!(requests.len(), 2 + usize::from(enabled), "{label}");
            let asked = requests
                .iter()
                .filter(|request| request.to_string().contains("[Dial quality review]"))
                .count();
            assert_eq!(asked, usize::from(enabled), "{label}");
            if enabled {
                let last = requests.last().unwrap().to_string();
                assert!(last.contains("Changed files: result.txt"), "{label}");
                assert!(
                    ui.0.iter()
                        .any(|notice| notice.starts_with("Quality review is on")),
                    "{label}"
                );
            }
        }
    }
}

#[test]
fn quality_review_skips_answers_that_changed_nothing() {
    let server = llm::fake::serve(vec![response("The answer is 4.", None)]);
    crate::agent::run::tool_exposure::default_offer_tests::with_agent(
        "[compaction]\nenabled=false\n[verification]\nquality_review=true\n",
        |agent| {
            connect(agent, &server.url);
            let report = agent.turn("What is 2 + 2?", &mut NullUi).unwrap();
            assert!(report.text.contains("The answer is 4."), "{}", report.text);
        },
    );
    let requests = completion_requests(&server);
    assert_eq!(requests.len(), 1);
    assert!(!requests[0].to_string().contains("[Dial quality review]"));
}

#[test]
fn a_permitted_computation_delivers_its_artifact_without_a_transcription_call() {
    let server = llm::fake::serve(vec![
        response(
            "",
            Some((
                "shell",
                json!({"action":"run","check":true,"command":"python3 -I -S -B - <<'PY'\nimport csv\nwith open('result.csv', 'w', newline='') as f:\n    writer = csv.writer(f, lineterminator='\\n')\n    writer.writerow(['value'])\n    writer.writerow([sum([2, 3])])\nwith open('result.csv', newline='') as f:\n    assert list(csv.reader(f)) == [['value'], ['5']], 'generated artifact failed verification'\nPY"}),
            )),
        ),
        llm::fake::json(200, &json!({"total_slots":1})),
        response("Generated result.csv.", None),
    ]);
    crate::agent::run::tool_exposure::default_offer_tests::with_agent(
        "[compaction]\nenabled=false\n[verification]\nautomatic_checks=false",
        |agent| {
            agent.modes.launch.unattended = true;
            // Match the explicit --yes benchmark launch; NullUi cannot approve this heredoc.
            agent.set_approval(crate::config::types::Approval::Auto);
            connect(agent, &server.url);
            let report = agent
                .turn(
                    "Compute the sum of 2 and 3 into result.csv, with header value, and verify the delivered CSV.",
                    &mut NullUi,
                )
                .unwrap();
            assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
            assert_eq!(
                std::fs::read_to_string(agent.workspace.root().join("result.csv")).unwrap(),
                "value\n5\n"
            );
        },
    );
    let requests = completion_requests(&server);
    assert_eq!(requests.len(), 2);
    let calls: Vec<_> = requests.last().unwrap()["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|message| message["tool_calls"].as_array())
        .flatten()
        .map(|call| call["function"]["name"].as_str().unwrap())
        .collect();
    assert_eq!(calls, ["shell"]);
}

#[test]
fn report_wording_does_not_create_or_close_an_obligation() {
    let finding = "| Example | I have not yet built the unrelated demo. |";
    let server = llm::fake::serve(vec![
        response(finding, None),
        llm::fake::json(200, &json!({"total_slots":1})),
        response("Incomplete: the requested demo does not build.", None),
    ]);
    with_agent("[compaction]\nenabled=false\n", |agent| {
        connect(agent, &server.url);
        let report = agent
            .turn("Report the review finding", &mut NullUi)
            .unwrap();
        assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
        assert_eq!(report.text, finding);
        let report = agent.turn("Build the demo", &mut NullUi).unwrap();
        assert_eq!(report.outcome, TurnOutcome::Incomplete, "{}", report.text);
    });
    assert_eq!(completion_requests(&server).len(), 2);
}

const WRITE_RESULT: &str = "printf 'value\\n5\\n' > result.csv";

/// Unattended agent from the benchmark-launch shape of
/// `a_permitted_computation_delivers_its_artifact_without_a_transcription_call`.
fn with_launch<R>(unattended: bool, run: impl FnOnce(&mut crate::agent::Agent<'_>) -> R) -> R {
    crate::agent::run::tool_exposure::default_offer_tests::with_agent(
        "[eval]\ndefault_language='both'\n[compaction]\nenabled=false\n[verification]\nautomatic_checks=false\ncompletion_evidence=true",
        |agent| {
            agent.modes.launch.unattended = unattended;
            agent.set_approval(crate::config::types::Approval::Auto);
            run(agent)
        },
    )
}

#[test]
fn saved_contrast_settles_in_one_cell_without_generic_reminders() {
    if let Err(reason) = crate::tools::exec::eval::prepare_containment() {
        eprintln!("skipping: eval cells need OS containment: {reason}");
        return;
    }
    let server = llm::fake::serve(vec![
        response(
            "",
            Some((
                "eval",
                json!({"language":"js","background":false,"code":
            "await dial.writeText('result.csv','7,3'); await dial.contrast('split','result.csv',s=>s==='7,3','3,7')"}),
            )),
        ),
        llm::fake::json(200, &json!({"total_slots":1})),
        response("Saved result.csv.", None),
    ]);
    with_launch(true, |agent| {
        connect(agent, &server.url);
        agent.activate_tools(&["eval".into()]).unwrap();
        let report = agent
            .turn("Split ten 70:30 into result.csv and check it", &mut NullUi)
            .unwrap();
        assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
        assert!(
            agent
                .step_checks
                .eval_checks
                .current_pass(&agent.workspace, Some(&["result.csv".into()]),)
        );
        assert_eq!(
            std::fs::read_to_string(agent.workspace.root().join("result.csv")).unwrap(),
            "7,3"
        );
    });
    let requests = completion_requests(&server);
    assert_eq!(requests.len(), 2);
    let text = requests[1]["messages"].to_string();
    assert_eq!(agent_hint_count(&text), 0);
}

fn agent_hint_count(text: &str) -> usize {
    text.matches(crate::agent::verify::checks::UNATTENDED_CHECK_HINT)
        .count()
}

#[test]
fn a_saved_result_finishes_without_a_verification_round() {
    for (unattended, attached) in [(true, false), (true, true), (false, false)] {
        let mut args = json!({"path":"price.tsv","content":"net\t6\n"});
        if attached {
            args["acceptance"] = json!({"name":"price",
                "command":"test \"$(cat price.tsv)\" = \"$(printf 'net\\t6')\""});
        }
        let server = llm::fake::serve(vec![
            response("", Some(("write", args))),
            llm::fake::json(200, &json!({"total_slots":1})),
            response("Saved price.tsv. I compared it and it matches.", None),
        ]);
        with_agent("[compaction]\nenabled=false", |agent| {
            agent.modes.launch.unattended = unattended;
            agent.set_approval(crate::config::types::Approval::Auto);
            connect(agent, &server.url);
            let report = agent
                .turn("Write net price 8 minus 2 to price.tsv", &mut NullUi)
                .unwrap();
            assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
            assert_eq!(
                report.text,
                "Saved price.tsv. I compared it and it matches."
            );
            assert_eq!(
                std::fs::read_to_string(agent.workspace.root().join("price.tsv")).unwrap(),
                "net\t6\n"
            );
        });
        let requests = completion_requests(&server);
        assert_eq!(requests.len(), 2, "unattended={unattended} {attached}");
        assert_eq!(agent_hint_count(&requests[1]["messages"].to_string()), 0);
    }
}

/// An opaque command keeps a pass only when the check declared its files and all of them, plus the
/// requested output, are unchanged once the command has finished.
#[cfg(unix)]
#[test]
fn opaque_command_keeps_a_declared_check_only_while_covered_files_are_unchanged() {
    let check = "test \"$(cat result.csv)\" = \"$(printf 'value\\n5')\"";
    let output = Some(json!(["result.csv"]));
    for (paths, after, kept) in [
        (output.clone(), "touch result.csv", true),
        (output.clone(), "cp result.csv t && mv t result.csv", true),
        (None, "touch result.csv", false),
        // A new file is an output this check never examined.
        (output.clone(), "touch scratch.tmp", false),
        (output.clone(), "printf 'value\\n6\\n' > result.csv", false),
        (output.clone(), "chmod 600 result.csv", false),
        (output.clone(), "rm result.csv", false),
        (output.clone(), "touch result.csv &", false),
        (Some(json!(["missing.csv"])), "touch result.csv", false),
        // The declaration omits the requested output, which the command then changes.
        (Some(json!(["notes.txt"])), "echo 6 >> result.csv", false),
    ] {
        let mut args = json!({"command":check,"check":true});
        if let Some(paths) = &paths {
            args["check_paths"] = paths.clone();
        }
        let mut replies = vec![
            response("", Some(("bash", json!({"command":WRITE_RESULT})))),
            llm::fake::json(200, &json!({"total_slots":1})),
            response("", Some(("bash", args))),
            response("", Some(("bash", json!({"command":after})))),
        ];
        replies.extend((0..4).map(|_| response("Saved result.csv.", None)));
        let server = llm::fake::serve(replies);
        with_launch(true, |agent| {
            std::fs::write(agent.workspace.root().join("notes.txt"), "n\n").unwrap();
            connect(agent, &server.url);
            let report = agent
                .turn("Write 2 + 3 to result.csv with header value.", &mut NullUi)
                .unwrap();
            assert_eq!(
                agent.completion_evidence(report.outcome)["checks"]["current_shell_pass"],
                kept,
                "{paths:?} {after}"
            );
        });
    }
}

/// A long passed check is named once, can be rerun through `verify` by that name, and still fails
/// there when the file is wrong. It never joins the completion gate on its own.
#[cfg(unix)]
#[test]
fn a_long_passed_check_reruns_by_name_and_still_fails_on_a_wrong_file() {
    let check = format!(
        "test \"$(cat result.csv)\" = \"$(printf 'value\\n5')\" # {}",
        "compare the saved result ".repeat(10)
    );
    for (value, passes) in [("5", true), ("6", false)] {
        let rewrite = format!("printf 'value\\n{value}\\n' > result.csv; touch other");
        let mut replies = vec![
            response("", Some(("bash", json!({"command":WRITE_RESULT})))),
            llm::fake::json(200, &json!({"total_slots":1})),
            response("", Some(("bash", json!({"command":check,"check":true})))),
            response("", Some(("bash", json!({"command":rewrite})))),
            response("", Some(("verify", json!({"targets":["saved-check-1"]})))),
        ];
        // A failed rerun leaves the turn unverified, so Dial asks again.
        replies
            .extend((0..if passes { 1 } else { 4 }).map(|_| response("Saved result.csv.", None)));
        let server = llm::fake::serve(replies);
        with_launch(true, |agent| {
            connect(agent, &server.url);
            agent.activate_tools(&["verify".into()]).unwrap();
            let report = agent
                .turn("Write 2 + 3 to result.csv with header value.", &mut NullUi)
                .unwrap();
            assert_eq!(
                report.outcome == TurnOutcome::Completed,
                passes,
                "{value}: {}",
                report.text
            );
            assert_eq!(agent.step_checks.saved_checks.len(), 1);
            assert_eq!(agent.step_checks.saved_checks[0].command, check);
            assert!(agent.step_checks.registered_acceptance.is_empty());
        });
        if passes {
            let requests = completion_requests(&server);
            let text = requests[2]["messages"].to_string();
            assert_eq!(
                text.matches("Saved as `saved-check-1`").count(),
                1,
                "{text}"
            );
        }
    }
}

/// A saved script is offered for a short rerun, and a check that runs it is judged by the script's
/// content: naming only the input still does not count.
#[cfg(unix)]
#[test]
fn a_check_that_runs_a_saved_script_is_judged_by_the_script() {
    let padding = "# compare the saved result with the value it should hold\n".repeat(20);
    for (body, counts) in [
        ("grep -q 5 result.csv && grep -q 2 input.csv\n", true),
        ("grep -q 2 input.csv\n", false),
    ] {
        let script = format!("{padding}{body}");
        with_launch(true, |agent| {
            let root = agent.workspace.root().to_path_buf();
            std::fs::write(root.join("input.csv"), "2\n").unwrap();
            let scratch = root.join(crate::workspace_copy::SCRATCH_DIR);
            std::fs::create_dir_all(&scratch).unwrap();
            let saved = crate::tools::exec::shell::saved_script::save(
                &agent.workspace,
                &format!("sh <<'EOF'\n{script}EOF"),
                false,
            )
            .unwrap();
            let raw = saved.rerun.clone();
            assert_eq!(
                agent.check_text(&raw),
                raw,
                "an unregistered file is not read"
            );
            agent.step_checks.saved_scripts.push(root.join(&saved.path));
            let text = agent.check_text(&raw);
            assert!(text.starts_with(&raw) && text.contains(body), "{text}");
            assert_eq!(text.contains("result.csv"), counts);
        });
    }
}

/// The listing a model runs after its check: blank lines between plain inspections must not
/// discard the pass, while a later write still does.
#[cfg(unix)]
#[test]
fn inspection_with_blank_lines_keeps_a_passed_check_but_a_write_does_not() {
    let check = "test \"$(cat result.csv)\" = \"$(printf 'value\\n5')\"";
    for (after, kept) in [
        (
            "\necho '=== files ==='\nls -la\n\necho ''\ncat result.csv\n",
            true,
        ),
        ("\nls -la\n\nprintf 'value\\n6\\n' > result.csv\n", false),
    ] {
        let mut replies = vec![
            response("", Some(("bash", json!({"command":WRITE_RESULT})))),
            llm::fake::json(200, &json!({"total_slots":1})),
            response("", Some(("bash", json!({"command":check,"check":true})))),
            response("", Some(("bash", json!({"command":after})))),
            response("Saved result.csv.", None),
        ];
        if !kept {
            replies.push(response("No further checks.", None));
        }
        let server = llm::fake::serve(replies);
        with_launch(true, |agent| {
            connect(agent, &server.url);
            let report = agent
                .turn("Write 2 + 3 to result.csv with header value.", &mut NullUi)
                .unwrap();
            assert_eq!(
                agent.completion_evidence(report.outcome)["checks"]["current_shell_pass"],
                kept,
                "{after}"
            );
            assert_eq!(
                agent.efficiency_metrics.completion_nudges,
                u64::from(!kept),
                "{after}"
            );
        });
        completion_requests(&server);
    }
}

#[cfg(unix)]
#[test]
fn first_shell_call_cannot_verify_a_result_by_redirecting_to_it() {
    let command = "sort records.csv > result.csv && test -s records.csv";
    let server = llm::fake::serve(vec![
        response("", Some(("bash", json!({"command":command,"check":true})))),
        llm::fake::json(200, &json!({"total_slots":1})),
        response("Saved result.csv.", None),
        response("No further checks.", None),
    ]);
    with_launch(true, |agent| {
        agent.checkpoints = None;
        connect(agent, &server.url);
        std::fs::write(agent.workspace.root().join("records.csv"), "3\n2\n").unwrap();
        let report = agent
            .turn("Sort records.csv into result.csv.", &mut NullUi)
            .unwrap();
        assert_eq!(agent.efficiency_metrics.completion_nudges, 1);
        assert_eq!(
            agent.completion_evidence(report.outcome)["checks"]["current_shell_pass"],
            false
        );
    });
    assert_eq!(completion_requests(&server).len(), 3);
}

#[cfg(unix)]
#[test]
fn first_shell_call_can_create_and_check_a_requested_output() {
    let command = "sort records.csv > result.csv && test \"$(head -1 result.csv)\" = \"$(tail -1 records.csv)\"";
    let server = llm::fake::serve(vec![
        response("", Some(("bash", json!({"command":command,"check":true})))),
        llm::fake::json(200, &json!({"total_slots":1})),
        response("Saved result.csv.", None),
    ]);
    with_launch(true, |agent| {
        agent.checkpoints = None;
        connect(agent, &server.url);
        let root = agent.workspace.root().to_owned();
        std::fs::write(root.join("records.csv"), "3\n2\n").unwrap();
        let report = agent
            .turn("Sort records.csv into result.csv.", &mut NullUi)
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(root.join("result.csv")).unwrap(),
            "2\n3\n"
        );
        assert_eq!(
            agent.efficiency_metrics.completion_nudges, 0,
            "{}",
            report.text
        );
        assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
        assert_eq!(
            agent.completion_evidence(report.outcome)["checks"]["current_shell_pass"],
            true
        );
    });
    assert_eq!(completion_requests(&server).len(), 2);
}

#[cfg(unix)]
#[test]
fn quiet_inspection_preserves_but_never_creates_a_shell_pass() {
    for checked in [true, false] {
        let probe = if checked {
            "test \"$(cat result.csv)\" = \"$(printf 'value\\n5')\""
        } else {
            "cat result.csv"
        };
        let inspect = "head -1 data 2>/dev/null | cat";
        let mut replies = vec![
            response("", Some(("bash", json!({"command":WRITE_RESULT})))),
            llm::fake::json(200, &json!({"total_slots":1})),
            response("", Some(("bash", json!({"command":probe,"check":checked})))),
            response("", Some(("bash", json!({"command":inspect})))),
            response("Saved result.csv.", None),
        ];
        if !checked {
            replies.push(response("No further checks.", None));
        }
        let server = llm::fake::serve(replies);
        with_launch(true, |agent| {
            connect(agent, &server.url);
            std::fs::write(agent.workspace.root().join("data"), "2,3\n").unwrap();
            let report = agent
                .turn("Write 2 + 3 to result.csv with header value.", &mut NullUi)
                .unwrap();
            let evidence = agent.completion_evidence(report.outcome);
            assert_eq!(evidence["checks"]["current_shell_pass"], checked);
            assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
            assert_eq!(agent.disclosed_gaps().is_empty(), checked);
        });
        let expected_requests = if checked { 4 } else { 5 };
        assert_eq!(completion_requests(&server).len(), expected_requests);
    }
}

#[test]
fn an_unattended_shell_deliverable_needs_a_passing_check_before_completion() {
    let server = llm::fake::serve(vec![
        response("", Some(("bash", json!({"command":WRITE_RESULT})))),
        llm::fake::json(200, &json!({"total_slots":1})),
        response("Wrote result.csv.", None),
        response(
            "",
            Some((
                "bash",
                json!({"command":"test \"$(cat result.csv)\" = \"$(printf 'value\\n5')\"","check":true}),
            )),
        ),
        response("Wrote result.csv; the content check passes.", None),
    ]);
    with_launch(true, |agent| {
        connect(agent, &server.url);
        let report = agent
            .turn(
                "Write the sum of 2 and 3 into result.csv with header value.",
                &mut NullUi,
            )
            .unwrap();
        assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
        assert!(
            report.text.contains("content check passes"),
            "{}",
            report.text
        );
    });
    let requests = completion_requests(&server);
    assert_eq!(requests.len(), 4);
    assert!(
        requests[2]["messages"]
            .to_string()
            .contains(crate::agent::verify::checks::UNATTENDED_UNVERIFIED)
    );
}

/// The sequence behind a count that matched a word anywhere in a record: the deliverable is
/// written, a check passes on its shape alone, and the run finishes without reading the input again.
#[test]
fn an_unattended_check_that_never_reads_the_named_input_prompts_a_recount() {
    let server = llm::fake::serve(vec![
        response(
            "",
            Some((
                "bash",
                json!({"command":"printf 'severity,count\\nERROR,1\\n' > summary.csv"}),
            )),
        ),
        llm::fake::json(200, &json!({"total_slots":1})),
        response(
            "",
            Some((
                "bash",
                json!({"command":"test \"$(cat summary.csv)\" = \"$(printf 'severity,count\\nERROR,1')\"","check":true}),
            )),
        ),
        response("Wrote summary.csv.", None),
        response("Recounted from the bracketed severity field.", None),
    ]);
    with_launch(true, |agent| {
        connect(agent, &server.url);
        let root = agent.workspace.root().to_path_buf();
        std::fs::create_dir_all(root.join("logs")).unwrap();
        std::fs::write(
            root.join("logs/day.log"),
            "2025-08-12 [WARNING] Next attempt will ERROR\n",
        )
        .unwrap();
        let report = agent
            .turn(
                "Count each severity in ./logs and write summary.csv with header severity,count.",
                &mut NullUi,
            )
            .unwrap();
        assert_eq!(report.outcome, TurnOutcome::Incomplete, "{}", report.text);
    });
    let requests = completion_requests(&server);
    assert_eq!(requests.len(), 4, "expected one completion deferral");
    let messages = requests[3]["messages"].to_string();
    assert!(messages.contains("never reads `./logs`"), "{messages}");
    assert!(
        !requests[2]["messages"].to_string().contains("never reads"),
        "the deferral belongs to the finish attempt, not the check result"
    );
}

#[test]
fn request_wording_does_not_defer_a_checked_completion() {
    for request in [
        "Write all qualifying labels to out.txt.",
        "Write the label to out.txt as efficiently as possible; make it faster.",
        "Write out.txt with a function named \"label\".",
        "Write out.txt. The output of the labeler tool should be considered the ground truth.",
    ] {
        let server = llm::fake::serve(vec![
            response(
                "",
                Some((
                    "bash",
                    json!({"command":"printf 'amber\\n' > out.txt; cat out.txt"}),
                )),
            ),
            llm::fake::json(200, &json!({"total_slots":1})),
            response(
                "",
                Some((
                    "bash",
                    json!({"command":"test \"$(cat out.txt)\" = \"amber\"","check":true}),
                )),
            ),
            response("Wrote the result.", None),
        ]);
        with_launch(true, |agent| {
            connect(agent, &server.url);
            let report = agent.turn(request, &mut NullUi).unwrap();
            assert_eq!(
                report.outcome,
                TurnOutcome::Completed,
                "{request}: {}",
                report.text
            );
        });
        assert_eq!(completion_requests(&server).len(), 3, "{request}");
    }
}

#[test]
fn a_repeated_unverified_unattended_completion_ends_incomplete() {
    let server = llm::fake::serve(vec![
        response("", Some(("bash", json!({"command":WRITE_RESULT})))),
        llm::fake::json(200, &json!({"total_slots":1})),
        response("Wrote result.csv.", None),
        response("Wrote result.csv as requested.", None),
    ]);
    with_launch(true, |agent| {
        connect(agent, &server.url);
        let report = agent
            .turn(
                "Write the sum of 2 and 3 into result.csv with header value.",
                &mut NullUi,
            )
            .unwrap();
        assert_eq!(report.outcome, TurnOutcome::Incomplete, "{}", report.text);
        assert!(
            report
                .text
                .starts_with("Incomplete: The latest changes lack a passing check."),
            "{}",
            report.text
        );
        assert_eq!(
            agent.completion_evidence(report.outcome)["work_completion_accepted"],
            false
        );
    });
    assert_eq!(completion_requests(&server).len(), 3);
}

#[test]
fn an_undeclared_assertion_earns_no_credit_until_it_is_declared() {
    let command = "grep -qx 5 result.csv";
    let server = llm::fake::serve(vec![
        response("", Some(("bash", json!({"command":WRITE_RESULT})))),
        llm::fake::json(200, &json!({"total_slots":1})),
        response("", Some(("bash", json!({"command":command})))),
        response("Wrote result.csv and checked the value.", None),
        response("", Some(("bash", json!({"command":command,"check":true})))),
        response("Wrote result.csv and checked the value.", None),
    ]);
    with_launch(true, |agent| {
        connect(agent, &server.url);
        let report = agent
            .turn(
                "Write the sum of 2 and 3 into result.csv with header value.",
                &mut NullUi,
            )
            .unwrap();
        assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
        assert!(agent.disclosed_gaps().is_empty());
    });
    assert_eq!(completion_requests(&server).len(), 5);
}

/// The shape of the log-summary-date-ranges check: `set -e`, `|| { …; exit 1; }` guards, a
/// reader pipeline into `grep -qx`, and a trailing success message. Every failure exits nonzero.
const GUARDED_CHECK: &str = "set -e\nactual=$(wc -l < result.csv)\n[ \"$actual\" -eq 2 ] || { echo \"Line count $actual != 2\"; exit 1; }\nhead -1 result.csv | grep -qx value || { echo 'Bad header'; exit 1; }\ngrep -qx 5 result.csv || { echo mismatch; exit 1; }\necho 'All checks passed.'";

#[test]
fn a_guarded_errexit_script_with_a_trailing_message_counts_as_the_check() {
    let server = llm::fake::serve(vec![
        response("", Some(("bash", json!({"command":WRITE_RESULT})))),
        llm::fake::json(200, &json!({"total_slots":1})),
        response(
            "",
            Some(("bash", json!({"command":GUARDED_CHECK,"check":true}))),
        ),
        response("Wrote result.csv and checked it.", None),
    ]);
    with_launch(true, |agent| {
        connect(agent, &server.url);
        let report = agent
            .turn(
                "Write the sum of 2 and 3 into result.csv with header value.",
                &mut NullUi,
            )
            .unwrap();
        assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
    });
    let requests = completion_requests(&server);
    assert_eq!(requests.len(), 3);
    let history = requests[2]["messages"].to_string();
    assert!(history.contains("All checks passed."), "{history}");
    assert!(
        !history.contains("Not counted as a passing check"),
        "{history}"
    );
}

#[test]
fn a_check_that_swallows_its_mismatch_is_still_not_counted() {
    let swallowed = GUARDED_CHECK.replace(
        "grep -qx 5 result.csv || { echo mismatch; exit 1; }",
        "grep -qx 5 result.csv || echo mismatch",
    );
    let server = llm::fake::serve(vec![
        response("", Some(("bash", json!({"command":WRITE_RESULT})))),
        llm::fake::json(200, &json!({"total_slots":1})),
        response(
            "",
            Some(("bash", json!({"command":swallowed,"check":true}))),
        ),
        response("Wrote result.csv and checked it.", None),
        response("Wrote result.csv and checked it.", None),
    ]);
    with_launch(true, |agent| {
        connect(agent, &server.url);
        let report = agent
            .turn(
                "Write the sum of 2 and 3 into result.csv with header value.",
                &mut NullUi,
            )
            .unwrap();
        assert_eq!(report.outcome, TurnOutcome::Incomplete, "{}", report.text);
    });
    let history = completion_requests(&server)[2]["messages"].to_string();
    assert!(
        history.contains("`||` can mask a failing check"),
        "{history}"
    );
}

#[test]
fn an_interactive_shell_deliverable_is_not_held_for_a_check() {
    let server = llm::fake::serve(vec![
        response("", Some(("bash", json!({"command":WRITE_RESULT})))),
        llm::fake::json(200, &json!({"total_slots":1})),
        response("Wrote result.csv.", None),
    ]);
    with_launch(false, |agent| {
        connect(agent, &server.url);
        let report = agent
            .turn(
                "Write the sum of 2 and 3 into result.csv with header value.",
                &mut NullUi,
            )
            .unwrap();
        assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
    });
    assert_eq!(completion_requests(&server).len(), 2);
}

#[test]
fn unattended_verification_depends_on_declared_checks_not_request_or_command_words() {
    for (request, marker) in [
        ("Create result.csv", "assert"),
        ("Explain why the calculation works", "ordinary output"),
        ("Create result.csv", "cargo test"),
    ] {
        let command = format!("{WRITE_RESULT}; echo '{marker}'");
        let server = llm::fake::serve(vec![
            response("", Some(("bash", json!({"command":command})))),
            llm::fake::json(200, &json!({"total_slots":1})),
            response("Wrote the file.", None),
            response("The file is ready.", None),
        ]);
        with_launch(true, |agent| {
            connect(agent, &server.url);
            let report = agent.turn(request, &mut NullUi).unwrap();
            assert_eq!(
                report.outcome,
                TurnOutcome::Incomplete,
                "{marker}: {}",
                report.text
            );
        });
        assert_eq!(completion_requests(&server).len(), 3, "{marker}");
    }
}

#[test]
fn unattended_delivery_uses_the_same_revision_for_answered_and_completed() {
    use crate::agent::outcome::completion::{Decision, ReplyChannel};
    with_launch(true, |agent| {
        let decide = |agent: &mut Agent<'_>, outcome| {
            agent.completion_decision(outcome, ReplyChannel::Explicit, &mut NullUi)
        };
        assert!(matches!(
            decide(agent, TurnOutcome::Answered),
            Decision::Accept(TurnOutcome::Answered)
        ));
        agent.step_checks.effects.uncheckpointed_extension_calls += 1;
        assert!(matches!(
            decide(agent, TurnOutcome::Answered),
            Decision::Continue(_)
        ));
        agent.step_checks.shell_check_passed = Some(agent.step_checks.revision());
        assert!(matches!(
            decide(agent, TurnOutcome::Completed),
            Decision::Accept(TurnOutcome::Completed)
        ));
        agent.step_checks.effects.uncheckpointed_extension_calls += 1;
        assert!(matches!(
            decide(agent, TurnOutcome::Answered),
            Decision::Incomplete(_)
        ));
    });
}

#[test]
fn a_pipe_masked_unattended_check_does_not_satisfy_the_gate() {
    let check =
        |command: &str| response("", Some(("bash", json!({"command":command,"check":true}))));
    for masked in [
        "false 2>&1 | tail -5 # set -o pipefail",
        "set -o pipefail; set +o pipefail; false | tail -5",
        "(set -o pipefail); false | tail -5",
        "set -o pipefail; false | cat | cat || true",
    ] {
        let server = llm::fake::serve(vec![
            response("", Some(("bash", json!({"command":WRITE_RESULT})))),
            llm::fake::json(200, &json!({"total_slots":1})),
            check(masked),
            response("Wrote result.csv; the check passes.", None),
            check("set -o pipefail; cat result.csv | head -n 1 | grep -qx value && echo ok"),
            response("Wrote result.csv; the pipefail check passes.", None),
        ]);
        with_launch(true, |agent| {
            connect(agent, &server.url);
            let report = agent
                .turn(
                    "Write the sum of 2 and 3 into result.csv with header value.",
                    &mut NullUi,
                )
                .unwrap();
            assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
            assert!(
                report.text.contains("pipefail check passes"),
                "{}",
                report.text
            );
        });
        let requests = completion_requests(&server);
        assert_eq!(requests.len(), 5);
        let after_masked = requests[2]["messages"].to_string();
        assert!(after_masked.contains("Not counted as a passing check"));
        assert!(
            requests[3]["messages"]
                .to_string()
                .contains(crate::agent::verify::checks::UNATTENDED_UNVERIFIED)
        );
    }
}

#[test]
fn a_shown_pass_after_a_failure_finishes_without_another_request() {
    let check =
        |command: &str| response("", Some(("bash", json!({"command":command,"check":true}))));
    for (recheck, accepted) in [
        (
            "diff fixed.txt expected.txt && echo MATCH; rm fixed.txt",
            true,
        ),
        // The same comparison without a word on failure could hide one, so it is sent back.
        ("cmp -s fixed.txt expected.txt; rm fixed.txt", false),
        // A mismatch that the exit status hides but the output shows.
        ("diff wrong.txt expected.txt; rm fixed.txt", false),
    ] {
        let mut replies = vec![
            response(
                "",
                Some((
                    "bash",
                    json!({"command":"echo b > wrong.txt; echo a > fixed.txt; echo a > expected.txt"}),
                )),
            ),
            llm::fake::json(200, &json!({"total_slots":1})),
            check("diff wrong.txt expected.txt"),
            check(recheck),
            response("The files match.", None),
        ];
        if !accepted {
            replies.push(response("The files match.", None));
        }
        let server = llm::fake::serve(replies);
        with_agent("[compaction]\nenabled=false", |agent| {
            agent.modes.launch.unattended = true;
            connect(agent, &server.url);
            let report = agent
                .turn("Make fixed.txt equal expected.txt.", &mut NullUi)
                .unwrap();
            assert_eq!(
                report.outcome == TurnOutcome::Completed,
                accepted,
                "{recheck}: {}",
                report.text
            );
            let evidence = agent.completion_evidence(report.outcome);
            assert_eq!(evidence["checks"]["current_shell_pass"], false);
            assert_eq!(!agent.disclosed_gaps().is_empty(), accepted, "{recheck}");
        });
        let requests = completion_requests(&server);
        assert_eq!(requests.len(), if accepted { 4 } else { 5 }, "{recheck}");
        assert_eq!(
            requests[3]["messages"]
                .to_string()
                .contains("no rerun is needed"),
            accepted,
            "{recheck}"
        );
    }
}

/// Run a scripted unattended turn over a log whose message text also contains `status=`. Returns
/// the model requests and the final report.
fn count_failed_requests(
    overlay: &str,
    unattended: bool,
    replies: Vec<llm::fake::Script>,
) -> (Vec<Value>, String, Vec<Value>) {
    struct ReviewUi(Vec<Value>);
    impl Ui for ReviewUi {
        fn result_review(&mut self, record: &Value) {
            self.0.push(record.clone());
        }
    }
    let mut ui = ReviewUi(Vec::new());
    use crate::agent::run::tool_exposure::default_offer_tests::with_agent;
    let server = llm::fake::serve(replies);
    let mut text = String::new();
    with_agent(
        &format!("[compaction]\nenabled=false\n{overlay}"),
        |agent| {
            agent.modes.launch.unattended = unattended;
            agent.set_approval(crate::config::types::Approval::Auto);
            std::fs::write(
                agent.workspace.root().join("app.log"),
                "req=a msg=\"saw status=500\" status=200\nreq=b msg=\"ok\" status=200\n",
            )
            .unwrap();
            connect(agent, &server.url);
            let report = agent
                .turn(
                    "Count failed requests in ./app.log into failed.txt",
                    &mut ui,
                )
                .unwrap();
            assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
            text = report.text;
        },
    );
    (completion_requests(&server), text, ui.0)
}

/// A fresh request without tools judges the result once. Its finding goes back to the agent; one
/// that nothing was run to test is stated, and an unusable review never holds the answer.
#[test]
fn a_computed_result_is_reviewed_without_the_models_reasoning() {
    let bash = |command: &str, check: bool| {
        response("", Some(("bash", json!({"command":command,"check":check}))))
    };
    let wrong = r#"{"wrong": true, "record": "req=a", "problem": "takes the quoted status"}"#;
    let retest = "grep -c 'status=5..$' app.log > failed.txt || true";
    let shape = "test \"$(cat failed.txt)\" = 0";
    let compare = "test \"$(grep -c 'status=5..$' app.log)\" = \"$(cat failed.txt)\"";
    for (label, verdict, sent_back, follow_up, tested) in [
        ("nothing found", r#"{"wrong": false}"#, false, None, false),
        ("unusable review", "It looks fine.", false, None, false),
        (
            "found and tested",
            wrong,
            true,
            Some((retest, compare)),
            true,
        ),
        // Reading the flagged input and checking the output separately compares nothing.
        (
            "found and recomputed only",
            wrong,
            true,
            Some((retest, shape)),
            false,
        ),
        ("found and ignored", wrong, true, None, false),
        (
            "unrelated command",
            wrong,
            true,
            Some(("printf '0\\n' > failed.txt", shape)),
            false,
        ),
    ] {
        let mut replies = vec![
            bash("head -5 app.log", false),
            llm::fake::json(200, &json!({"total_slots":1})),
            bash("grep -c 'status=5' app.log > failed.txt", false),
            bash("test \"$(cat failed.txt)\" = 1", true),
            response("PRIVATE-REASONING saved failed.txt.", None),
            response(verdict, None),
        ];
        if let Some((command, check)) = follow_up {
            replies.push(bash(command, false));
            replies.push(bash(check, true));
        }
        if sent_back {
            replies.push(response("Corrected failed.txt.", None));
        }
        let expected = replies.len() - 1;
        let (requests, text, reviews) =
            count_failed_requests("[verification]\nresult_review=true", true, replies);
        assert_eq!(requests.len(), expected, "{label}");
        let review = &requests[4];
        let seen = review["messages"].to_string();
        assert!(
            review["tools"].as_array().is_none_or(Vec::is_empty),
            "{label}"
        );
        assert!(
            seen.contains("saw status=500") && seen.contains("grep -c 'status=5'"),
            "{label}: {seen}"
        );
        assert!(!seen.contains("PRIVATE-REASONING"), "{label}: {seen}");
        // The review is outside the conversation, so its record must stand on its own.
        assert_eq!(reviews.len(), 1, "{label}");
        assert_eq!(reviews[0]["reply"], verdict, "{label}");
        assert_eq!(reviews[0]["messages"], review["messages"], "{label}");
        let status = match label {
            "nothing found" => "no_error_found",
            "unusable review" => "skipped",
            _ => "error_reported",
        };
        assert_eq!(reviews[0]["status"], status, "{label}");
        let returned = requests.iter().any(|request| {
            request["messages"]
                .to_string()
                .contains("[Dial result review]")
        });
        assert_eq!(returned, sent_back, "{label}");
        assert_eq!(
            text.contains("Untested review finding"),
            sent_back && !tested,
            "{label}: {text}"
        );
    }
}

/// A counted check that reads the input another way replaces the review; one that failed to count
/// or reused the producing pattern does not.
#[test]
fn an_independent_recount_replaces_the_result_review() {
    let bash = |command: &str, check: bool| {
        response("", Some(("bash", json!({"command":command,"check":check}))))
    };
    let recount =
        "test \"$(grep -cE ' [a-z]+=[^2][0-9]{2}$' app.log || true)\" = \"$(cat failed.txt)\"";
    let swallowed = format!("{recount} && echo MATCH; rm -f scratch");
    let same = "test \"$(grep -c 'status=5..$' app.log || true)\" = \"$(cat failed.txt)\"";
    let row = "fail=0; n=$(grep -cE ' [a-z]+=[^2][0-9]{2}$' app.log || true); grep -qx \"$n\" failed.txt || { echo MISMATCH; fail=1; }";
    let flagged = format!("{row}; [ $fail = 0 ]");
    let ignored = format!("{row}; echo done");
    for (check, reviewed) in [
        (recount, false),
        (flagged.as_str(), false),
        (ignored.as_str(), true),
        (swallowed.as_str(), true),
        (same, true),
    ] {
        let mut replies = vec![
            bash("grep -c 'status=5..$' app.log > failed.txt || true", false),
            llm::fake::json(200, &json!({"total_slots":1})),
            bash(check, true),
            response("Saved failed.txt.", None),
        ];
        if reviewed {
            replies.push(response(r#"{"wrong": false}"#, None));
        }
        let (requests, _, reviews) =
            count_failed_requests("[verification]\nresult_review=true", true, replies);
        assert_eq!(reviews.len(), usize::from(reviewed), "{check}");
        assert_eq!(requests.len(), 3 + usize::from(reviewed), "{check}");
    }
}

/// Attended runs keep the user as the judge, and the review has its own setting.
#[test]
fn attended_and_opted_out_runs_get_no_result_review() {
    let bash = |command: &str| {
        response(
            "",
            Some((
                "bash",
                json!({"command":command,"check":command.starts_with("test")}),
            )),
        )
    };
    for (overlay, unattended, reviewed) in [
        ("[verification]\nresult_review=true", false, false),
        ("", true, false),
        ("[verification]\nresult_review=false", true, false),
        // Turning off the other completion review leaves an explicitly enabled result review on.
        (
            "[verification]\nresult_review=true\n[verification.review]\nenabled=false",
            true,
            true,
        ),
    ] {
        let mut replies = vec![
            bash("grep -c 'status=5' app.log > failed.txt"),
            llm::fake::json(200, &json!({"total_slots":1})),
            bash("test \"$(grep -c 'status=5' app.log)\" = \"$(cat failed.txt)\""),
            response("Saved failed.txt.", None),
        ];
        if reviewed {
            replies.push(response(r#"{"wrong": false}"#, None));
        }
        let (requests, _, reviews) = count_failed_requests(overlay, unattended, replies);
        assert_eq!(reviews.len(), usize::from(reviewed), "{overlay}");
        assert_eq!(
            requests.len(),
            3 + usize::from(reviewed),
            "{overlay} unattended={unattended}"
        );
    }
}
