//! Behavioral contracts for state-owned completion and request economy.
use super::completion_tests::{completion_requests, connect, response};
use super::*;
use crate::agent::run::tool_exposure::default_offer_tests::with_default_agent as with_agent;

pub(super) fn offers_action(request: &Value, family: &str, action: &str) -> bool {
    request["tools"].as_array().is_some_and(|tools| {
        tools.iter().any(|tool| {
            tool["function"]["name"] == family
                && tool["function"]["parameters"]["properties"]["action"]["enum"]
                    .as_array()
                    .is_some_and(|actions| actions.iter().any(|value| value == action))
        })
    })
}

#[test]
fn capability_denial_triggers_behavior_not_outcome_recovery() {
    let denial = "I cannot open a browser here.";
    let reminder = "Your answer says a capability is unavailable";
    for lean in [true, false] {
        let mut scripts = vec![response(denial, None)];
        if lean {
            scripts.push(response("Hello.", None));
        }
        let server = serve(scripts);
        with_agent(
            &format!(
                "integrations=['web_search','web_fetch']\n[compaction]\nenabled=false\n[endpoint]\nbase_url='http://127.0.0.1:9/v1'\n[assistance]\nlean_local={lean}"
            ),
            |agent| {
                connect(agent, &server.url);
                let report = agent.turn("Say hello.", &mut NullUi).unwrap();
                assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
                assert_eq!(report.text, if lean { "Hello." } else { denial });
                let requests = completion_requests(&server);
                assert_eq!(requests.len(), if lean { 2 } else { 1 });
                assert!(!requests[0]["messages"].to_string().contains(reminder));
                if lean {
                    let retry = requests[1]["messages"].to_string();
                    assert!(retry.contains(reminder));
                    assert!(!retry.contains("[Dial completion]"));
                }
                assert!(
                    !serde_json::to_string(&agent.session.messages())
                        .unwrap()
                        .contains(reminder)
                );
            },
        );
    }
}

#[test]
fn clarification_is_delivered_in_one_request_even_when_finish_is_offered() {
    for (reply, outcome) in [
        (
            "Could you clarify which account to use?",
            TurnOutcome::NeedsInput,
        ),
        (
            "The answer is two. Why does that matter?",
            TurnOutcome::Completed,
        ),
    ] {
        let server = serve(vec![response(reply, None)]);
        with_agent(
            "[compaction]\nenabled=false\n[assistance]\nlean_local=false",
            |agent| {
                assert!(!agent.lean_recovery_route());
                connect(agent, &server.url);
                let report = agent.turn("Explain the choice", &mut NullUi).unwrap();
                assert_eq!(report.outcome, outcome);
                assert_eq!(report.text, reply);
            },
        );
        let requests = completion_requests(&server);
        assert!(offers_action(&requests[0], "plan", "finish"));
        assert_eq!(requests.len(), 1);
    }
}

#[test]
fn open_execution_steps_cannot_finish_through_either_delivery_surface() {
    for outcome in [None, Some("completed"), Some("answered")] {
        let candidate = || {
            if let Some(outcome) = outcome {
                response(
                    "",
                    Some((
                        "finish",
                        json!({"outcome":outcome,"summary":"The answer is ready."}),
                    )),
                )
            } else {
                response("The answer is ready.", None)
            }
        };
        let plan = response(
            "",
            Some((
                "todo",
                json!({"op":"set","tasks":[{"content":"Produce the requested output"}]}),
            )),
        );
        let server = serve(vec![plan, candidate(), candidate()]);
        with_agent(
            "[compaction]\nenabled=false\n[retry]\nmax_attempts=1",
            |agent| {
                agent.enabled_tools.insert("todo".into());
                connect(agent, &server.url);
                let report = agent.turn("Complete the delivery", &mut NullUi).unwrap();
                assert_eq!(
                    report.outcome,
                    TurnOutcome::Incomplete,
                    "outcome={outcome:?}: {}",
                    report.text
                );
                assert!(
                    agent.todo.has_open(),
                    "a reply cannot close an execution step"
                );
                assert!(
                    !agent.completion_evidence(report.outcome)["work_completion_accepted"]
                        .as_bool()
                        .unwrap()
                );
            },
        );
        assert_eq!(completion_requests(&server).len(), 3);
    }
}

#[test]
fn a_workspace_diagnosis_cannot_finish_on_a_promise_after_one_reminder() {
    let candidate = "Diagnosis is underway.\nThe source comes next, then a fix.";
    for second in [
        response(candidate, None),
        response(
            "",
            Some(("finish", json!({"outcome":"answered","summary":candidate}))),
        ),
    ] {
        let server = serve(vec![response(candidate, None), second]);
        with_agent(
            "[compaction]\nenabled=false\n[retry]\nmax_attempts=1",
            |agent| {
                std::fs::write(
                    agent.workspace.root().join("failure.txt"),
                    "the observed failure",
                )
                .unwrap();
                connect(agent, &server.url);
                let report = agent
                    .turn("Diagnose the failure in this project", &mut NullUi)
                    .unwrap();
                assert_eq!(report.outcome, TurnOutcome::Incomplete, "{}", report.text);
                assert!(report.text.contains(candidate), "{}", report.text);
            },
        );
        assert_eq!(completion_requests(&server).len(), 2);
    }
}

#[test]
fn a_tool_free_blocker_or_self_contained_answer_is_not_a_workspace_diagnosis_claim() {
    for (prompt, answer, outcome) in [
        (
            "Diagnose the failure in this project",
            "Blocked: the incident log requires the operator's credentials.",
            TurnOutcome::Blocked,
        ),
        (
            "What does EADDRINUSE mean?",
            "Another process already holds the requested address.",
            TurnOutcome::Completed,
        ),
    ] {
        let server = serve(vec![response(answer, None)]);
        with_agent(
            "[compaction]\nenabled=false\n[retry]\nmax_attempts=1",
            |agent| {
                std::fs::write(agent.workspace.root().join("failure.txt"), "invalid port").unwrap();
                connect(agent, &server.url);
                let report = agent.turn(prompt, &mut NullUi).unwrap();
                assert_eq!(report.outcome, outcome, "{}", report.text);
                assert_eq!(report.text, answer);
            },
        );
        assert_eq!(completion_requests(&server).len(), 1);
    }
}

#[test]
fn a_question_before_workspace_investigation_continues_to_a_tool_call() {
    let server = serve(vec![
        response("Could you clarify what the failure is?", None),
        response("", Some(("read", json!({"path":"failure.txt"})))),
        response(
            "The recorded failure is an invalid port.\n\nThe log's status message was:\n> The source comes next, then a fix.",
            None,
        ),
    ]);
    with_agent(
        "[compaction]\nenabled=false\n[retry]\nmax_attempts=1",
        |agent| {
            std::fs::write(
                agent.workspace.root().join("failure.txt"),
                "invalid port\nThe source comes next, then a fix.",
            )
            .unwrap();
            connect(agent, &server.url);
            let report = agent
                .turn("Investigate this project's failure", &mut NullUi)
                .unwrap();
            assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
            assert!(report.text.contains("invalid port"));
        },
    );
    assert_eq!(completion_requests(&server).len(), 3);
}

#[test]
fn read_only_observation_and_answer_need_no_self_review_request() {
    let server = serve(vec![
        response("", Some(("read", json!({"path":"failure.txt"})))),
        response("The recorded failure is an invalid port.", None),
    ]);
    with_agent(
        "[compaction]\nenabled=false\n[retry]\nmax_attempts=1",
        |agent| {
            std::fs::write(agent.workspace.root().join("failure.txt"), "invalid port").unwrap();
            connect(agent, &server.url);
            let report = agent
                .turn("Read the recorded failure", &mut NullUi)
                .unwrap();
            assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
        },
    );
    let requests = completion_requests(&server);
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0]["tools"], requests[1]["tools"]);
    let systems = |request: &Value| {
        request["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|message| message["role"] == "system")
            .cloned()
            .collect::<Vec<_>>()
    };
    assert_eq!(systems(&requests[0]), systems(&requests[1]));
}

fn serve(mut scripts: Vec<llm::fake::Script>) -> llm::fake::Fake {
    scripts.insert(1, llm::fake::json(200, &json!({"total_slots":1})));
    llm::fake::serve(scripts)
}

#[test]
fn a_settled_edit_reuses_its_delivery_check_instead_of_running_it_again_at_completion() {
    let server = serve(vec![
        response(
            "",
            Some((
                "write",
                json!({"path":"payload.txt","content":"ready","verify":["full_delivery"]}),
            )),
        ),
        response("Saved payload.txt and the delivery check passed.", None),
    ]);
    let overlay = r#"
approval='auto'
[compaction]
enabled=false
[retry]
max_attempts=1
[verification]
automatic_checks=false
[[verification.commands]]
name='full_delivery'
command='test "$(cat payload.txt)" = ready && printf x >> runs'
timeout_secs=5
[verification.inputs.'full_delivery']
paths=['payload.txt']
environment=[]
"#;
    with_agent(overlay, |agent| {
        connect(agent, &server.url);
        let report = agent
            .turn(
                "Create payload.txt with ready and verify the delivery",
                &mut NullUi,
            )
            .unwrap();
        assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
        assert_eq!(
            std::fs::read_to_string(agent.workspace.root().join("runs")).unwrap(),
            "x",
            "the post-edit pass and completion share the same observed check"
        );
    });
    assert_eq!(completion_requests(&server).len(), 2);
}

#[test]
fn a_current_focused_check_does_not_relabel_an_older_shell_check_as_current() {
    let server = serve(vec![
        response(
            "",
            Some((
                "bash",
                json!({"command":"test ! -f payload.txt","check":true}),
            )),
        ),
        response(
            "",
            Some((
                "write",
                json!({"path":"payload.txt","content":"ready","verify":["delivery"]}),
            )),
        ),
        response(
            "Saved payload.txt; delivery passed. The earlier absence check is historical.",
            None,
        ),
    ]);
    with_agent(
        r#"
approval='auto'
[sandbox]
mode='off'
[compaction]
enabled=false
[verification]
automatic_checks=false
[[verification.commands]]
name='delivery'
command='test "$(cat payload.txt)" = ready'
timeout_secs=5
[verification.inputs.'delivery']
paths=['payload.txt']
environment=[]
[assistance]
lean_local=false
"#,
        |agent| {
            connect(agent, &server.url);
            let report = agent
                .turn("Check that payload.txt is absent, then create it with ready and verify delivery", &mut NullUi)
                .unwrap();
            let state = agent.session.control_state();
            let summary = &state["turn_summary"];
            let attempts = &summary["main_request_receipt"]["attempts"];
            assert!(attempts["local_or_lan"].as_u64().unwrap() >= 2);
            assert_eq!(attempts["remote"], 0);
            assert!(attempts["tool_results"].as_u64().unwrap() > 0);
            let results = &summary["main_request_receipt"]["results"];
            assert_eq!(results["succeeded"], attempts["local_or_lan"]);
            assert_eq!(results["unsuccessful"], 0);
            assert_eq!(summary["checks_current"], false, "{summary}");
            let checks = summary["recorded_checks"].as_array().unwrap();
            assert!(
                checks
                    .iter()
                    .any(|check| check["name"] == "delivery" && check["status"] == "passed"),
                "{checks:?}; report: {report:?}"
            );
            assert!(
                checks
                    .iter()
                    .any(|check| check["kind"] == "shell" && check["status"] == "passed"),
                "{checks:?}"
            );
        },
    );
}

#[test]
fn a_grouped_deferred_tool_dispatches_without_widening_the_offer() {
    let server = llm::fake::serve_chat_with_optional_probes(vec![
        response(
            "",
            Some((
                "git.native",
                json!({"operation":"status","cwd":"missing-fixture-repo"}),
            )),
        ),
        response(
            "",
            Some(("tools", json!({"action":"load","names":["git"]}))),
        ),
        response("No repository was inspected.", None),
    ]);
    with_agent("[compaction]\nenabled=false", |agent| {
        connect(agent, &server.url);
        let report = agent.turn("Explain git status", &mut NullUi).unwrap();
        assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
    });
    let requests = completion_requests(&server);
    assert_eq!(requests.len(), 3);
    assert!(offers_action(&requests[1], "tools", "load"));
    assert_eq!(requests[0]["tools"], requests[1]["tools"]);
    assert!(!offers_action(&requests[0], "git", "native"));
    assert!(
        requests[1]["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|message| {
                message["role"] == "tool"
                    && message["content"].as_str().is_some_and(|text| {
                        text.contains("not an existing directory")
                            && text.contains("missing-fixture-repo")
                    })
            })
    );
    assert!(offers_action(&requests[2], "git", "native"));
}

#[test]
fn a_deferred_action_can_run_beside_an_offered_action_in_the_same_family() {
    let server = llm::fake::serve_chat_with_optional_probes(vec![
        response(
            "",
            Some((
                "read",
                json!({"action":"dependency","ecosystem":"npm","name":"fixture-dep","path":"index.js"}),
            )),
        ),
        response("Done.", None),
    ]);
    with_agent("[compaction]\nenabled=false", |agent| {
        let package = agent.workspace.root().join("node_modules/fixture-dep");
        std::fs::create_dir_all(&package).unwrap();
        std::fs::write(
            package.join("package.json"),
            r#"{"name":"fixture-dep","version":"1.0.0"}"#,
        )
        .unwrap();
        std::fs::write(package.join("index.js"), "// deferred fixture source\n").unwrap();
        connect(agent, &server.url);
        let report = agent.turn("Show the fixture source", &mut NullUi).unwrap();
        assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
    });
    let requests = completion_requests(&server);
    assert_eq!(requests.len(), 2);
    assert!(offers_action(&requests[0], "read", "file"));
    assert!(!offers_action(&requests[0], "read", "dependency"));
    assert_eq!(requests[0]["tools"], requests[1]["tools"]);
    assert!(
        requests[1]["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|message| {
                message["role"] == "tool"
                    && message["content"]
                        .as_str()
                        .is_some_and(|text| text.contains("// deferred fixture source"))
            })
    );
}

#[test]
fn schema_and_system_bytes_are_identical_on_follow_up_turns_without_explicit_loading() {
    let server = serve(vec![
        response("", Some(("read", json!({"path":"source.txt"})))),
        response("The source is ready.", None),
        response("", Some(("read", json!({"path":"source.txt"})))),
        response("The source remains ready.", None),
    ]);
    with_agent("[compaction]\nenabled=false", |agent| {
        std::fs::write(agent.workspace.root().join("source.txt"), "ready").unwrap();
        connect(agent, &server.url);
        for prompt in ["Read source.txt", "Inspect source.txt again"] {
            assert_eq!(
                agent.turn(prompt, &mut NullUi).unwrap().outcome,
                TurnOutcome::Completed
            );
        }
    });
    let requests = completion_requests(&server);
    assert_eq!(requests.len(), 4);
    let systems = |request: &Value| {
        request["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|message| message["role"] == "system")
            .cloned()
            .collect::<Vec<_>>()
    };
    for request in &requests[1..] {
        assert_eq!(request["tools"], requests[0]["tools"]);
        assert_eq!(systems(request), systems(&requests[0]));
    }
}
