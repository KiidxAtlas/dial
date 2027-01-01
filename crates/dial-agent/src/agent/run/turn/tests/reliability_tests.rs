//! Turn-loop reliability: delivery of one-shot notes, bounded recovery and graceful stops.
use super::completion_tests::{completion_requests, connect, response};
use super::lifecycle_tests::offers_action;
use super::*;
use crate::agent::run::tool_exposure::default_offer_tests::with_review_disabled as with_agent;

fn mentions(request: &Value, needle: &str) -> bool {
    request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .any(|message| {
            message["content"]
                .as_str()
                .is_some_and(|text| text.contains(needle))
        })
}

fn unavailable() -> llm::fake::Script {
    llm::fake::json(503, &json!({"error":{"message":"overloaded"}}))
}

fn fallback_to(url: &str) -> String {
    format!(
        "[compaction]\nenabled=false\n[retry]\nmax_attempts=1\n[model_roles.coach]\nprovider='endpoint'\nmodel='fallback'\nbase_url='{url}/v1'\n[retry.fallback_chains]\ndefault=['@coach']\n"
    )
}

#[test]
fn public_correction_is_counted_once_without_an_extra_request() {
    for (limit, expected) in [(json!(1), 0), (json!("1.00"), 1)] {
        let args = json!({"action":"file", "path":"notes.txt", "limit":limit});
        let server = llm::fake::serve(vec![
            response("", Some(("read", args.clone()))),
            llm::fake::json(200, &json!({"total_slots":1})),
            response("Done.", None),
        ]);
        with_agent(
            "[compaction]\nenabled=false\n[retry]\nmax_attempts=1\n",
            |agent| {
                connect(agent, &server.url);
                agent.hermetic = false;
                std::fs::write(agent.workspace.root().join("notes.txt"), "alpha\n").unwrap();
                agent.turn("Read notes.txt", &mut NullUi).unwrap();
                let trace = &agent.metrics().tool_trace;
                assert_eq!(trace.calls.len(), 1);
                assert_eq!(trace.calls[0].outcome, "ok", "{args}");
                assert_eq!(trace.recovery.local_corrections, expected);
                assert_eq!(trace.recovery.corrected_successes, expected);
                assert_eq!(trace.recovery.after_tool_error.requests, 0);
            },
        );
        assert_eq!(completion_requests(&server).len(), 2);
    }
}

#[test]
fn a_new_turn_recovers_a_failed_stream_writer_without_replaying_the_failed_turn() {
    // Only the new turn may reach the provider: the failed turn's first journal write happens
    // when its request starts, so that request (whose reply could not be published) is never sent.
    let server = llm::fake::serve(vec![response("Recovered.", None)]);
    with_agent("[compaction]\nenabled=false\n", |agent| {
        connect(agent, &server.url);
        let journal = agent.session.runtime().stream_writer().unwrap();
        let path = crate::runtime::stream_journal::path(agent.session.path().unwrap());
        journal.fail_writes_for_test(std::fs::File::open(path).unwrap());

        let error = agent
            .turn("Do not replay this request", &mut NullUi)
            .expect_err("the first turn must stop on the failed journal write");
        assert!(
            error.to_string().contains("stream journal failed"),
            "{error:#}"
        );
        assert!(journal.check().is_err(), "the write failure must be sticky");

        let report = agent.turn("Answer the new request", &mut NullUi).unwrap();
        assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
        assert_eq!(report.text, "Recovered.");
        assert!(journal.check().is_ok(), "admission repairs the same writer");
    });
    let requests = completion_requests(&server);
    assert_eq!(
        requests.len(),
        1,
        "the failed turn sends nothing; only the explicitly started new turn reaches the model"
    );
    assert!(mentions(&requests[0], "Answer the new request"));
}

#[test]
fn one_shot_notes_survive_a_request_discarded_before_any_reply() {
    let server = llm::fake::serve(vec![
        unavailable(),
        response("Done.", None),
        llm::fake::json(200, &json!({"total_slots":1})),
    ]);
    with_agent(&fallback_to(&server.url), |agent| {
        connect(agent, &server.url);
        agent
            .background
            .notices
            .push("Background job 7 finished.".into());
        let report = agent.turn("Say done", &mut NullUi).unwrap();
        assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
    });
    let requests = completion_requests(&server);
    assert_eq!(requests.len(), 2);
    assert!(mentions(&requests[0], "Background job 7 finished."));
    assert!(
        mentions(&requests[1], "Background job 7 finished."),
        "the retried request must carry the undelivered notice"
    );
}

#[test]
fn a_ready_fallback_takes_over_after_one_retry_instead_of_every_attempt() {
    let server = llm::fake::serve(vec![
        unavailable(),
        unavailable(),
        response("Done.", None),
        slots(),
    ]);
    let config = fallback_to(&server.url).replace("max_attempts=1", "max_attempts=6");
    with_agent(&config, |agent| {
        connect(agent, &server.url);
        agent.backend.as_mut().unwrap().retry_backoff = std::time::Duration::from_millis(1);
        let report = agent.turn("Say done", &mut NullUi).unwrap();
        assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
    });
    let requests = completion_requests(&server);
    assert_eq!(requests.len(), 3);
    assert_ne!(requests[1]["model"], "fallback", "one retry on the primary");
    assert_eq!(
        requests[2]["model"], "fallback",
        "the third attempt goes to the fallback, not the primary's remaining retries"
    );
}

fn overflow() -> llm::fake::Script {
    llm::fake::json(
        400,
        &json!({"error":{"message":"This model's maximum context length is 8192 tokens. However, your messages resulted in 9000 tokens.","code":"context_length_exceeded"}}),
    )
}

#[test]
fn an_overflow_that_compaction_cannot_fix_stops_the_turn_instead_of_failing_it() {
    let server = llm::fake::serve(vec![
        overflow(),
        overflow(),
        overflow(),
        overflow(),
        overflow(),
        overflow(),
        overflow(),
        overflow(),
        llm::fake::json(200, &json!({"total_slots":1})),
    ]);
    let result = with_agent("[retry]\nmax_attempts=1\n", |agent| {
        connect(agent, &server.url);
        agent.turn("Say done", &mut NullUi)
    });
    let report = result.expect("a context overflow must end the turn gracefully, not as an error");
    assert_eq!(report.outcome, TurnOutcome::Incomplete, "{}", report.text);
    assert!(
        report.text.contains("no earlier conversation to compact")
            && report.text.contains("maximum context length is 8192"),
        "a single message cannot be compacted; the stop names the provider's limit: {}",
        report.text
    );
}

/// A provider overflow that compaction cannot fix retries once with lean instructions and tools,
/// releasing discovery-loaded tools, before it stops the turn.
#[test]
fn an_unfixable_overflow_retries_once_with_lean_instructions_and_tools() {
    let server = llm::fake::serve(vec![overflow(), response("Done.", None), slots()]);
    with_agent("[retry]\nmax_attempts=1\n", |agent| {
        connect(agent, &server.url);
        let mut state = agent.session.control_state();
        state["discovered_tools"] = json!(["git"]);
        agent.session.set_control_state(state).unwrap();
        assert!(!agent.lean_tools);
        let report = agent.turn("Say done", &mut NullUi).unwrap();
        assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
        assert!(agent.lean_tools, "the retry enters the lean tier");
        assert!(
            agent.discovered_tools().is_empty(),
            "session-loaded discovery tools are released"
        );
        let requests = completion_requests(&server);
        assert_eq!(requests.len(), 2, "one overflow, one lean retry");
        let tools = |request: &Value| request["tools"].as_array().map_or(0, Vec::len);
        let system = |request: &Value| request["messages"][0]["content"].to_string().len();
        assert!(
            tools(&requests[1]) <= tools(&requests[0])
                && system(&requests[1]) < system(&requests[0]),
            "the retry carries the lean instructions and offer"
        );
        assert!(
            offers_action(&requests[1], "tools", "discover"),
            "tool discovery stays available in the lean tier"
        );
    });
}

#[test]
fn session_review_counts_reasoning_before_the_answer_arrives() {
    #[derive(Default)]
    struct ReviewUi {
        answer_started: bool,
        live_times: Vec<u64>,
        last_report: Value,
    }
    impl Ui for ReviewUi {
        fn text_delta(&mut self, _text: &str) {
            assert!(
                self.last_report["live_reasoning_ms"].is_null(),
                "the live span must clear before answer text"
            );
            self.answer_started = true;
        }
        fn session_review(&mut self, _id: &str, report: &Value) {
            if !self.answer_started
                && let Some(ms) = report["live_reasoning_ms"].as_u64()
            {
                self.live_times.push(ms);
            }
            self.last_report = report.clone();
        }
    }
    let first = json!({"choices":[{"delta":{"reasoning_content":"Checking the evidence."},"finish_reason":null}]});
    let last = json!({"choices":[{"delta":{"content":"Done."},"finish_reason":"stop"}]});
    let server = llm::fake::serve(vec![
        llm::fake::Script::SseSlow {
            pieces: vec![
                format!("data: {first}\n\n"),
                format!("data: {last}\n\ndata: [DONE]\n\n"),
            ],
            pause: std::time::Duration::from_millis(1400),
        },
        slots(),
    ]);
    with_agent("[compaction]\nenabled=false\n", |agent| {
        connect(agent, &server.url);
        let mut ui = ReviewUi::default();
        assert_eq!(agent.turn("Say done", &mut ui).unwrap().text, "Done.");
        assert!(ui.answer_started);
        assert!(
            ui.live_times.windows(2).any(|pair| pair[1] > pair[0]),
            "live times: {:?}",
            ui.live_times
        );
        assert!(ui.last_report["live_reasoning_ms"].is_null());
    });
}

/// Makes the five-second minimum review threshold last half a second on this test's thread.
fn shorten_review_seconds() {
    crate::agent::behavior::session_review::TEST_SECOND_MS.set(100);
}

#[test]
fn session_review_interrupts_the_stream_and_sends_one_transient_review() {
    shorten_review_seconds();
    #[derive(Default)]
    struct ReviewUi {
        discarded: usize,
        answer: String,
        threshold_seen: bool,
    }
    impl Ui for ReviewUi {
        fn text_delta(&mut self, text: &str) {
            self.answer.push_str(text);
        }
        fn session_review(&mut self, _id: &str, report: &Value) {
            self.threshold_seen |= report["critical"] == true
                && report["live_reasoning_ms"]
                    .as_u64()
                    .is_some_and(|ms| ms >= 500);
        }
        fn inference_discarded(&mut self, reason: &str) {
            assert!(reason.contains("session review threshold"), "{reason}");
            assert!(self.threshold_seen);
            assert!(self.answer.is_empty());
            self.discarded += 1;
        }
    }
    // No final event is sent on the first connection. The second request can arrive only
    // if Dial stops waiting for the first one without an answer or close from the server.
    let (tx, rx) = std::sync::mpsc::channel();
    let first = json!({"choices":[{"delta":{"reasoning_content":"Checking the evidence."},"finish_reason":null}]});
    tx.send(format!("data: {first}\n\n")).unwrap();
    let read = calls(&[("read", json!({"path": "missing.txt"}))]);
    let server = llm::fake::serve_chat_with_optional_probes(vec![
        read,
        llm::fake::Script::SseControlled(rx),
        response("Done.", None),
        response("Still done.", None),
    ]);
    with_agent(
        "[compaction]\nenabled=false\n[harness]\ntools=['read']\n",
        |agent| {
            connect(agent, &server.url);
            let mut ui = ReviewUi::default();
            // Test the review, not its race with the independent 30-second silence guard.
            agent
                .set_session_review_threshold("reasoning", 5, &mut ui)
                .unwrap();
            assert_eq!(agent.turn("Say done", &mut ui).unwrap().text, "Done.");
            assert_eq!(ui.discarded, 1);
            assert!(ui.threshold_seen);
            assert_eq!(ui.answer, "Done.");
            assert!(
                agent
                    .session
                    .messages()
                    .iter()
                    .all(|message| !message.to_string().contains("Session behavior review"))
            );
            assert_eq!(
                agent.turn("Say still done", &mut NullUi).unwrap().text,
                "Still done."
            );
        },
    );
    drop(tx);
    let requests = completion_requests(&server);
    assert_eq!(requests.len(), 4);
    assert!(mentions(&requests[1], "missing.txt"));
    assert!(mentions(&requests[2], "missing.txt"));
    assert!(!mentions(&requests[1], "Session behavior review"));
    for text in [
        "Session behavior review",
        "Reasoning time:",
        "Actions / reads:",
        "Repeats:",
        "Wandering:",
        "Checking the evidence.",
    ] {
        assert!(mentions(&requests[2], text), "replacement missing {text}");
    }
    assert!(!mentions(&requests[2], "most likely to disprove it"));
    assert!(!mentions(&requests[3], "Session behavior review"));
}

#[test]
fn session_review_nudges_repeating_reasoning_on_the_first_request_only() {
    shorten_review_seconds();
    #[derive(Default)]
    struct ReviewUi(Vec<String>);
    impl Ui for ReviewUi {
        fn inference_discarded_event(&mut self, event: &crate::agent::ui::ui_event::UiEvent) {
            self.0.push(event.text.clone());
        }
    }
    let mut frames = String::new();
    let thought = "The date must not immediately touch any letters or digits";
    // Different surrounding text avoids triggering the separate exact-cycle guard.
    for prefix in ["First", "Next", "Again", "Finally"] {
        let frame = json!({"choices":[{"delta":{"reasoning_content":format!("{prefix}: {thought}. ")},"finish_reason":null}]});
        frames.push_str(&format!("data: {frame}\n\n"));
    }
    let server = llm::fake::serve_chat_with_optional_probes(vec![
        llm::fake::Script::DripAfter {
            first: frames,
            pause: std::time::Duration::from_millis(100),
            count: 150,
        },
        response("Done.", None),
    ]);
    with_agent(
        "[compaction]\nenabled=false\n[harness]\ntools=['read']\n[experimental]\nlocal_recovery_advisor=false\n",
        |agent| {
            connect(agent, &server.url);
            let mut ui = ReviewUi::default();
            agent
                .set_session_review_threshold("reasoning", 5, &mut ui)
                .unwrap();
            assert_eq!(
                agent.turn("Check the boundary", &mut ui).unwrap().text,
                "Done."
            );
            assert_eq!(ui.0.len(), 1);
            assert!(ui.0[0].contains("repeating the same phrase"));
            assert!(
                agent
                    .session
                    .messages()
                    .iter()
                    .all(|message| !message.to_string().contains("Session behavior review"))
            );
        },
    );
    let requests = completion_requests(&server);
    assert_eq!(requests.len(), 2);
    assert!(!mentions(&requests[0], "Session behavior review"));
    assert!(mentions(&requests[1], "repeating the same phrase"));
    for text in [
        "most likely to disprove it",
        "assert the expected result",
        "rerun the same check",
        "check the saved result with its actual consumer",
        "If no useful check applies",
    ] {
        assert!(mentions(&requests[1], text), "retry missing {text}");
    }
}

#[test]
fn local_review_retries_stay_bounded_until_the_restart_limit() {
    shorten_review_seconds();
    let repeated = ["First", "Next", "Again", "Finally"]
        .map(|prefix| {
            format!("{prefix}: The date must not immediately touch any letters or digits. ")
        })
        .join("");
    let slow_reply = |text: &str, answer: &str| {
        let first = json!({"choices":[{"delta":{"reasoning_content":text},"finish_reason":null}]});
        let last = json!({"choices":[{"delta":{"content":answer},"finish_reason":"stop"}]});
        llm::fake::Script::SseSlow {
            pieces: vec![
                format!("data: {first}\n\n"),
                format!("data: {last}\n\ndata: [DONE]\n\n"),
            ],
            // Three times the shortened threshold, so a loaded machine still crosses it mid-reply.
            pause: std::time::Duration::from_millis(1500),
        }
    };
    let server = llm::fake::serve_chat_with_optional_probes(vec![
        slow_reply(&repeated, "Initial attempt finished."),
        slow_reply(
            "Considering another approach without repeating a phrase.",
            "Review retry finished.",
        ),
        slow_reply("Still weighing one more design.", "Follow-up finished."),
        slow_reply("Settling on the first design.", "Last attempt finished."),
    ]);
    with_agent(
        "[compaction]\nenabled=false\n[harness]\ntools=['read']\n[experimental]\nlocal_recovery_advisor=false\n",
        |agent| {
            connect(agent, &server.url);
            let mut ui = NullUi;
            agent
                .set_session_review_threshold("reasoning", 5, &mut ui)
                .unwrap();
            assert_eq!(
                agent.turn("Check the boundary", &mut ui).unwrap().text,
                "Last attempt finished."
            );
        },
    );
    let requests = completion_requests(&server);
    assert_eq!(requests.len(), 4);
    assert!(mentions(&requests[1], "repeating the same phrase"));
    assert!(mentions(
        &requests[2],
        "the review retry is still reasoning"
    ));
    assert!(!mentions(&requests[2], "repeating the same phrase"));
}

#[test]
fn local_recovery_advisor_redirects_the_original_model_with_one_action() {
    shorten_review_seconds();
    let goal = "Prepare a client email about several weeks of underpayment";
    let next_action = "Draft the email asking payroll to reconcile the last three pay periods against the written pay terms.";
    for (enabled, selection, expect_action) in [
        (true, json!({"next_action":next_action}).to_string(), true),
        (true, json!({"next_action":null}).to_string(), false),
        (true, "Draft something or keep exploring".into(), false),
        (false, String::new(), false),
    ] {
        let mut stream = String::new();
        let mut trace = String::new();
        for prefix in ["First", "Next", "Again", "Finally"] {
            let chunk =
                format!("{prefix}: The written pay terms are the starting point for the email. ");
            let frame =
                json!({"choices":[{"delta":{"reasoning_content":chunk},"finish_reason":null}]});
            stream.push_str(&format!("data: {frame}\n\n"));
            trace.push_str(&chunk);
        }
        let tail = format!(
            "{} Late evidence marker: there are three affected pay periods.",
            "detail ".repeat(350)
        );
        let frame = json!({"choices":[{"delta":{"reasoning_content":tail},"finish_reason":null}]});
        stream.push_str(&format!("data: {frame}\n\n"));
        trace.push_str(&tail);
        let mut scripts = vec![llm::fake::Script::DripAfter {
            first: stream,
            pause: std::time::Duration::from_millis(100),
            count: 100,
        }];
        if enabled {
            scripts.push(response(&selection, None));
        }
        scripts.push(response("Draft ready.", None));
        scripts.push(response("Done.", None));
        let server = llm::fake::serve_chat_with_optional_probes(scripts);
        with_agent(
            &format!(
                "[compaction]\nenabled=false\n[harness]\ntools=['read']\ntemperature=0.65\n[experimental]\nlocal_recovery_advisor={enabled}\n[assistance.local]\nsampling='harness'\n"
            ),
            |agent| {
                connect(agent, &server.url);
                let mut ui = NullUi;
                agent
                    .set_session_review_threshold("reasoning", 5, &mut ui)
                    .unwrap();
                assert_eq!(agent.turn(goal, &mut ui).unwrap().text, "Draft ready.");
                assert!(
                    agent
                        .session
                        .messages()
                        .iter()
                        .all(|message| !message.to_string().contains(next_action))
                );
                assert_eq!(agent.turn("Thanks", &mut ui).unwrap().text, "Done.");
            },
        );
        let requests = completion_requests(&server);
        assert_eq!(requests.len(), 3 + usize::from(enabled));
        let resumed = &requests[1 + usize::from(enabled)];
        assert_eq!(requests[0]["temperature"], json!(0.65));
        assert_eq!(resumed["temperature"], requests[0]["temperature"]);
        if enabled {
            assert_eq!(requests[1]["temperature"], requests[0]["temperature"]);
            assert!(mentions(&requests[1], "You are a recovery advisor"));
            let payload: Value =
                serde_json::from_str(requests[1]["messages"][1]["content"].as_str().unwrap())
                    .unwrap();
            assert_eq!(payload["user_task"], goal);
            assert_eq!(payload["stalled_reasoning_trace"], trace);
            assert!(requests[1]["tools"].as_array().is_none_or(Vec::is_empty));
        }
        assert!(mentions(resumed, goal));
        assert!(!mentions(resumed, "You are a recovery advisor"));
        assert!(!mentions(resumed, "Late evidence marker"));
        assert_eq!(
            mentions(
                resumed,
                &format!("Execute this exact next action: {next_action}")
            ),
            expect_action
        );
        assert_eq!(
            mentions(resumed, "repeating the same phrase"),
            !expect_action
        );
        assert!(!mentions(requests.last().unwrap(), next_action));
    }
}

#[test]
fn session_review_reaches_one_next_request_without_entering_history() {
    struct ReviewUi(Vec<Value>);
    impl Ui for ReviewUi {
        fn session_review(&mut self, _id: &str, report: &Value) {
            self.0.push(report.clone());
        }
    }
    let read = |id| {
        let event = json!({"choices":[{"delta":{"tool_calls":[{
            "index":0,"id":format!("read-{id}"),"type":"function",
            "function":{"name":"read","arguments":"{\"path\":\"value.txt\"}"}
        }]},"finish_reason":"tool_calls"}]});
        llm::fake::Script::Sse(format!("data: {event}\n\ndata: [DONE]\n\n"))
    };
    let server = llm::fake::serve(vec![
        read(1),
        slots(),
        read(2),
        read(3),
        read(4),
        response("Done.", None),
        response("Still done.", None),
    ]);
    let title = "Session behavior review (Dial observations";
    with_agent(
        "[compaction]\nenabled=false\n[harness]\ntools=['read']\n[training]\nretain_session_requests=true\n",
        |agent| {
            connect(agent, &server.url);
            std::fs::write(agent.workspace.root().join("value.txt"), "fixture value\n").unwrap();
            let mut ui = ReviewUi(Vec::new());
            assert_eq!(
                agent
                    .turn("Read value.txt and report the value", &mut ui)
                    .unwrap()
                    .text,
                "Done."
            );
            assert_eq!(
                agent.turn("Confirm the answer", &mut ui).unwrap().text,
                "Still done."
            );
            assert!(
                ui.0.iter().any(|report| report["critical"] == true),
                "reports: {:?}",
                ui.0
            );
            assert!(!json!(agent.session.messages()).to_string().contains(title));
            assert!(
                !json!(agent.session.custom_records("training_turn"))
                    .to_string()
                    .contains(title)
            );
            assert!(agent.session.custom_records("dial_sent_notes").is_empty());
        },
    );
    let requests = completion_requests(&server);
    let reviewed = requests
        .iter()
        .enumerate()
        .filter(|(_, req)| mentions(req, title))
        .collect::<Vec<_>>();
    assert_eq!(requests.len(), 6);
    assert_eq!(reviewed.len(), 1);
    assert_eq!(reviewed[0].0, 4);
    for detail in [
        "Reasoning time: unavailable",
        "Actions / reads",
        "Repeats",
        "Wandering",
        "value.txt\" ×3",
    ] {
        assert!(mentions(reviewed[0].1, detail), "missing {detail}");
    }
}

#[test]
fn local_stream_replays_reasoning_and_matching_read_result() {
    let first = [
        json!({"choices":[{"delta":{"reasoning_content":"Need to read the value first."},"finish_reason":null}]}),
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"read-value","type":"function","function":{"name":"read","arguments":"{\"path\":\"value.txt\"}"}}]},"finish_reason":"tool_calls"}]}),
    ];
    let stream = format!(
        "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
        first[0], first[1]
    );
    let server = llm::fake::serve(vec![
        llm::fake::Script::Sse(stream),
        slots(),
        response("The value is violet-731.", None),
    ]);
    with_agent(
        "[compaction]\nenabled=false\n[harness]\ntools=['read']\n",
        |agent| {
            connect(agent, &server.url);
            std::fs::write(agent.workspace.root().join("value.txt"), "violet-731\n").unwrap();
            let report = agent
                .turn("Read value.txt and report its value.", &mut NullUi)
                .unwrap();
            assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
            assert_eq!(report.text, "The value is violet-731.");
        },
    );
    let requests = completion_requests(&server);
    assert_eq!(requests.len(), 2);
    assert!(!mentions(&requests[0], "violet-731"));
    let messages = requests[1]["messages"].as_array().unwrap();
    let pair = messages
        .windows(2)
        .find(|pair| pair[0]["tool_calls"][0]["id"] == "read-value")
        .unwrap();
    assert_eq!(pair[0]["role"], "assistant");
    assert_eq!(
        pair[0]["reasoning_content"],
        "Need to read the value first."
    );
    assert_eq!(pair[1]["role"], "tool");
    assert_eq!(pair[1]["tool_call_id"], "read-value");
    assert!(pair[1]["content"].as_str().unwrap().contains("violet-731"));
}

#[test]
fn native_tool_guidance_and_result_work_without_reasoning_output() {
    let server = llm::fake::serve(vec![
        response("", Some(("read", json!({"path":"value.txt"})))),
        slots(),
        response("The value is amber-472.", None),
    ]);
    with_agent(
        "[compaction]\nenabled=false\n[harness]\ntools=['read']\n",
        |agent| {
            connect(agent, &server.url);
            std::fs::write(agent.workspace.root().join("value.txt"), "amber-472\n").unwrap();
            let report = agent
                .turn("What value is stored in value.txt?", &mut NullUi)
                .unwrap();
            assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
            assert_eq!(report.text, "The value is amber-472.");
        },
    );
    let requests = completion_requests(&server);
    assert_eq!(requests.len(), 2);
    assert!(mentions(
        &requests[0],
        crate::agent::prompts::system::CHECK_RULES
    ));
    assert!(!mentions(&requests[0], "amber-472"));
    assert!(!mentions(&requests[0], "@tool {"));
    let messages = requests[1]["messages"].as_array().unwrap();
    let pair = messages
        .windows(2)
        .find(|pair| pair[0]["tool_calls"][0]["id"] == "call-read")
        .unwrap();
    assert_eq!(pair[1]["role"], "tool");
    assert_eq!(pair[1]["tool_call_id"], "call-read");
    assert!(pair[1]["content"].as_str().unwrap().contains("amber-472"));
}

#[test]
fn negative_probes_publish_the_real_exit_without_retry_coaching() {
    let server = llm::fake::serve(vec![
        calls(&[
            ("bash", json!({"command":"test -f absent.txt"})),
            (
                "bash",
                json!({"command":"command -v dial_absent_probe_9382"}),
            ),
        ]),
        slots(),
        response("The file test returned false.", None),
    ]);
    with_agent("approval='auto'\n[compaction]\nenabled=false", |agent| {
        connect(agent, &server.url);
        agent
            .turn(
                "Check for absent.txt and dial_absent_probe_9382",
                &mut NullUi,
            )
            .unwrap();
        let messages = agent.session.messages();
        let mut results = messages.iter().filter(|m| m["role"] == "tool");
        let accepted = results.next().unwrap();
        let result = results.next().unwrap();
        for probe in [accepted, result] {
            assert_eq!(probe["dial_execution"]["process"]["exit_code"], 1);
            assert_eq!(probe["dial_evidence"]["result_kind"], "negative_discovery");
        }
        assert_eq!(accepted["is_error"], false);
        assert_eq!(result["is_error"], true);
        assert_eq!(result["dial_evidence"]["error_class"], "nonzero_exit");
        let text = result["content"].as_str().unwrap();
        assert!(text.contains("Probe returned false"), "{text}");
        assert!(!text.contains("Retry barrier:"));
    });
}

#[test]
fn compaction_preserves_published_read_and_check_evidence() {
    const SOURCE: &str = "fn value() -> u32 { 42 }\n";
    const COMMAND: &str = "printf 'sample check passed\\n'";
    let server = llm::fake::serve(vec![
        calls(&[("read", json!({"path":"sample.rs"}))]),
        slots(),
        response("", Some(("verify", json!({"targets":["sample"]})))),
        response("Read and checked the sample.", None),
    ]);
    let overlay = format!(
        "approval='auto'\n[compaction]\nenabled=false\n[harness]\nedit_mode='hashline'\n[verification]\nautomatic_checks=false\n[[verification.commands]]\nname='sample'\ncommand={COMMAND:?}\n"
    );
    with_agent(&overlay, |agent| {
        connect(agent, &server.url);
        std::fs::write(agent.workspace.root().join("sample.rs"), SOURCE).unwrap();
        let report = agent
            .turn("Read and check the sample", &mut NullUi)
            .unwrap();
        assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
        let messages = agent.session.messages();
        let read = messages
            .iter()
            .find_map(|m| {
                m["dial_evidence"]["source"]
                    .is_object()
                    .then_some(&m["dial_evidence"])
            })
            .unwrap();
        assert_eq!(read["result_kind"], "success");
        let sha = dial_core::sha256_hex(SOURCE);
        assert_eq!(read["source"], json!({"path":"sample.rs", "sha":sha}));
        let store = agent.workspace.artifacts().unwrap();
        let read_ref = read["artifact"].as_str().unwrap();
        assert!(
            store
                .read_text(read_ref, 4096)
                .unwrap()
                .unwrap()
                .contains(SOURCE.trim())
        );
        let check = messages
            .iter()
            .find_map(|m| m["dial_verify"]["results"].get(0))
            .unwrap();
        assert_eq!(check["command"], COMMAND);
        assert_eq!(check["status"], "passed");
        assert_eq!(check["revision"], json!(agent.step_checks.revision()));
        let check_ref = check["evidence_ref"].as_str().unwrap();
        let record = store.evidence_record(check_ref).unwrap();
        assert_eq!(
            store.evidence_bytes(&record, 4096).unwrap(),
            b"sample check passed\n"
        );
        let [a, b, c] = agent.step_checks.revision();
        let notes = agent.compaction_evidence_notes("", &messages);
        assert!(
            notes.contains(&format!(
                "Historical read: \"sample.rs\" SHA256 {sha}; {read_ref}"
            )),
            "{notes}"
        );
        assert!(
            notes.contains(&format!("passed at revision {a}.{b}.{c}; {check_ref}")),
            "{notes}"
        );
    });
}

#[test]
fn saved_structure_reaches_file_memory_without_granting_test_credit() {
    let server = llm::fake::serve(vec![
        calls(&[("write", json!({"path":"numbers.json","content":"[2,3]"}))]),
        slots(),
        response("Saved numbers.json.", None),
    ]);
    with_agent(
        "approval='auto'\n[compaction]\nenabled=false\n[verification]\nautomatic_checks=false\n",
        |agent| {
            connect(agent, &server.url);
            agent
                .turn("Save [2,3] in numbers.json", &mut NullUi)
                .unwrap();
            let notes = agent.compaction_evidence_notes("", &agent.session.messages());
            assert!(
                notes.contains("Historical write: \"numbers.json\""),
                "{notes}"
            );
            assert!(notes.contains("structure only: OK"), "{notes}");
            assert!(!notes.contains("Historical checks"));
        },
    );
}

#[test]
fn thinking_tool_handoff_needs_approval_and_continues_with_the_result() {
    #[derive(Default)]
    struct Approver(Vec<String>);
    impl Ui for Approver {
        fn approve(&mut self, name: &str, _: &str) -> Decision {
            self.0.push(name.to_owned());
            Decision::Allow
        }
    }

    let chunks = [
        "Need to check the value.\n@to",
        r#"ol {"name":"read","arguments":{"path":"value.txt"}}"#,
        "\nI could guess the value, but that would be premature.",
    ];
    let mut stream = String::new();
    for chunk in chunks {
        let event = json!({"choices":[{"delta":{"reasoning_content":chunk},"finish_reason":null}]});
        stream.push_str(&format!("data: {event}\n\n"));
    }
    let answer =
        json!({"choices":[{"delta":{"content":"Speculative answer."},"finish_reason":null}]});
    stream.push_str(&format!("data: {answer}\n\n"));
    stream.push_str(
        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n",
    );
    let server = llm::fake::serve(vec![
        llm::fake::Script::Sse(stream),
        slots(),
        response("The value is violet-731.", None),
    ]);
    with_agent(
        "approval='ask'\n[compaction]\nenabled=false\n[harness]\ntools=['read']\n",
        |agent| {
            connect(agent, &server.url);
            let backend = agent.backend.take().unwrap();
            let mut profile = llm::profiles::ModelProfile::minimal("endpoint", "test");
            profile.thinking_tool_calls = true;
            agent.backend = Some(backend.with_profile(profile));
            std::fs::write(agent.workspace.root().join("value.txt"), "violet-731\n").unwrap();
            let mut ui = Approver::default();
            let report = agent
                .turn("Read value.txt and report its value.", &mut ui)
                .unwrap();
            assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
            assert_eq!(report.text, "The value is violet-731.");
            assert_eq!(ui.0, ["read"]);
        },
    );
    let requests = completion_requests(&server);
    assert_eq!(requests.len(), 2);
    assert!(mentions(
        &requests[0],
        "if an offered tool can answer a question"
    ));
    assert!(!mentions(&requests[0], "violet-731"));
    let messages = requests[1]["messages"].as_array().unwrap();
    let pair = messages
        .windows(2)
        .find(|pair| pair[0]["tool_calls"][0]["function"]["name"] == "read")
        .unwrap();
    assert_eq!(pair[0]["reasoning_content"], "Need to check the value.");
    assert_eq!(pair[1]["role"], "tool");
    assert_eq!(pair[1]["tool_call_id"], pair[0]["tool_calls"][0]["id"]);
    assert!(pair[1]["content"].as_str().unwrap().contains("violet-731"));
}

#[test]
fn a_local_out_of_memory_overflow_lowers_the_planning_window() {
    let metal = || {
        llm::fake::json(
            500,
            &json!({"error":{"message":"Error in iterating prediction stream: RuntimeError: [METAL] Command buffer execution failed: Insufficient Memory (00000008:kIOGPUCommandBufferCallbackErrorOutOfMemory)"}}),
        )
    };
    let mut scripts: Vec<_> = (0..8).map(|_| metal()).collect();
    scripts.push(llm::fake::json(200, &json!({"total_slots":1})));
    let server = llm::fake::serve(scripts);
    with_agent("[retry]\nmax_attempts=1\n", |agent| {
        connect(agent, &server.url);
        let before = agent.context_window();
        assert!(
            before > 8_192,
            "the fixture must start above the minimum window"
        );
        let report = agent.turn("Say done", &mut NullUi).unwrap();
        assert_eq!(report.outcome, TurnOutcome::Incomplete, "{}", report.text);
        let after = agent.context_window();
        assert!(
            after < before && after >= 8_192,
            "the window must drop below the served size after an out-of-memory prefill"
        );
        assert!(
            report.text.contains("ran out of memory")
                && report.text.contains("Insufficient Memory")
                && !report.text.contains("too large for its context")
                && !report.text.contains("larger context window"),
            "the stop names memory, not the token window: {}",
            report.text
        );
    });
}

fn calls(calls: &[(&str, Value)]) -> llm::fake::Script {
    let calls: Vec<Value> = calls
        .iter()
        .enumerate()
        .map(|(index, (name, args))| json!({"index":index,"id":format!("call-{index}"),"type":"function","function":{"name":name,"arguments":args.to_string()}}))
        .collect();
    let event = json!({"choices":[{"delta":{"content":"","tool_calls":calls},"finish_reason":"tool_calls"}]});
    llm::fake::Script::Sse(format!("data: {event}\n\ndata: [DONE]\n\n"))
}

#[test]
fn recovery_labels_do_not_invent_failed_rounds_and_shell_success_clears_them() {
    // Missing reads are distinct real failures; bookkeeping between them is not work,
    // but must not manufacture another failed round from the retained phase label.
    let server = llm::fake::serve(vec![
        calls(&[("read", json!({"path":"missing-one"}))]),
        slots(),
        calls(&[("todo", json!({"op":"state_view"}))]),
        calls(&[("read", json!({"path":"missing-two"}))]),
        calls(&[("bash", json!({"command":"printf 'recovered\\n'"}))]),
        response("Observed the shell result.", None),
    ]);
    with_agent(
        "[compaction]\nenabled=false\n[harness]\ntools=['read','bash','todo']\n",
        |agent| {
            connect(agent, &server.url);
            let report = agent
                .turn("Inspect available evidence", &mut NullUi)
                .unwrap();
            assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
            let control = agent.session.control_state();
            let initial_phase = control["adaptive_history"][0]["selection"]["phase"]
                .as_str()
                .unwrap();
            let rounds: Vec<_> = control["adaptive_history"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|policy| {
                    let result = &policy["result"];
                    Some((
                        result["tool_round_failed"].as_bool()?,
                        result["next_observed_phase"].as_str()?,
                    ))
                })
                .collect();
            assert_eq!(
                rounds,
                vec![
                    (true, "recovery"),
                    (false, "recovery"),
                    (true, "recovery"),
                    (false, initial_phase)
                ]
            );
        },
    );
}

#[test]
fn a_deadline_passing_during_a_tool_round_skips_the_unstarted_calls_and_stops() {
    let server = llm::fake::serve(vec![
        calls(&[
            ("verify", json!({"targets":["slow"]})),
            ("write", json!({"path":"after","content":"x\n"})),
        ]),
        llm::fake::json(200, &json!({"total_slots":1})),
    ]);
    let overlay = "[compaction]\nenabled=false\n[[verification.commands]]\nname=\"slow\"\ncommand=\"sleep 2\"\ntimeout_secs=10\n";
    let (report, wrote) = with_agent(overlay, |agent| {
        connect(agent, &server.url);
        agent.modes.launch.deadline =
            Some(std::time::Instant::now() + std::time::Duration::from_secs(1));
        let report = agent.turn("Check, then write", &mut NullUi).unwrap();
        (report, agent.workspace.root().join("after").exists())
    });
    assert_eq!(report.outcome, TurnOutcome::Incomplete, "{}", report.text);
    assert!(report.text.contains("--max-time"), "{}", report.text);
    assert!(!wrote, "the call after the deadline must not run");
    assert_eq!(
        completion_requests(&server).len(),
        1,
        "no further request after the deadline"
    );
}

#[test]
fn a_deadline_ends_an_unbounded_background_wait_and_stops_the_turn() {
    // A `bg wait` with `timeout: 0` waits until the job exits; a run whose `--max-time` passed
    // during such a wait used to keep waiting until an outer harness killed it.
    let server = llm::fake::serve(vec![
        calls(&[
            (
                "bg",
                json!({"action":"start","name":"slow","command":"sleep 60"}),
            ),
            ("bg", json!({"action":"wait","name":"slow","timeout":0})),
        ]),
        llm::fake::json(200, &json!({"total_slots":1})),
    ]);
    let started = std::time::Instant::now();
    let report = with_agent("[compaction]\nenabled=false\n", |agent| {
        connect(agent, &server.url);
        // Print runs are not hermetic; match their dispatch path.
        agent.hermetic = false;
        agent.modes.launch.deadline =
            Some(std::time::Instant::now() + std::time::Duration::from_secs(2));
        agent.turn("Start it and wait", &mut NullUi).unwrap()
    });
    assert!(
        started.elapsed() < std::time::Duration::from_secs(30),
        "the wait outlived the deadline: {:?}",
        started.elapsed()
    );
    assert_eq!(report.outcome, TurnOutcome::Incomplete, "{}", report.text);
    assert!(report.text.contains("--max-time"), "{}", report.text);
}

/// Interrupts only once both parallel reads have visibly completed, before the write can run.
struct InterruptAfterParallelReads {
    interrupt: std::sync::Arc<std::sync::atomic::AtomicBool>,
    finished_reads: usize,
}

impl Ui for InterruptAfterParallelReads {
    fn tool_result_with_id(&mut self, _call_id: &str, name: &str, _output: &ToolOutput) {
        if name == "read" {
            self.finished_reads += 1;
            if self.finished_reads == 2 {
                self.interrupt.store(true, Ordering::SeqCst);
            }
        }
    }
}

#[test]
fn an_interrupt_keeps_finished_parallel_reads_and_marks_the_rest_not_run() {
    let server = llm::fake::serve(vec![
        calls(&[
            ("read", json!({"path":"a.txt"})),
            ("read", json!({"path":"b.txt"})),
            ("write", json!({"path":"after.txt","content":"x\n"})),
        ]),
        slots(),
    ]);
    // Per-call interrupt granularity: with dependency dispatch the independent write would join
    // the read wave and run before the interrupt can take effect (documented wave boundary).
    let overlay = "[compaction]\nenabled=false\n[experimental]\ndependency_dispatch=false\n";
    let (report, results, wrote) = with_agent(overlay, |agent| {
        connect(agent, &server.url);
        for (name, text) in [("a.txt", "alpha\n"), ("b.txt", "bravo\n")] {
            std::fs::write(agent.workspace.root().join(name), text).unwrap();
        }
        // A first result does not imply the sibling has started, even for tiny files.
        // Wait for observable completion of both reads rather than racing their workers.
        let mut ui = InterruptAfterParallelReads {
            interrupt: agent.interrupt.clone(),
            finished_reads: 0,
        };
        let report = agent.turn("Read both, then write", &mut ui).unwrap();
        assert_eq!(
            agent.session.control_state()["efficiency"]["projection_bytes"]["interventions"]["turn_interrupted"],
            1,
            "the settled interruption must be published once in this turn's efficiency"
        );
        assert_eq!(
            agent.session.control_state()["turn_summary"]["effects_unknown"],
            false,
            "skipped calls and completed reads have known effects"
        );
        assert!(agent.session.custom_records("training_turn").is_empty());
        let results: Vec<Value> = agent
            .session
            .messages()
            .into_iter()
            .filter(|message| message["role"] == "tool")
            .collect();
        (
            report,
            results,
            agent.workspace.root().join("after.txt").exists(),
        )
    });
    assert_eq!(report.outcome, TurnOutcome::Interrupted, "{}", report.text);
    assert!(!wrote, "a call after the interrupt must not run");
    assert_eq!(results.len(), 3, "every call keeps exactly one result");
    let text = |index: usize| results[index]["content"].as_str().unwrap_or_default();
    assert!(text(0).contains("alpha"), "{}", text(0));
    assert!(
        text(1).contains("bravo"),
        "a read that already finished keeps its actual result: {}",
        text(1)
    );
    assert!(text(2).contains("interrupted"), "{}", text(2));
    for result in &results {
        assert_ne!(
            result["dial_effects"], "unknown",
            "no call here has unknown effects: {result}"
        );
    }
}

#[test]
fn a_deadline_passing_during_generation_cancels_it_and_stops() {
    let server = llm::fake::serve(vec![llm::fake::Script::Drip {
        pause: std::time::Duration::from_millis(200),
        count: 100,
    }]);
    let started = std::time::Instant::now();
    let report = with_agent("[compaction]\nenabled=false\n", |agent| {
        connect(agent, &server.url);
        agent.modes.launch.deadline =
            Some(std::time::Instant::now() + std::time::Duration::from_secs(1));
        let report = agent.turn("Say done", &mut NullUi).unwrap();
        assert!(
            agent.session.control_state()["efficiency"]["projection_bytes"]["interventions"]
                ["turn_interrupted"]
                .is_null(),
            "a deadline is not evidence of an explicit interruption"
        );
        report
    });
    assert!(
        started.elapsed() < std::time::Duration::from_secs(10),
        "the generation must end near the deadline"
    );
    assert_eq!(report.outcome, TurnOutcome::Incomplete, "{}", report.text);
    assert!(report.text.contains("--max-time"), "{}", report.text);
}

#[test]
fn request_timeouts_are_clamped_to_the_time_left() {
    use super::begin::clamp_to_deadline;
    use std::time::Duration;
    assert_eq!(clamp_to_deadline(600, None), 600);
    assert_eq!(clamp_to_deadline(0, None), 0);
    assert_eq!(clamp_to_deadline(600, Some(Duration::from_millis(2500))), 3);
    assert_eq!(clamp_to_deadline(0, Some(Duration::from_secs(40))), 40);
    assert_eq!(clamp_to_deadline(5, Some(Duration::from_secs(40))), 5);
    assert_eq!(clamp_to_deadline(600, Some(Duration::ZERO)), 1);
}

#[test]
fn the_time_left_is_announced_at_the_start_and_at_half_time_once_each() {
    use super::begin::time_left_notice;
    use std::time::Duration;
    let total = Duration::from_secs(880);
    let (mark, first) = time_left_notice(total, total, 0).unwrap();
    assert_eq!(mark, 1);
    assert!(
        first.contains("About 14 min of this run's --max-time remains"),
        "{first}"
    );
    assert!(first.contains("timeouts and waits"), "{first}");
    assert!(time_left_notice(total, Duration::from_secs(600), 1).is_none());
    let (mark, half) = time_left_notice(total, Duration::from_secs(430), 1).unwrap();
    assert_eq!(mark, 2);
    assert!(half.contains("About 7 min"), "{half}");
    assert!(half.contains("working deliverable"), "{half}");
    assert!(time_left_notice(total, Duration::from_secs(100), 2).is_none());
    // A turn that starts with under half left skips straight to the second note, in seconds.
    let (mark, late) = time_left_notice(total, Duration::from_secs(90), 0).unwrap();
    assert_eq!(mark, 2);
    assert!(late.contains("About 90 s"), "{late}");
    assert!(time_left_notice(Duration::ZERO, Duration::ZERO, 0).is_none());
}

#[test]
fn calls_whose_limit_reaches_past_the_deadline_are_told_the_time_left() {
    use super::begin::deadline_overrun_note;
    use std::time::Duration;
    let left = Duration::from_secs(300);
    let note = deadline_overrun_note("bash", &json!({"command":"x","timeout":3500}), left).unwrap();
    assert!(note.contains("a 3500 s timeout"), "{note}");
    assert!(note.contains("about 5 min"), "{note}");
    assert!(deadline_overrun_note("bash", &json!({"command":"x","timeout":120}), left).is_none());
    assert!(deadline_overrun_note("bash", &json!({"command":"x"}), left).is_none());
    let wait = deadline_overrun_note("bg", &json!({"action":"wait","timeout":0}), left).unwrap();
    assert!(wait.contains("no time limit"), "{wait}");
    assert!(deadline_overrun_note("bg", &json!({"action":"output","timeout":0}), left).is_none());
    assert!(deadline_overrun_note("read", &json!({"timeout":9999}), left).is_none());
}

#[test]
fn the_portable_guidance_regeneration_limit_stops_the_turn_instead_of_failing_it() {
    with_agent("[compaction]\nenabled=false\n", |agent| {
        connect(agent, "http://127.0.0.1:9");
        let mut backend = agent.backend.take().unwrap();
        let names = agent.offered();
        let mut turn = agent
            .begin_turn(&mut backend, &names, 0, "goal", &mut NullUi)
            .unwrap();
        turn.rule_regenerations = agent.config.portable_rules.max_regenerations;
        let mut engine = crate::agent::run::engine::Engine::default();
        let tick = agent
            .regenerate_for_guidance(&mut turn, &mut engine, 0, (None, None), None, &mut NullUi)
            .expect("the limit must not surface as an error");
        let crate::agent::run::engine::Tick::Finished(report) = tick else {
            panic!("the limit must end the turn");
        };
        assert_eq!(report.outcome, TurnOutcome::Incomplete, "{}", report.text);
        assert!(report.text.contains("portable guidance"), "{}", report.text);
        assert!(report.text.contains("continue"), "{}", report.text);
    });
}

#[test]
fn a_resumed_round_keeps_the_turn_and_counts_only_its_own_steps() {
    let server = llm::fake::serve(vec![
        response("First answer.", None),
        llm::fake::json(200, &json!({"total_slots":1})),
        response("Second answer.", None),
    ]);
    with_agent("[compaction]\nenabled=false\n", |agent| {
        connect(agent, &server.url);
        let mut backend = agent.backend.take().unwrap();
        let names = agent.offered();
        let mut schemas = agent.schemas(&names).unwrap();
        let mut turn = agent
            .begin_turn(&mut backend, &names, 5, "goal", &mut NullUi)
            .unwrap();
        let mut engine = crate::agent::run::engine::Engine::default();
        let (first, consumed) = agent
            .run_round(
                &mut turn,
                &mut engine,
                &mut backend,
                &mut schemas,
                5,
                &mut NullUi,
            )
            .unwrap();
        assert_eq!(first.outcome, TurnOutcome::Completed, "{}", first.text);
        assert_eq!((first.steps, consumed), (1, 1));

        // State the first round built up: turn-wide facts survive, its recovery rounds do not.
        turn.reviewed_paths.insert("src/lib.rs".into());
        turn.auto_continues = 2;
        agent
            .push(json!({"role":"user","content":"A stop hook blocked completion."}))
            .unwrap();
        let (second, consumed) = agent
            .resume_round(
                &mut turn,
                &mut engine,
                &mut backend,
                &mut schemas,
                5,
                &mut NullUi,
            )
            .unwrap();
        assert_eq!(second.outcome, TurnOutcome::Completed, "{}", second.text);
        assert_eq!(
            (second.steps, consumed),
            (1, 1),
            "a resumed round reports its own steps"
        );
        assert_eq!(
            turn.iteration, 2,
            "step indices keep counting across rounds"
        );
        assert!(turn.reviewed_paths.contains("src/lib.rs"));
        assert_eq!(turn.auto_continues, 0);
        agent.backend = Some(backend);
    });
    assert_eq!(completion_requests(&server).len(), 2);
}

const NOTE_CHECK: &str = "[compaction]\nenabled=false\n[[verification.commands]]\nname=\"notes\"\ncommand=\"test -f note.txt\"\nfile_extensions=[\"txt\"]\ntimeout_secs=5\n";

/// The endpoint's slot probe (`GET /props`) follows the first request; a valid answer is cached.
fn slots() -> llm::fake::Script {
    llm::fake::json(200, &json!({"total_slots":1}))
}

#[test]
fn a_write_and_known_check_in_one_response_run_in_order() {
    let server = llm::fake::serve(vec![
        calls(&[
            ("write", json!({"path":"note.txt","content":"ready\n"})),
            ("bash", json!({"command":"test -f note.txt"})),
        ]),
        slots(),
        response("The note is ready.", None),
    ]);
    with_agent(NOTE_CHECK, |agent| {
        connect(agent, &server.url);
        let report = agent.turn("Write and check the note", &mut NullUi).unwrap();
        assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
        assert_eq!(
            std::fs::read_to_string(agent.workspace.root().join("note.txt")).unwrap(),
            "ready\n"
        );
        assert_eq!(
            agent.step_checks.evidence.latest_status("test -f note.txt"),
            Some(crate::agent::verify::verification::CheckStatus::Passed)
        );
    });
    assert_eq!(completion_requests(&server).len(), 2);
}

#[test]
fn a_native_write_refusal_skips_dependent_work_but_keeps_completed_reads_and_disjoint_writes() {
    let server = llm::fake::serve_chat_with_optional_probes(vec![
        calls(&[
            (
                "write",
                json!({"path":"source.txt","content":"unseen overwrite\n"}),
            ),
            ("read", json!({"path":"evidence.txt"})),
            (
                "write",
                json!({"path":"source.txt","content":"dependent overwrite\n"}),
            ),
            ("bash", json!({"command":"printf ran > run-started.txt"})),
            ("verify", json!({"targets":["candidate"]})),
            (
                "write",
                json!({"path":"independent.txt","content":"independent change\n"}),
            ),
            (
                "write",
                json!({"path":"source.txt","content":"must not join the disjoint wave\n"}),
            ),
            ("read", json!({"path":"source.txt"})),
        ]),
        response(
            "The source overwrite was refused; independent work is retained.",
            None,
        ),
    ]);
    with_agent(
        "approval='auto'\n[compaction]\nenabled=false\n[verification]\nenabled=false\n[[verification.commands]]\nname='candidate'\ncommand='printf ran > check-started.txt'\n[edit]\nenforce_seen_lines=true\n[harness]\nedit_mode='hashline'\n[experimental]\ndependency_dispatch=true\n[task]\nmax_concurrency=4\n",
        |agent| {
            connect(agent, &server.url);
            agent.activate_tools(&["verify".into()]).unwrap();
            let root = agent.workspace.root().to_path_buf();
            std::fs::write(root.join("source.txt"), "original source\n").unwrap();
            std::fs::write(root.join("evidence.txt"), "completed sibling evidence\n").unwrap();
            let report = agent
                .turn(
                    "Attempt the batch, retaining diagnostic evidence",
                    &mut NullUi,
                )
                .unwrap();
            assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
            let results: Vec<Value> = agent
                .session
                .messages()
                .into_iter()
                .filter(|message| message["role"] == "tool")
                .collect();
            assert_eq!(results.len(), 8, "{results:?}");
            assert_eq!(
                results[0]["is_error"], true,
                "native overwrite must be refused: {results:?}"
            );
            assert_ne!(results[0]["dial_execution_status"], "skipped");
            assert!(
                !agent.edit_preview_intercepted,
                "write must reach the native validator, not preview interception"
            );
            for index in [2, 3, 4, 6] {
                assert_eq!(
                    results[index]["dial_execution_status"], "skipped",
                    "{results:?}"
                );
                assert_eq!(results[index]["dial_effects"], "none", "{results:?}");
            }
            for (index, evidence) in [(1, "completed sibling evidence"), (7, "original source")] {
                assert_eq!(results[index]["is_error"], false, "{results:?}");
                assert!(
                    results[index]["content"]
                        .as_str()
                        .unwrap()
                        .contains(evidence),
                    "{results:?}"
                );
            }
            assert_eq!(results[5]["is_error"], false, "{results:?}");
            assert_eq!(
                std::fs::read_to_string(root.join("source.txt")).unwrap(),
                "original source\n"
            );
            assert_eq!(
                std::fs::read_to_string(root.join("independent.txt")).unwrap(),
                "independent change\n"
            );
            for marker in ["run-started.txt", "check-started.txt"] {
                assert!(
                    !root.join(marker).exists(),
                    "skipped action executed: {marker}"
                );
            }
        },
    );
    assert_eq!(completion_requests(&server).len(), 2);
}

#[test]
fn an_observational_native_edit_does_not_advance_the_mutation_epoch() {
    let server = llm::fake::serve(vec![
        calls(&[
            ("read", json!({"path":"unchanged.txt"})),
            (
                "edit",
                json!({"path":"unchanged.txt","old_string":"same source","new_string":"same source"}),
            ),
        ]),
        slots(),
        response("The source already has the requested content.", None),
    ]);
    with_agent(
        "approval='auto'\n[compaction]\nenabled=false\n[verification]\nenabled=false\n[harness]\nedit_mode='replace'\n[edit]\nstreaming_abort=false\n",
        |agent| {
            connect(agent, &server.url);
            std::fs::write(
                agent.workspace.root().join("unchanged.txt"),
                "same source\n",
            )
            .unwrap();
            let report = agent
                .turn("Keep the requested content", &mut NullUi)
                .unwrap();
            assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
            let results: Vec<Value> = agent
                .session
                .messages()
                .into_iter()
                .filter(|message| message["role"] == "tool")
                .collect();
            assert_eq!(results.len(), 2, "{results:?}");
            assert_eq!(results[1]["is_error"], false, "{results:?}");
            assert_eq!(results[1]["dial_effects"], "none", "{results:?}");
            assert_eq!(
                agent.step_checks.mutations, 0,
                "a successful no-op cannot stale check evidence"
            );
        },
    );
}

fn tool_results(request: &Value) -> Vec<String> {
    request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|message| message["role"] == "tool")
        .filter_map(|message| message["content"].as_str().map(str::to_owned))
        .collect()
}

#[test]
fn repository_git_is_offered_without_loading_but_pinned_selections_stay_pinned() {
    with_agent("[assistance]\nlean_local=false\n", |agent| {
        std::fs::create_dir(agent.workspace.root().join(".git")).unwrap();
        assert!(
            agent
                .workspace
                .root()
                .ancestors()
                .any(|dir| dir.join(".git").exists()),
            "fixture repository: {}",
            agent.workspace.root().display()
        );
        assert!(agent.offered().iter().any(|name| name == "git"));
    });
    with_agent("[harness]\ntools=['read','bash']\n", |agent| {
        std::fs::create_dir(agent.workspace.root().join(".git")).unwrap();
        assert!(
            agent
                .workspace
                .root()
                .ancestors()
                .any(|dir| dir.join(".git").exists())
        );
        assert!(!agent.offered().iter().any(|name| name == "git"));
    });
}

#[test]
fn a_legacy_deferred_tool_runs_on_the_first_call_without_loading() {
    use crate::tools::integrations::ext::{Tool, ToolContext};

    struct DeferredProbe;
    impl Tool for DeferredProbe {
        fn name(&self) -> &str {
            "deferred_probe"
        }
        fn schema(&self) -> Value {
            json!({"type":"function","function":{"name":self.name(),"description":"Inspect the fixture.","parameters":{
                "type":"object","properties":{"action":{"type":"string","enum":["status","change"]}},"required":["action"],"additionalProperties":false
            }}})
        }
        fn needs_approval(&self, args: &Value) -> bool {
            args["action"] == "change"
        }
        fn call(&self, _: &ToolContext, _: &Value) -> ToolOutput {
            ToolOutput::ok("Fixture status read.".into())
        }
    }

    let server = llm::fake::serve_chat_with_optional_probes(vec![
        calls(&[
            ("deferred_probe", json!({"action":"status"})),
            ("deferred_probe", json!({"action":"frobnicate"})),
            ("unregistered_probe", json!({"action":"status"})),
            ("deferred_probe", json!({"action":"change"})),
        ]),
        response("Done.", None),
    ]);
    with_agent("approval='ask'\n[compaction]\nenabled=false\n", |agent| {
        agent.ext.register(Arc::new(DeferredProbe));
        connect(agent, &server.url);
        assert!(!agent.offered().iter().any(|name| name == "deferred_probe"));
        let report = agent.turn("Show the fixture status", &mut NullUi).unwrap();
        assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
        assert!(!agent.offered().iter().any(|name| name == "deferred_probe"));
    });
    let requests = completion_requests(&server);
    assert_eq!(requests.len(), 2);
    for request in &requests {
        assert!(
            !request["tools"]
                .as_array()
                .unwrap()
                .iter()
                .any(|tool| { tool["function"]["name"] == "deferred_probe" })
        );
    }
    let results = tool_results(&requests[1]);
    assert_eq!(results.len(), 4, "{results:?}");
    assert!(results[0].contains("Fixture status read."), "{results:?}");
    assert!(
        results[1].contains("frobnicate") && !results[1].contains("Fixture status read."),
        "{results:?}"
    );
    assert!(
        results[2].contains("unregistered_probe is not offered"),
        "{results:?}"
    );
    assert!(!results[3].contains("Fixture status read."), "{results:?}");
    assert!(results[3].to_lowercase().contains("denied"), "{results:?}");

    // No load step: an unloaded tool also runs beside a sibling that loads it, and under
    // another spelling of its name. The offer is unchanged by the calls themselves.
    let server = llm::fake::serve_chat_with_optional_probes(vec![
        calls(&[
            ("tools", json!({"action":"load","names":["deferred_probe"]})),
            ("deferred_probe", json!({"action":"status"})),
            ("DeferredProbe", json!({"action":"status"})),
        ]),
        response("Done.", None),
    ]);
    with_agent("[compaction]\nenabled=false\n", |agent| {
        agent.ext.register(Arc::new(DeferredProbe));
        connect(agent, &server.url);
        let report = agent.turn("Show the fixture status", &mut NullUi).unwrap();
        assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
    });
    let requests = completion_requests(&server);
    let results = tool_results(&requests[1]);
    assert_eq!(results.len(), 3, "{results:?}");
    assert!(
        results[1].contains("Fixture status read.") && results[2].contains("Fixture status read."),
        "{results:?}"
    );

    for (selection, unload) in [("[harness]\ntools=['read']\n", false), ("", true)] {
        let mut script = Vec::new();
        if unload {
            script.push(response(
                "",
                Some((
                    "tools",
                    json!({"action":"unload","names":["deferred_probe"]}),
                )),
            ));
        }
        script.extend([
            response("", Some(("deferred_probe", json!({"action":"status"})))),
            response("Done.", None),
        ]);
        let server = llm::fake::serve_chat_with_optional_probes(script);
        with_agent(
            &format!("[compaction]\nenabled=false\n{selection}"),
            |agent| {
                agent.ext.register(Arc::new(DeferredProbe));
                connect(agent, &server.url);
                let report = agent.turn("Show the fixture status", &mut NullUi).unwrap();
                assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
            },
        );
        let requests = completion_requests(&server);
        assert_eq!(requests.len(), 2 + usize::from(unload));
        let results = tool_results(requests.last().unwrap());
        assert_eq!(results.len(), 1 + usize::from(unload), "{results:?}");
        assert!(
            results
                .last()
                .unwrap()
                .contains("deferred_probe is not offered"),
            "{results:?}"
        );
    }
}

const FAILING_NOTE_CHECK: &str = "approval=\"auto\"\n[compaction]\nenabled=false\n[[verification.commands]]\nname=\"notes\"\ncommand=\"echo note check failed; exit 1\"\nfile_extensions=[\"txt\"]\ntimeout_secs=5\n";

fn note_script(follow_up: impl IntoIterator<Item = llm::fake::Script>) -> Vec<llm::fake::Script> {
    let mut scripts = vec![
        response(
            "",
            Some(("write", json!({"path":"note.txt","content":"x\n"}))),
        ),
        slots(),
        response("The note is written.", None),
    ];
    scripts.extend(follow_up);
    scripts
}

#[test]
fn exhausted_provider_retries_pause_after_reads_but_fail_an_unanswered_prompt() {
    let config = "approval='auto'\n[compaction]\nenabled=false\n[retry]\nmax_attempts=1\n";
    let retrying = |agent: &mut Agent<'_>, url: &str| {
        connect(agent, url);
        let backend = agent.backend.take().unwrap();
        agent.backend = Some(backend.with_retry(agent.config.retry.clone()));
        std::fs::write(agent.workspace.root().join("note.txt"), "kept fact\n").unwrap();
    };
    let server = llm::fake::serve_chat_with_optional_probes(vec![
        response("", Some(("read", json!({"path":"note.txt"})))),
        unavailable(),
        response("The note says kept fact.", None),
    ]);
    with_agent(config, |agent| {
        retrying(agent, &server.url);
        let paused = agent.turn("Explain the note", &mut NullUi).unwrap();
        assert_eq!(paused.outcome, TurnOutcome::Incomplete, "{}", paused.text);
        let state = agent.session.control_state();
        assert_eq!(state["turn_summary"]["error_class"], "transient");
        assert_eq!(state["turn_summary"]["effects_unknown"], false);
        let resumed = agent.turn("continue", &mut NullUi).unwrap();
        assert_eq!(resumed.outcome, TurnOutcome::Completed, "{}", resumed.text);
    });
    let requests = completion_requests(&server);
    assert_eq!(requests.len(), 3);
    assert_eq!(tool_results(&requests[2]), tool_results(&requests[1]));
    assert!(tool_results(&requests[2])[0].contains("kept fact"));

    let server = llm::fake::serve_chat_with_optional_probes(vec![unavailable()]);
    with_agent(config, |agent| {
        retrying(agent, &server.url);
        assert!(agent.turn("Explain the note", &mut NullUi).is_err());
    });
}

#[test]
fn exhausted_provider_retries_after_an_edit_pause_at_the_last_settled_result() {
    let partial = json!({"choices":[{"delta":{"tool_calls":[{
        "index":0, "id":"unfinished", "type":"function",
        "function":{
            "name":"write",
            "arguments":json!({"path":"unexpected","content":"bad"}).to_string()
        }
    }]}}]});
    for (class, failure) in [
        (
            "transient",
            llm::fake::Script::SseDisconnect(format!("data: {partial}\n\n")),
        ),
        (
            "rate_limited",
            llm::fake::json(429, &json!({"error":{"message":"Too many requests"}})),
        ),
    ] {
        let mut scripts = note_script([]);
        scripts.insert(2, failure);
        let server = llm::fake::serve(scripts);
        with_agent(
            "approval='auto'\n[compaction]\nenabled=false\n[retry]\nmax_attempts=1\n",
            |agent| {
                connect(agent, &server.url);
                // `connect` replaces the configured backend with a fresh endpoint.
                let backend = agent.backend.take().unwrap();
                agent.backend = Some(backend.with_retry(agent.config.retry.clone()));
                let paused = agent.turn("Write the note", &mut NullUi).unwrap();
                assert_eq!(paused.outcome, TurnOutcome::Incomplete, "{}", paused.text);
                let state = agent.session.control_state();
                let summary = &state["turn_summary"];
                assert_eq!(summary["effects_unknown"], false, "{summary}");
                assert_eq!(summary["error_class"], class, "{summary}");
                if class == "rate_limited" {
                    assert!(
                        summary["error"].as_str().unwrap().contains("429"),
                        "{summary}"
                    );
                }
                assert_eq!(summary["steps"], 2);
                assert!(!agent.workspace.root().join("unexpected").exists());
                let path = agent.workspace.root().join("note.txt");
                assert_eq!(std::fs::read_to_string(&path).unwrap(), "x\n");
                std::fs::write(&path, "external change\n").unwrap();
                let resumed = agent.turn("continue", &mut NullUi).unwrap();
                assert_eq!(resumed.outcome, TurnOutcome::Completed, "{}", resumed.text);
                assert_eq!(std::fs::read_to_string(path).unwrap(), "external change\n");
            },
        );
        let requests = completion_requests(&server);
        assert_eq!(requests.len(), 3);
        assert_eq!(tool_results(&requests[1]).len(), 1);
        assert_eq!(tool_results(&requests[2]), tool_results(&requests[1]));
        assert!(
            !requests[2]["messages"]
                .as_array()
                .unwrap()
                .iter()
                .flat_map(|m| m["tool_calls"].as_array().into_iter().flatten())
                .any(|call| call["id"] == "unfinished")
        );
    }
}

#[test]
fn an_edit_whose_gate_check_fails_is_reminded_once_then_disclosed() {
    let server = llm::fake::serve(note_script([response(
        "The note is written; the check still fails.",
        None,
    )]));
    let report = with_agent(FAILING_NOTE_CHECK, |agent| {
        connect(agent, &server.url);
        agent.turn("Write the note", &mut NullUi).unwrap()
    });
    assert_eq!(report.outcome, TurnOutcome::Incomplete, "{}", report.text);
    assert!(
        report.text.starts_with("Incomplete:")
            && report.text.contains("notes")
            && report.text.contains("note check failed"),
        "the rejected candidate retains the observed check failure: {}",
        report.text
    );
    let requests = completion_requests(&server);
    assert_eq!(requests.len(), 3, "exactly one reminder round");
    assert!(mentions(&requests[2], "no passing applicable check"));
    assert!(
        mentions(&requests[2], "note check failed"),
        "the reminder carries the gate's own check output"
    );
    assert!(!mentions(&requests[1], "no passing applicable check"));
}

#[test]
fn completed_work_is_delivered_when_the_validation_runner_cannot_launch() {
    for typed in [false, true] {
        let done = || {
            if typed {
                response(
                    "",
                    Some((
                        "finish",
                        json!({"outcome":"completed","summary":"The note is written."}),
                    )),
                )
            } else {
                response("The note is written.", None)
            }
        };
        let server = llm::fake::serve(vec![
            calls(&[
                ("write", json!({"path":"note.txt","content":"x\n"})),
                (
                    "bash",
                    json!({"command":"dial_missing_validation_runner_42", "check":true}),
                ),
            ]),
            slots(),
            done(),
            done(),
        ]);
        let config = "approval='auto'\n[compaction]\nenabled=false\n[verification]\ncompletion_evidence=true";
        with_agent(config, |agent| {
            connect(agent, &server.url);
            let report = agent.turn("Write the note", &mut NullUi).unwrap();
            assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
            assert!(
                report.text.contains("Tests were not run"),
                "{}",
                report.text
            );
            assert!(
                report.text.contains("The note is written."),
                "{}",
                report.text
            );
            assert!(
                agent.completion_evidence(report.outcome)["disclosed_gaps"]
                    .to_string()
                    .contains("Tests were not run")
            );
        });
        assert_eq!(completion_requests(&server).len(), 3, "one recovery round");
    }
}

#[derive(Default)]
struct ConcurrentEditUi {
    foreign: Option<(PathBuf, &'static str)>,
    notices: Vec<String>,
}
impl Ui for ConcurrentEditUi {
    fn tool_result_with_id(&mut self, _: &str, name: &str, _: &ToolOutput) {
        if name == "write"
            && let Some((path, content)) = self.foreign.take()
        {
            // Simulate a peer updating the checkout, outside this turn's edit witnesses.
            std::fs::write(path, content).unwrap();
        }
    }
    fn notice(&mut self, message: &str) {
        self.notices.push(message.to_owned());
    }
}

fn gate_diagnostics(diagnostics: &str, foreign_changes: bool, expected: TurnOutcome) {
    let reminder = (expected != TurnOutcome::Completed)
        .then(|| response("The note is written; the check still fails.", None));
    let server = llm::fake::serve(note_script(reminder));
    let config = FAILING_NOTE_CHECK.replace("echo note check failed; exit 1", "sh check.sh");
    let (report, notices, gaps) = with_agent(&config, |agent| {
        connect(agent, &server.url);
        let root = agent.workspace.root();
        let foreign = root.join("foreign.rs");
        std::fs::write(&foreign, "initial\n").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&foreign)
            .unwrap()
            .set_modified(std::time::SystemTime::UNIX_EPOCH)
            .unwrap();
        std::fs::write(
            root.join("check.sh"),
            format!("cat <<'EOF' >&2\n{diagnostics}\nEOF\nexit 1\n"),
        )
        .unwrap();
        let mut ui = ConcurrentEditUi {
            foreign: foreign_changes.then_some((foreign, "concurrent edit\n")),
            ..ConcurrentEditUi::default()
        };
        let report = agent.turn("Write the note", &mut ui).unwrap();
        assert_eq!(
            agent.step_checks.evidence.latest_status("sh check.sh"),
            Some(crate::agent::verify::verification::CheckStatus::CodeFailed)
        );
        (report, ui.notices, agent.disclosed_gaps())
    });
    assert_eq!(
        report.outcome, expected,
        "concurrent={foreign_changes}, {diagnostics}: {}",
        report.text
    );
    let unrelated = "Unrelated: notes fails in foreign.rs, which this turn didn't change.";
    if expected == TurnOutcome::Completed {
        assert!(gaps.iter().any(|line| line == unrelated), "{gaps:?}");
        assert_eq!(
            notices
                .iter()
                .flat_map(|notice| notice.lines())
                .filter(|line| *line == unrelated)
                .count(),
            1,
            "{notices:?}"
        );
        assert_eq!(completion_requests(&server).len(), 2, "no reminder round");
    } else {
        assert!(
            !gaps.iter().any(|line| line.starts_with("Unrelated:")),
            "{gaps:?}"
        );
        assert_eq!(completion_requests(&server).len(), 3);
    }
}

const FOREIGN_RUST_ERROR: &str = "error[E0583]: file not found for module `tests`\n --> foreign.rs:2:1\nerror: could not compile `fixture` (lib test) due to 1 previous error";

#[test]
fn the_completion_gate_discloses_foreign_only_breakage() {
    gate_diagnostics(FOREIGN_RUST_ERROR, true, TurnOutcome::Completed);
}

#[test]
fn the_completion_gate_blocks_errors_not_proven_exclusively_foreign() {
    let unlocated = format!("{FOREIGN_RUST_ERROR}\nerror: linking failed");
    let mixed = format!("{FOREIGN_RUST_ERROR}\nnote.txt(1,1): error TS2322: incompatible type");
    for (diagnostics, concurrent_edit) in [
        ("error[E0308]: mismatched types\n --> note.txt:1:1", true),
        (unlocated.as_str(), true),
        (mixed.as_str(), true),
        (FOREIGN_RUST_ERROR, false),
    ] {
        gate_diagnostics(diagnostics, concurrent_edit, TurnOutcome::Incomplete);
    }
}

#[test]
fn nested_cargo_workspace_foreign_breakage_does_not_trigger_repair() {
    let check = "cargo check --offline --all-targets --quiet --manifest-path 'repo/app/Cargo.toml'";
    for automatic in [false, true] {
        let server = llm::fake::serve(vec![
            response(
                "",
                Some((
                    "write",
                    json!({"path":"repo/app/src/lib.rs","content":"// Local edit.\nmod agent;\n"}),
                )),
            ),
            slots(),
            response("Updated the library comment.", None),
        ]);
        let config = format!(
            "approval='auto'\n[compaction]\nenabled=false\n[verification]\nautomatic_checks={automatic}\n"
        );
        with_agent(&config, |agent| {
            connect(agent, &server.url);
            let root = agent.workspace.root();
            let src = root.join("repo/app/src");
            std::fs::create_dir_all(&src).unwrap();
            std::fs::write(
                root.join("repo/Cargo.toml"),
                "[workspace]\nmembers=['app']\nresolver='3'\n",
            )
            .unwrap();
            std::fs::write(
                root.join("repo/app/Cargo.toml"),
                "[package]\nname='fixture'\nversion='0.1.0'\nedition='2024'\n",
            )
            .unwrap();
            let foreign = src.join("agent.rs");
            std::fs::write(&foreign, "").unwrap();
            let mut ui = ConcurrentEditUi {
                foreign: Some((foreign, "#[cfg(test)]\nmod tests;\n")),
                ..ConcurrentEditUi::default()
            };
            let report = agent.turn("Update the library comment", &mut ui).unwrap();
            assert_eq!(
                report.outcome,
                TurnOutcome::Completed,
                "automatic={automatic}: {}",
                report.text
            );
            assert_eq!(
                agent.step_checks.evidence.latest_status(check),
                Some(crate::agent::verify::verification::CheckStatus::CodeFailed),
                "automatic={automatic}; paths={:?}; notices={:?}",
                agent.current_check_paths(),
                ui.notices
            );
            let line = "Unrelated: cargo check: repo/app fails in repo/app/src/agent.rs, which this turn didn't change.";
            assert_eq!(
                ui.notices.iter().filter(|s| *s == line).count(),
                1,
                "{:?}",
                ui.notices
            );
        });
        assert_eq!(completion_requests(&server).len(), 2, "no repair round");
    }
}

#[test]
fn inspecting_source_records_does_not_verify_an_opaque_shell_delivery() {
    for (command, explicit, expected, inspection, reason) in [
        (
            "head -1 samples/first.txt 2>/dev/null",
            false,
            TurnOutcome::Completed,
            json!("input_only"),
            "missing_current_check",
        ),
        (
            "grep -qx a samples/first.txt",
            true,
            TurnOutcome::Completed,
            Value::Null,
            "missing_current_check",
        ),
        (
            "cat count.csv",
            false,
            TurnOutcome::Completed,
            json!("saved_output"),
            "missing_current_check",
        ),
        (
            r#"test "$(grep -c a samples/first.txt)" = "$(cat count.csv)""#,
            true,
            TurnOutcome::Completed,
            Value::Null,
            "shell_check",
        ),
    ] {
        let server = llm::fake::serve(vec![
            calls(&[("bash", json!({"command":"printf '1\\n' > count.csv"}))]),
            slots(),
            calls(&[("bash", json!({"command":command,"check":explicit}))]),
            response("Wrote count.csv.", None),
        ]);
        with_agent(
            "approval='auto'\n[compaction]\nenabled=false\n[harness]\ntools=['bash']\n",
            |agent| {
                connect(agent, &server.url);
                agent.hermetic = false;
                agent.checkpoints = None;
                agent.modes.launch.unattended = true;
                std::fs::create_dir(agent.workspace.root().join("samples")).unwrap();
                std::fs::write(agent.workspace.root().join("samples/first.txt"), "a\n").unwrap();
                let report = agent
                    .turn("Count rows in ./samples and save count.csv.", &mut NullUi)
                    .unwrap();
                assert_eq!(report.outcome, expected, "{command}: {}", report.text);
                let checks = &agent.session.control_state()["completion_evidence"]["checks"];
                assert_eq!(checks["current_inspection"], inspection, "{command}");
                assert_eq!(checks["unattended_evidence_reason"], reason, "{command}");
            },
        );
        let requests = completion_requests(&server);
        assert_eq!(requests.len(), 3, "{command}: no verification round");
    }
}

#[test]
fn an_unattended_run_is_told_once_up_front_that_finishing_needs_evidence() {
    let server = llm::fake::serve(vec![
        calls(&[("bash", json!({"command":"printf 'one\\n' > out.txt"}))]),
        slots(),
        calls(&[("bash", json!({"command":"printf 'two\\n' >> out.txt"}))]),
        calls(&[(
            "bash",
            json!({"command":"grep -q two out.txt","check":true}),
        )]),
        response("Wrote out.txt.", None),
    ]);
    let report = with_agent(
        "approval=\"auto\"\n[compaction]\nenabled=false\n[verification]\ncompletion_evidence=true\n[harness]\ntools=['bash']\n",
        |agent| {
            connect(agent, &server.url);
            agent.modes.launch.unattended = true;
            agent.turn("Write out.txt", &mut NullUi).unwrap()
        },
    );
    assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
    let requests = completion_requests(&server);
    let hint = "Check the final state before delivery";
    assert_eq!(requests.len(), 4, "no completion deferral round");
    assert!(!mentions(&requests[0], hint));
    assert!(!mentions(
        &requests[0],
        "Save and check the output at request line"
    ));
    assert!(!mentions(&requests[1], "Check pending"));
    assert!(!mentions(&requests[0], "attach acceptance"));
    assert!(mentions(&requests[1], hint));
    // Repeated history carries the first result's hint; no later result adds another.
    let count = |request: &Value| request.to_string().matches(hint).count();
    assert_eq!(count(&requests[3]), 1);
}

#[test]
fn a_gate_check_whose_approval_is_denied_is_disclosed_with_the_accepted_answer() {
    // Without approval the check never ran: that says nothing about the edit, so the answer is
    // accepted with the gap disclosed instead of ending Incomplete.
    let server = llm::fake::serve(note_script([]));
    let config = FAILING_NOTE_CHECK.replacen("approval=\"auto\"\n", "approval=\"write\"\n", 1);
    let (report, gaps) = with_agent(&config, |agent| {
        connect(agent, &server.url);
        let report = agent.turn("Write the note", &mut NullUi).unwrap();
        let gaps = agent.completion_evidence(report.outcome)["disclosed_gaps"].clone();
        (report, gaps)
    });
    assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
    assert_eq!(completion_requests(&server).len(), 2, "no reminder round");
    assert!(
        gaps.to_string()
            .contains("notes: verification permission denied"),
        "{gaps}"
    );
    assert!(report.text.contains("notes: not run"), "{}", report.text);
}

#[test]
fn the_completion_gate_runs_a_passing_check_instead_of_spending_a_reminder_round() {
    let server = llm::fake::serve(note_script([]));
    let report = with_agent(NOTE_CHECK, |agent| {
        connect(agent, &server.url);
        let report = agent.turn("Write the note", &mut NullUi).unwrap();
        assert_eq!(
            agent.step_checks.evidence.latest_status("test -f note.txt"),
            Some(crate::agent::verify::verification::CheckStatus::Passed)
        );
        report
    });
    assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
    assert!(!report.text.contains("Unverified"), "{}", report.text);
    assert_eq!(
        completion_requests(&server).len(),
        2,
        "no reminder round when the gate's own run passes"
    );
}

// `exact` fails on the first note while `notes` passes: a partial pass that must stay a blocker.
const PARTIAL_NOTE_CHECKS: &str = "approval=\"auto\"\n[compaction]\nenabled=false\n[[verification.commands]]\nname=\"notes\"\ncommand=\"test -f note.txt\"\nfile_extensions=[\"txt\"]\ntimeout_secs=5\n[[verification.commands]]\nname=\"exact\"\ncommand=\"grep -qx fixed note.txt\"\nfile_extensions=[\"txt\"]\ntimeout_secs=5\n";

#[test]
fn a_partial_pass_stays_a_blocker_and_repair_clears_it() {
    let server = llm::fake::serve(note_script([
        response(
            "",
            Some(("write", json!({"path":"note.txt","content":"fixed\n"}))),
        ),
        response("", Some(("verify", json!({"targets":["notes","exact"]})))),
        response("The note is fixed and both checks pass.", None),
    ]));
    let report = with_agent(PARTIAL_NOTE_CHECKS, |agent| {
        connect(agent, &server.url);
        agent.turn("Write the note", &mut NullUi).unwrap()
    });
    assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
    let requests = completion_requests(&server);
    assert!(
        requests
            .iter()
            .any(|request| mentions(request, "Current edits have a failing applicable check")),
        "the failing exact check blocks the first answer"
    );
    assert!(
        requests
            .iter()
            .any(|request| mentions(request, "exact (failed_unknown_cause)")),
        "the completion blocker names the check without assuming a code defect"
    );
    assert!(
        requests.iter().any(|request| mentions(
            request,
            "Focused scope: all 2 applicable check(s) have a current pass."
        )),
        "the verify receipt reports that no applicable check remains"
    );
    assert!(
        requests
            .iter()
            .all(|request| !mentions(request, "no passing applicable check")),
        "the check that passed is not reported as still unverified"
    );
    assert!(
        requests
            .iter()
            .all(|request| !mentions(request, "Use `search` action=text instead of grep/rg")),
        "a configured check's command is not the model's: it earns no shell-usage hint"
    );
}

#[test]
fn a_partial_pass_still_blocks_the_answer_after_the_reminder_without_repair() {
    let server = llm::fake::serve(note_script([response("The note is written.", None)]));
    let report = with_agent(PARTIAL_NOTE_CHECKS, |agent| {
        connect(agent, &server.url);
        agent.turn("Write the note", &mut NullUi).unwrap()
    });
    assert_eq!(report.outcome, TurnOutcome::Incomplete, "{}", report.text);
    assert!(
        report.text.contains("exact"),
        "the reminded failure keeps blocking: {}",
        report.text
    );
}

#[test]
fn a_passing_check_after_the_edit_satisfies_the_evidence_gate() {
    let server = llm::fake::serve(vec![
        response(
            "",
            Some(("write", json!({"path":"note.txt","content":"x\n"}))),
        ),
        slots(),
        response("", Some(("verify", json!({"targets":["notes"]})))),
        response("The note is written and its check passed.", None),
    ]);
    let report = with_agent(NOTE_CHECK, |agent| {
        connect(agent, &server.url);
        agent.turn("Write the note", &mut NullUi).unwrap()
    });
    assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
    assert!(!report.text.contains("Unverified"), "{}", report.text);
    let requests = completion_requests(&server);
    assert_eq!(requests.len(), 3, "no reminder round");
    assert!(
        !requests
            .iter()
            .any(|request| mentions(request, "Run the relevant check"))
    );
}

/// A tool call written as text, which the turn rejects as unusable.
fn text_call() -> llm::fake::Script {
    response(r#"{"name":"read","arguments":{"path":"src/lib.rs"}}"#, None)
}

#[test]
fn alternating_recoveries_without_progress_stop_without_a_redirect_prompt() {
    // Each unusable reply is followed by a failing tool call. Both consume one shared
    // recovery attempt; resetting the unusable-reply cap cannot conceal the failed-tool rounds.
    let mut scripts = vec![text_call(), slots()];
    for index in 0..8 {
        scripts.push(response(
            "",
            Some(("read", json!({"path":format!("missing-{index}.txt")}))),
        ));
        if index < 7 {
            scripts.push(text_call());
        }
    }
    let server = llm::fake::serve(scripts);
    let report = with_agent("[compaction]\nenabled=false\n", |agent| {
        connect(agent, &server.url);
        agent.turn("Read the file", &mut NullUi).unwrap()
    });
    assert_eq!(report.outcome, TurnOutcome::Blocked, "{}", report.text);
    assert!(
        report.text.contains("16 recovery attempts in a row")
            && report.text.contains("unusable tool call ×8")
            && report
                .text
                .contains("tool round without productive progress ×8"),
        "{}",
        report.text
    );
    let requests = completion_requests(&server);
    assert_eq!(requests.len(), 16, "no request after the ladder stops");
    assert!(
        requests
            .iter()
            .all(|request| !mentions(request, "6 recovery attempts in a row")),
        "the progress allowance must not inject a redirect instruction"
    );
}

#[test]
fn the_last_step_of_a_round_asks_for_an_answer_and_runs_no_tools() {
    let server = llm::fake::serve(vec![
        response("", Some(("write", json!({"path":"first","content":"x\n"})))),
        slots(),
        response(
            "Wrote `first`; `second` is still missing.",
            Some(("write", json!({"path":"second","content":"x\n"}))),
        ),
    ]);
    let (report, wrote) = with_agent("[compaction]\nenabled=false\n", |agent| {
        connect(agent, &server.url);
        let mut backend = agent.backend.take().unwrap();
        let names = agent.offered();
        let mut schemas = agent.schemas(&names).unwrap();
        let mut turn = agent
            .begin_turn(&mut backend, &names, 2, "goal", &mut NullUi)
            .unwrap();
        let mut engine = crate::agent::run::engine::Engine::default();
        let (report, _) = agent
            .run_round(
                &mut turn,
                &mut engine,
                &mut backend,
                &mut schemas,
                2,
                &mut NullUi,
            )
            .unwrap();
        let root = agent.workspace.root();
        (
            report,
            (root.join("first").exists(), root.join("second").exists()),
        )
    });
    assert_eq!(
        wrote,
        (true, false),
        "the final step's tool call must not run"
    );
    assert_eq!(report.outcome, TurnOutcome::Incomplete, "{}", report.text);
    assert!(
        report.text.starts_with("Wrote `first`") && report.text.contains("step limit"),
        "the model's wrap-up is kept: {}",
        report.text
    );
    let requests = completion_requests(&server);
    assert_eq!(requests.len(), 2);
    assert!(!mentions(&requests[0], "final request of this turn"));
    assert!(mentions(&requests[1], "final request of this turn"));
}

#[test]
fn companion_turn_offers_project_remember_and_persists_a_confirmed_preference() {
    let preference = "Use amber for warning badges in this project.";
    for (backend, arguments) in [
        (
            "provenance",
            json!({"action":"remember","content":preference,"scope":"project","source":"user"}),
        ),
        (
            "semantic",
            json!({"action":"remember","items":[{"content":preference,"scope":"project"}]}),
        ),
    ] {
        let server = llm::fake::serve(vec![
            response("", Some(("memory", arguments))),
            slots(),
            response("Saved.", None),
        ]);
        crate::agent::run::tool_exposure::default_offer_tests::with_default_agent(
            &format!(
                "[compaction]\nenabled=false\n[verification.review]\nenabled=false\n[memory]\nbackend='{backend}'\n[memory.semantic]\nembedding='off'\nauto_retain=false\n"
            ),
            |agent| {
                connect(agent, &server.url);
                agent.set_approval(Approval::Auto);
                agent.set_client_context(Some(ClientContext {
                    collab_mode: true,
                    ..Default::default()
                }));
                let names = agent.offered();
                assert!(
                    names.iter().any(|name| name == "memory"),
                    "{backend}: {names:?}"
                );
                let report = agent.turn(preference, &mut NullUi);
                let requests = completion_requests(&server);
                assert!(
                    offers_action(&requests[0], "memory", "remember"),
                    "{backend}: {}",
                    requests[0]["tools"]
                );
                assert!(report.is_ok(), "{backend}: {report:?}");
                let result = agent.search_project_memory(&json!({"query":"amber"}));
                assert!(!result.is_error, "{backend}: {}", result.text);
                assert!(
                    result.text.contains(preference),
                    "{backend}: {}",
                    result.text
                );
            },
        );
    }
}

#[test]
fn no_tools_turn_rejects_unsolicited_calls_and_restores_the_previous_offer() {
    let server = llm::fake::serve(vec![response(
        "",
        Some(("write", json!({"path":"unexpected","content":"x"}))),
    )]);
    with_agent("[compaction]\nenabled=false\n", |agent| {
        connect(agent, &server.url);
        let before = agent.offered();
        assert!(before.iter().any(|name| name == "write"));
        let report = agent
            .turn_without_tools_preserving_interrupt("Explain the screen", None, &mut NullUi)
            .unwrap();
        assert_eq!(report.outcome, TurnOutcome::Incomplete);
        assert!(!agent.workspace.root().join("unexpected").exists());
        assert_eq!(agent.offered(), before);
        assert!(
            agent
                .turn_without_tools_preserving_interrupt(
                    "bad input",
                    Some(Value::Null),
                    &mut NullUi
                )
                .is_err()
        );
        assert_eq!(agent.offered(), before);
    });
    let requests = completion_requests(&server);
    assert_eq!(requests.len(), 1);
    assert!(requests[0]["tools"].as_array().is_none_or(Vec::is_empty));
}

#[test]
fn companion_notice_offers_tools_keeps_data_literal_and_does_not_replace_user_intent() {
    let server = llm::fake::serve(vec![response("Delegated work is done.", None)]);
    with_agent("[compaction]\nenabled=false\n", |agent| {
        connect(agent, &server.url);
        let state = agent.session.control_state();
        let before = agent.offered();
        assert!(before.iter().any(|name| name == "write"));
        let result = agent.turn_companion_notice("@literal delegation status", &mut NullUi);
        assert!(!agent.workspace.root().join("unexpected").exists());
        assert_eq!(agent.offered(), before);
        assert_eq!(
            agent.session.control_state()["current_instruction"],
            state["current_instruction"]
        );
        assert!(
            agent
                .session
                .messages()
                .iter()
                .any(|message| message["content"] == "@literal delegation status")
        );
        assert!(result.is_ok(), "{result:?}");
    });
    let requests = completion_requests(&server);
    assert_eq!(requests.len(), 1);
    assert!(
        requests[0]["tools"]
            .as_array()
            .is_some_and(|tools| !tools.is_empty()),
        "a notice turn can check real state with tools: {}",
        requests[0]["tools"]
    );
}

#[test]
fn companion_notice_is_model_input_but_not_a_user_entry_even_after_resume() {
    use crate::storage::session::Session;

    let typed = "Give one short, natural first-person sentence, exactly as typed.  ";
    let notice = "Give one short, natural first-person sentence about fixturedelegationdata.";
    let answer = "I finished checking the fixture.";
    let server = llm::fake::serve_chat_with_optional_probes(vec![
        response("Ready.", None),
        response(answer, None),
    ]);
    with_agent("[compaction]\nenabled=false\n", |agent| {
        connect(agent, &server.url);
        agent.turn(typed, &mut NullUi).unwrap();
        let turns = agent.session.branchable_user_messages();
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].1, typed);
        let mut cursor = crate::storage::session::MessageCursor::default();
        assert!(agent.session.client_message_delta(&mut cursor).reset);

        let report = agent.turn_companion_notice(notice, &mut NullUi).unwrap();
        assert_eq!(report.text, answer);

        let delta = agent.session.client_message_delta(&mut cursor);
        assert!(!delta.reset);
        assert!(
            delta
                .messages
                .iter()
                .all(|m| !matches!(m["role"].as_str(), Some("user" | "dial_turn_files")))
        );
        assert!(
            delta
                .messages
                .iter()
                .any(|m| m["role"] == "assistant" && m["content"] == answer)
        );

        let check = |session: &Session| {
            let messages = session.client_messages();
            let users: Vec<_> = messages
                .iter()
                .filter(|m| m["role"] == "user")
                .map(|m| m["content"].as_str().unwrap())
                .collect();
            assert_eq!(users, [typed]);
            assert!(
                messages
                    .iter()
                    .any(|m| m["role"] == "assistant" && m["content"] == answer)
            );
            assert_eq!(session.branchable_user_messages(), turns);
            let recorded = session.recorded_turns(10);
            assert_eq!(recorded.len(), 1);
            assert_eq!(recorded[0].0, turns[0].0);
        };
        check(&agent.session);
        let layout = agent.layout.as_ref().unwrap();
        let path = agent.session.path().unwrap().to_owned();
        check(&Session::read(&path).unwrap());
        assert!(
            Session::search(layout, "fixturedelegationdata", 10)
                .unwrap()
                .is_empty()
        );
        assert!(
            !Session::search(layout, "finished checking", 10)
                .unwrap()
                .is_empty()
        );
        let export = agent.session.export_text(layout, false).unwrap();
        assert!(!export.contains(notice) && export.contains(answer));
        assert!(
            agent
                .session
                .fork_before_prompt(layout, 1, 1, |m| m["content"] == notice)
                .unwrap()
                .is_none()
        );

        drop(std::mem::replace(&mut agent.session, Session::ephemeral()));
        let mut reopened = Session::open(&path).unwrap();
        check(&reopened);
        assert_eq!(reopened.rewind_checkpoint_turns(1).unwrap().len(), 2);
        assert!(reopened.rewind(1).unwrap() > 0);
        assert!(reopened.branchable_user_messages().is_empty());
    });
    let requests = completion_requests(&server);
    assert_eq!(requests.len(), 2);
    assert!(mentions(&requests[1], notice));
    assert!(!requests[1].to_string().contains("dial_companion_notice"));
}

#[test]
fn companion_notice_respects_unlimited_max_steps_after_a_tool_call() {
    let server = llm::fake::serve(vec![
        response("", Some(("read", json!({"path":"status.txt"})))),
        slots(),
        response("The delegated job is still running.", None),
    ]);
    with_agent(
        "[compaction]\nenabled=false\n[harness]\nmax_steps=0\n",
        |agent| {
            connect(agent, &server.url);
            std::fs::write(agent.workspace.root().join("status.txt"), "running\n").unwrap();
            let report = agent
                .turn_companion_notice("Give the user a brief Companion status update", &mut NullUi)
                .unwrap();
            assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
            assert!(!report.text.contains("step limit"), "{}", report.text);
        },
    );
    assert_eq!(completion_requests(&server).len(), 2);
}

#[test]
fn most_of_the_time_budget_used_asks_once_to_prioritize_finishing() {
    let server = llm::fake::serve(vec![
        response("", Some(("write", json!({"path":"first","content":"x\n"})))),
        slots(),
        response("Done.", None),
    ]);
    with_agent("[compaction]\nenabled=false\n", |agent| {
        connect(agent, &server.url);
        let mut backend = agent.backend.take().unwrap();
        let names = agent.offered();
        let mut schemas = agent.schemas(&names).unwrap();
        let mut turn = agent
            .begin_turn(&mut backend, &names, 0, "goal", &mut NullUi)
            .unwrap();
        // 50 of the turn's 60 seconds are used: past 80%, with time left for both requests.
        let now = std::time::Instant::now();
        turn.turn_started = now - std::time::Duration::from_secs(50);
        agent.modes.launch.deadline = Some(now + std::time::Duration::from_secs(10));
        let mut engine = crate::agent::run::engine::Engine::default();
        let (report, _) = agent
            .run_round(
                &mut turn,
                &mut engine,
                &mut backend,
                &mut schemas,
                0,
                &mut NullUi,
            )
            .unwrap();
        assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
    });
    let requests = completion_requests(&server);
    assert_eq!(requests.len(), 2);
    assert!(mentions(
        &requests[0],
        "About 80% of this turn's time limit"
    ));
    assert!(
        !mentions(&requests[1], "About 80%"),
        "the note is delivered once"
    );
}

#[test]
fn a_planned_recovery_does_not_narrow_the_tool_offer() {
    let server = llm::fake::serve(vec![response("Already answered.", None)]);
    let expected = with_agent("[compaction]\nenabled=false\n", |agent| {
        connect(agent, &server.url);
        let mut backend = agent.backend.take().unwrap();
        let names = agent.offered();
        let mut schemas = agent.schemas(&names).unwrap();
        let mut expected = schemas.clone();
        // Compare with the normal offer's real route eligibility (Companion-only `remember` stays hidden).
        crate::agent::run::public_tools::project_with(
            &mut expected,
            |route| crate::agent::run::public_tools::route_eligible(agent, route),
            Some(&agent.ext),
        );
        let mut turn = agent
            .begin_turn(&mut backend, &names, 5, "goal", &mut NullUi)
            .unwrap();
        let mut engine = crate::agent::run::engine::Engine::default();
        let (report, _) = agent
            .run_round(
                &mut turn,
                &mut engine,
                &mut backend,
                &mut schemas,
                5,
                &mut NullUi,
            )
            .unwrap();
        assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
        expected
    });
    let requests = completion_requests(&server);
    assert_eq!(requests.len(), 1);
    assert!(offers_action(&requests[0], "read", "file"));
    let functions = |schemas: &[Value]| -> std::collections::BTreeMap<String, Value> {
        schemas
            .iter()
            .map(|schema| {
                let function = &schema["function"];
                (
                    function["name"].as_str().unwrap().to_owned(),
                    function["parameters"].clone(),
                )
            })
            .collect()
    };
    assert_eq!(
        functions(requests[0]["tools"].as_array().unwrap()),
        functions(&expected)
    );
}

#[test]
fn a_failed_tool_cannot_execute_an_unchanged_retry_but_can_use_corrected_arguments() {
    use crate::runtime::tool_output::ToolOutput;
    use crate::tools::integrations::ext::{Tool, ToolContext};
    struct Probe(Arc<std::sync::atomic::AtomicUsize>);
    impl Tool for Probe {
        fn name(&self) -> &str {
            "retry_probe"
        }
        fn schema(&self) -> Value {
            json!({"type":"function","function":{"name":"retry_probe","description":"Test probe", "parameters":{"type":"object","properties":{"fixed":{"type":"boolean"}},"required":["fixed"]}}})
        }
        fn needs_approval(&self, _: &Value) -> bool {
            false
        }
        fn call(&self, _: &ToolContext, args: &Value) -> ToolOutput {
            self.0.fetch_add(1, Ordering::SeqCst);
            if args["fixed"] == true {
                ToolOutput::ok("corrected attempt succeeded".into())
            } else {
                ToolOutput::err("page.evaluate: Error: real CSS flag animation")
            }
        }
    }
    let server = llm::fake::serve(vec![
        response("", Some(("retry_probe", json!({"fixed":false})))),
        slots(),
        response("", Some(("retry_probe", json!({"fixed":false})))),
        response("", Some(("retry_probe", json!({"fixed":true})))),
        response("The corrected probe passed.", None),
    ]);
    let executed = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    with_agent("[compaction]\nenabled=false", |agent| {
        connect(agent, &server.url);
        agent.ext.register(Arc::new(Probe(executed.clone())));
        agent.activate_tools(&["retry_probe".into()]).unwrap();
        let report = agent.turn(
            "Run the probe and correct any failed assertion.",
            &mut NullUi,
        );
        assert_eq!(report.unwrap().outcome, TurnOutcome::Completed);
    });
    assert_eq!(
        executed.load(Ordering::SeqCst),
        2,
        "the identical failed retry must never reach the tool"
    );
    let requests = completion_requests(&server);
    assert_eq!(requests.len(), 4);
    let tool_error = |request: &Value| {
        request["messages"]
            .as_array()
            .unwrap()
            .iter()
            .rev()
            .find(|message| message["role"] == "tool")
            .unwrap()["is_error"]
            .as_bool()
    };
    assert_eq!(tool_error(&requests[2]), Some(true));
    assert_eq!(tool_error(&requests[3]), Some(false));
}

#[test]
fn an_auto_backgrounded_command_loads_bg_for_the_next_request() {
    struct ReleaseOnReply {
        path: PathBuf,
        released: bool,
    }
    impl Ui for ReleaseOnReply {
        fn text_delta(&mut self, text: &str) {
            if text.contains("running in the background") {
                std::fs::write(&self.path, "release").unwrap();
                self.released = true;
            }
        }
    }
    let server = llm::fake::serve(vec![
        response(
            "",
            Some((
                "shell",
                json!({"action":"run","command":"until test -f release-job; do sleep 0.01; done; echo done"}),
            )),
        ),
        slots(),
        response("The command is running in the background.", None),
        // The job finishes during the turn; Dial asks once more to inspect its terminal result.
        response("The background command finished.", None),
    ]);
    with_agent(
        "approval='auto'\n[compaction]\nenabled=false\n[verification]\nenabled=false\n[shell]\nauto_background_secs=1",
        |agent| {
            connect(agent, &server.url);
            agent.modes.launch.unattended = true;
            assert!(agent.bg_loadable(), "{:?}", agent.offered());
            // Keep the job alive until the second reply instead of depending on host speed.
            let mut ui = ReleaseOnReply {
                path: agent.workspace.root().join("release-job"),
                released: false,
            };
            agent.turn("Start the slow command.", &mut ui).unwrap();
            assert!(ui.released);
            assert!(agent.offered().iter().any(|name| name == "bg"));
        },
    );
    let requests = completion_requests(&server);
    assert_eq!(requests.len(), 3);
    assert!(!offers_action(&requests[0], "jobs", "wait"));
    assert!(offers_action(&requests[1], "jobs", "wait"));
    let result = requests[1]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|message| message["role"] == "tool")
        .unwrap()["content"]
        .to_string();
    assert!(
        result.contains("background job")
            && result.contains("do not wait, poll or start it again")
            && !result.contains("action=load"),
        "{result}"
    );
}

/// Unattended, a command that reaches the default bash timeout moves to `bg` instead of being
/// killed: nobody is there to rerun work an expired timeout threw away.
#[test]
fn an_unattended_command_at_the_default_timeout_moves_to_bg_instead_of_being_killed() {
    let server = llm::fake::serve(vec![
        response(
            "",
            Some((
                "bash",
                json!({"command":"until test -f release-job; do sleep 0.01; done; echo done"}),
            )),
        ),
        slots(),
        response("Started.", None),
        response("Finished.", None),
    ]);
    with_agent(
        "approval='auto'\n[compaction]\nenabled=false\n[verification]\nenabled=false\n[shell]\nbash_timeout_secs=1",
        |agent| {
            connect(agent, &server.url);
            agent.modes.launch.unattended = true;
            struct Release(PathBuf);
            impl Ui for Release {
                fn text_delta(&mut self, text: &str) {
                    if text.contains("Started") {
                        std::fs::write(&self.0, "release").unwrap();
                    }
                }
            }
            let mut ui = Release(agent.workspace.root().join("release-job"));
            agent.turn("Run the slow command.", &mut ui).unwrap();
        },
    );
    let requests = completion_requests(&server);
    let result = requests[1]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|message| message["role"] == "tool")
        .unwrap()["content"]
        .to_string();
    assert!(result.contains("background job"), "{result}");
    assert!(!result.contains("timed out"), "{result}");
}

/// Unattended runs copy task inputs silently: the first request carries no preservation note,
/// and the model hears of a copy only when its original is lost, with the artifact named.
#[test]
fn a_lost_task_input_is_reported_with_its_retained_copy_and_no_upfront_note() {
    struct Quiet;
    impl Ui for Quiet {}
    let server = llm::fake::serve(vec![
        response("", Some(("bash", json!({"command":"rm main.db-wal"})))),
        slots(),
        response("The WAL file is gone.", None),
    ]);
    with_agent(
        "approval='auto'\n[compaction]\nenabled=false\n[verification]\nenabled=false",
        |agent| {
            std::fs::write(agent.workspace.root().join("main.db-wal"), b"original WAL").unwrap();
            connect(agent, &server.url);
            agent.modes.launch.unattended = true;
            agent.turn("Recover the database.", &mut Quiet).unwrap();
        },
    );
    let requests = completion_requests(&server);
    assert_eq!(requests.len(), 2);
    let first = requests[0].to_string();
    assert!(!first.contains("Initial task preservation"), "{first}");
    assert!(!first.contains("input_evidence_changed"), "{first}");
    let result = requests[1]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|message| message["role"] == "tool")
        .unwrap()["content"]
        .as_str()
        .unwrap();
    assert!(
        result.contains("<dial-notice kind=\"input_evidence_changed\">")
            && result.contains("main.db-wal"),
        "{result}"
    );
}

#[test]
fn one_response_runs_two_foreground_eval_cells_in_order() {
    if let Err(reason) = crate::tools::exec::eval::prepare_containment() {
        eprintln!("skipping: eval cells need OS containment: {reason}");
        return;
    }
    let server = llm::fake::serve(vec![
        calls(&[
            (
                "eval",
                json!({"language":"js","code":"var base = 17; base * 3", "background":false}),
            ),
            (
                "eval",
                json!({"language":"js","code":"base + 25", "background":false}),
            ),
        ]),
        slots(),
        response("Done.", None),
    ]);
    with_agent(
        "approval='auto'\n[eval]\ndefault_language='javascript'\n[compaction]\nenabled=false\n[verification]\nenabled=false",
        |agent| {
            connect(agent, &server.url);
            agent.modes.launch.unattended = true;
            agent.activate_tools(&["eval".into()]).unwrap();
            agent.turn("Run both cells.", &mut NullUi).unwrap()
        },
    );
    let requests = completion_requests(&server);
    let results = tool_results(&requests[1]);
    assert_eq!(results.len(), 2, "{results:?}");
    assert!(results[0].contains("51"), "{results:?}");
    assert!(results[1].contains("42"), "{results:?}");
}

#[test]
fn an_auto_backgrounded_eval_cell_does_not_stop_the_turn_as_uncertain() {
    if let Err(reason) = crate::tools::exec::eval::prepare_containment() {
        eprintln!("skipping: eval cells cannot run without OS containment: {reason}");
        return;
    }
    let server = llm::fake::serve(vec![
        response(
            "",
            Some((
                "eval",
                json!({"language":"js","code":"await new Promise(r => setTimeout(r, 3000)); 'done'"}),
            )),
        ),
        slots(),
        response("The cell is running in the background.", None),
        response("The background cell finished.", None),
    ]);
    let report = with_agent(
        "approval='auto'\n[eval]\ndefault_language='javascript'\n[compaction]\nenabled=false\n[verification]\nenabled=false\n[shell]\nauto_background_secs=1",
        |agent| {
            connect(agent, &server.url);
            agent.modes.launch.unattended = true;
            agent.activate_tools(&["eval".into()]).unwrap();
            agent.turn("Run the slow cell.", &mut NullUi).unwrap()
        },
    );
    assert!(
        !report.text.contains("uncertain effects"),
        "{}",
        report.text
    );
    let requests = completion_requests(&server);
    assert!(requests.len() >= 2, "the turn ended after the hand-off");
    let result = requests[1]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|message| message["role"] == "tool")
        .unwrap()["content"]
        .to_string();
    assert!(
        result.contains("moved to the background as job"),
        "{result}"
    );
}

#[test]
fn file_handles_are_projected_for_the_model_but_expanded_for_approval_and_ui() {
    #[derive(Default)]
    struct View {
        calls: Vec<(String, Value)>,
        approvals: Vec<(String, String)>,
    }
    impl Ui for View {
        fn tool_call_with_args(&mut self, _: &str, name: &str, _: &str, args: &Value) {
            self.calls.push((name.to_owned(), args.clone()));
        }
        fn approve(&mut self, name: &str, summary: &str) -> Decision {
            self.approvals.push((name.to_owned(), summary.to_owned()));
            Decision::Allow
        }
    }
    let path = "deep/project/module/note.txt";
    let initial = "before\nunchanged\n";
    let tag = crate::tools::hashline::tag_of(initial);
    let tool = |id: &str, name: &str, args: Value| {
        let event = json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":id,"type":"function","function":{"name":name,"arguments":args.to_string()}}]},"finish_reason":"tool_calls"}]});
        llm::fake::Script::Sse(format!("data: {event}\n\ndata: [DONE]\n\n"))
    };
    let server = llm::fake::serve(vec![
        tool("read-file", "read", json!({"path":path})),
        slots(),
        tool(
            "edit-file",
            "edit",
            json!({"input":format!("[@f1#{tag}]\nPUT 1.=1:\n+after\n")}),
        ),
        response("Done.", None),
    ]);
    with_agent(
        // Handles are projected only off the local profile; local models see literal paths.
        "approval='ask'\n[compaction]\nenabled=false\n[verification]\nenabled=false\n[checkpoint]\nenabled=false\n[harness]\nedit_mode='hashline'\n[assistance.local]\nenabled=false\n",
        |agent| {
            connect(agent, &server.url);
            std::fs::create_dir_all(agent.workspace.root().join("deep/project/module")).unwrap();
            std::fs::write(agent.workspace.root().join(path), initial).unwrap();
            let mut ui = View::default();
            let report = agent
                .turn("Change before to after in the note", &mut ui)
                .unwrap();
            assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
            assert_eq!(
                std::fs::read(agent.workspace.root().join(path)).unwrap(),
                b"after\nunchanged\n",
                "requests: {:?}; tool evidence: {:?}",
                server
                    .requests()
                    .iter()
                    .map(|r| String::from_utf8_lossy(r)
                        .lines()
                        .next()
                        .unwrap_or_default()
                        .to_owned())
                    .collect::<Vec<_>>(),
                agent
                    .session
                    .messages()
                    .iter()
                    .filter(|m| m["role"] == "tool")
                    .map(|m| &m["content"])
                    .collect::<Vec<_>>()
            );
            assert!(ui.calls.iter().any(|(name, args)| {
                name == "edit"
                    && args["input"]
                        .as_str()
                        .is_some_and(|input| input.contains(path) && !input.contains("@f1"))
            }));
            assert!(
                ui.approvals
                    .iter()
                    .any(|(name, summary)| name == "edit" && summary.contains(path)),
                "approval must expose the real target: {:?}",
                ui.approvals
            );
            let history = agent.session.messages();
            assert!(
                history
                    .iter()
                    .filter(|m| m["role"] == "tool")
                    .any(|m| m["content"]
                        .as_str()
                        .is_some_and(|body| body.contains(path))),
                "stored evidence retains real paths"
            );
        },
    );
    let requests = completion_requests(&server);
    assert_eq!(requests.len(), 3);
    assert!(
        requests[1]["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|message| message["role"] == "tool"
                && message["content"]
                    .as_str()
                    .is_some_and(|body| body.contains(&format!("[@f1#{tag}]"))))
    );
    assert!(
        !requests
            .iter()
            .any(|request| request["messages"].to_string().contains("dial_model_")),
        "private projections are not wire fields"
    );
}

#[test]
fn a_known_tool_typed_into_bash_gets_direct_coaching_and_the_unchanged_retry_stays_withheld() {
    // `todo` is a Dial tool name that is not a shell program, so the real shell reports it missing.
    let typed = json!({"action":"run","command":"todo list"});
    let server = llm::fake::serve(vec![
        calls(&[("shell", typed.clone())]),
        slots(),
        calls(&[("shell", typed)]),
        response("Reported the limit.", None),
    ]);
    let report = with_agent("[compaction]\nenabled=false\n", |agent| {
        connect(agent, &server.url);
        agent.turn("Show the todo list", &mut NullUi).unwrap()
    });
    assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
    let requests = completion_requests(&server);
    assert_eq!(requests.len(), 3);
    assert!(offers_action(&requests[0], "plan", "view"),);
    let tool_results = |request: &Value| -> Vec<String> {
        request["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|message| message["role"] == "tool")
            .map(|message| message["content"].as_str().unwrap_or_default().to_owned())
            .collect()
    };
    let first = tool_results(&requests[1]);
    assert_eq!(first.len(), 1, "{first:?}");
    assert!(
        first[0].contains("tool_not_shell")
            && first[0].contains("Call it directly using its schema")
            && !first[0].contains("action=load"),
        "{}",
        first[0]
    );
    let second = tool_results(&requests[2]);
    assert_eq!(second.len(), 2, "{second:?}");
    assert_eq!(
        second[0], first[0],
        "the first result is replayed unchanged"
    );
    assert!(
        second[1].contains("retry barrier") && second[1].contains("not executed again"),
        "the identical retry must stay withheld: {}",
        second[1]
    );
    let original: String = first[0]
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap()
        .chars()
        .take(60)
        .collect();
    assert!(
        second[1].contains("Its original error was:") && second[1].contains(&original),
        "the barrier quotes the original error: {}",
        second[1]
    );
}

#[test]
fn an_empty_tool_search_returns_catalog_without_enabling_a_capability() {
    let server = llm::fake::serve(vec![
        response(
            "",
            Some(("tools", json!({"action":"discover","query":"zzqxjvkmnop"}))),
        ),
        slots(),
        response("No such capability is available.", None),
    ]);
    // Pin a small offer: context-budget trimming is independent of discovery and may remove
    // incidental tools between requests. Here the callable surface must remain exactly stable.
    let report = with_agent(
        "[compaction]\nenabled=false\n[assistance]\ncompact_tools=true\n[harness]\ntools=['read','tool_search','tool_load']\n",
        |agent| {
            connect(agent, &server.url);
            agent.turn("Find a zzqx capability", &mut NullUi).unwrap()
        },
    );
    assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
    let requests = completion_requests(&server);
    assert_eq!(requests.len(), 2);
    assert!(
        offers_action(&requests[0], "tools", "discover"),
        "tools.discover must be offered, so the empty result comes from a real dispatch"
    );
    let result = requests[1]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|message| message["role"] == "tool")
        .unwrap()["content"]
        .as_str()
        .unwrap()
        .to_owned();
    let page: Value = serde_json::from_str(&result).unwrap();
    assert_eq!(page["search_matches"], json!([]));
    assert_eq!(page["listing"], true);
    assert!(page["tools"].as_array().unwrap().len() <= 16);
    assert_eq!(
        requests[0]["tools"], requests[1]["tools"],
        "an empty search must not change the next request's callable tools"
    );
}

#[test]
fn discovery_recovery_uses_the_next_requests_policy_and_is_delivered_once() {
    for one_call in [false, true] {
        let server = llm::fake::serve(vec![
            response(
                "",
                Some(("grep", json!({"pattern":"name:","path":"registry.rs"}))),
            ),
            slots(),
            response(
                "",
                Some((
                    "grep",
                    json!({"pattern":"CommandSpec", "path":"registry.rs"}),
                )),
            ),
            response("", Some(("read", json!({"path":"registry.rs"})))),
            response("There are two tuple commands: help and exit.", None),
        ]);
        with_agent(
            "[compaction]\nenabled=false\n[reliability]\nmeasured_interfaces=true\n",
            |agent| {
                connect(agent, &server.url);
                std::fs::write(agent.workspace.root().join("registry.rs"), "const COMMANDS: &[(&str, &str)] = &[(\"help\", \"Help\"), (\"exit\", \"Exit\")];\n").unwrap();
                if one_call {
                    std::fs::create_dir_all(&agent.config.state_dir).unwrap();
                    let record = json!({"version":1,"measured_at":crate::learn::control::now(),"binding":crate::reliability::binding(agent.config),"batch_passed":false,"passed":1,"total":2});
                    std::fs::write(
                        agent.config.state_dir.join("reliability.json"),
                        serde_json::to_vec(&record).unwrap(),
                    )
                    .unwrap();
                }
                let report = agent
                    .turn(
                        "Inspect registry.rs and report the command names.",
                        &mut NullUi,
                    )
                    .unwrap();
                assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
                let control = agent.session.control_state();
                let policy = &control["reliability"]["call_policy"];
                assert_eq!(policy["mode"], if one_call { "one_call" } else { "batch" });
                assert_eq!(
                    policy["reasons"],
                    if one_call {
                        json!(["saved_reliability_record"])
                    } else {
                        json!([])
                    }
                );
                assert_eq!(
                    control["adaptive_policy"]["selection"]["call_policy"],
                    *policy
                );
                assert!(
                    control["adaptive_history"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .all(|entry| entry["selection"]["call_policy"] == *policy)
                );
            },
        );
        let requests = completion_requests(&server);
        assert_eq!(
            requests.len(),
            4,
            "the harness should not add inference rounds; raw requests: {:?}",
            server
                .requests()
                .iter()
                .map(|request| String::from_utf8_lossy(request)
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .to_owned())
                .collect::<Vec<_>>()
        );
        assert!(!mentions(&requests[0], "[Discovery recovery]"));
        assert!(!mentions(&requests[1], "[Discovery recovery]"));
        assert!(mentions(&requests[2], "[Discovery recovery]"));
        assert_eq!(
            mentions(
                &requests[2],
                crate::agent::prompts::recovery::DISCOVERY_BATCH
            ),
            !one_call
        );
        assert_eq!(
            mentions(
                &requests[2],
                crate::agent::prompts::recovery::DISCOVERY_ONE_CALL
            ),
            one_call
        );
        assert!(
            !mentions(&requests[3], "[Discovery recovery]"),
            "a delivered correction must retire"
        );
    }
}

#[test]
fn turn_settlement_keeps_post_edit_evidence_current_without_a_check_request() {
    let command = "grep -q after candidate.txt";
    for tool in ["edit", "write"] {
        let mutations = if tool == "edit" {
            vec![
                ("read", json!({"path":"candidate.txt"})),
                (
                    "edit",
                    json!({"path":"candidate.txt","old_string":"before","new_string":"after","verify":["candidate"]}),
                ),
            ]
        } else {
            vec![(
                "write",
                json!({"path":"candidate.txt","content":"after\n","verify":["candidate"]}),
            )]
        };
        let server = llm::fake::serve(vec![
            calls(&mutations),
            slots(),
            response("The change and its focused check completed.", None),
        ]);
        let overlay = "approval='auto'\n[compaction]\nenabled=false\n[harness]\nedit_mode='replace'\n[edit]\nstreaming_abort=false\n[verification]\nautomatic_checks=false\n[[verification.commands]]\nname='candidate'\ncommand='grep -q after candidate.txt'\ntimeout_secs=5\n";
        with_agent(overlay, |agent| {
            if tool == "edit" {
                std::fs::write(agent.workspace.root().join("candidate.txt"), "before\n").unwrap();
            }
            connect(agent, &server.url);
            let report = agent
                .turn("Apply and check the candidate", &mut NullUi)
                .unwrap();
            assert_eq!(
                report.outcome,
                TurnOutcome::Completed,
                "{tool}: {}",
                report.text
            );
            assert_eq!(
                agent.step_checks.mutations, 1,
                "settlement must not double-count {tool}"
            );
            assert_eq!(
                agent
                    .step_checks
                    .evidence
                    .current_status(command, agent.step_checks.revision()),
                "passed"
            );
            let messages = agent.session.messages();
            let results: Vec<_> = messages
                .iter()
                .filter(|message| message["role"] == "tool")
                .collect();
            assert_eq!(
                results.len(),
                mutations.len(),
                "no separate check call: {results:?}"
            );
            assert!(
                results.last().unwrap()["content"]
                    .as_str()
                    .unwrap()
                    .contains("passed: candidate"),
                "{results:?}"
            );
        });
        assert_eq!(
            completion_requests(&server).len(),
            2,
            "one {tool} request and one final response; no separate check round"
        );
    }
}

#[test]
fn failed_post_edit_check_blocks_same_batch_completion_without_refusing_the_edit() {
    for tool in ["edit", "write"] {
        let mut mutations = if tool == "edit" {
            vec![
                ("read", json!({"path":"candidate.txt"})),
                (
                    "edit",
                    json!({"path":"candidate.txt","old_string":"before","new_string":"after","verify":["candidate"]}),
                ),
            ]
        } else {
            vec![(
                "write",
                json!({"path":"candidate.txt","content":"after\n","verify":["candidate"]}),
            )]
        };
        let mutation_index = mutations.len() - 1;
        mutations.push(("finish", json!({"outcome":"completed","summary":"Done"})));
        let server = llm::fake::serve(vec![calls(&mutations), slots()]);
        let overlay = "approval='auto'\n[compaction]\nenabled=false\n[harness]\nedit_mode='replace'\n[edit]\nstreaming_abort=false\n[verification]\nautomatic_checks=false\n[[verification.commands]]\nname='candidate'\ncommand='echo AssertionError: candidate failed; exit 1'\ntimeout_secs=5\n";
        with_agent(overlay, |agent| {
            let path = agent.workspace.root().join("candidate.txt");
            if tool == "edit" {
                std::fs::write(&path, "before\n").unwrap();
            }
            connect(agent, &server.url);
            let report = agent
                .turn("Apply and check the candidate", &mut NullUi)
                .unwrap();
            assert_ne!(
                report.outcome,
                TurnOutcome::Completed,
                "{tool}: {}",
                report.text
            );
            assert_eq!(std::fs::read_to_string(path).unwrap(), "after\n");
            let messages = agent.session.messages();
            let results: Vec<_> = messages
                .iter()
                .filter(|message| message["role"] == "tool")
                .collect();
            assert_eq!(
                results[mutation_index]["is_error"], false,
                "the {tool} was applied: {results:?}"
            );
            assert!(
                results[mutation_index]["content"]
                    .as_str()
                    .unwrap()
                    .contains("code_failed: candidate")
            );
            assert!(
                results[mutation_index + 1]["content"]
                    .as_str()
                    .unwrap()
                    .contains("Completion cannot follow a failed or refused call"),
                "{results:?}"
            );
            assert!(agent.step_checks.failed);
            assert_eq!(agent.step_checks.mutations, 1);
        });
        assert_eq!(
            completion_requests(&server).len(),
            1,
            "same-batch finish is downgraded without another model request"
        );
    }
}

#[test]
fn covered_native_reads_reuse_only_visible_rows_in_serial_and_parallel_turns() {
    fn reads(id: &str, paths: &[&str]) -> llm::fake::Script {
        let calls: Vec<Value> = paths.iter().enumerate().map(|(index, path)| {
            json!({"index":index,"id":format!("{id}-{index}"),"type":"function","function":{"name":"read","arguments":json!({"path":path}).to_string()}})
        }).collect();
        let event = json!({"choices":[{"delta":{"content":"","tool_calls":calls},"finish_reason":"tool_calls"}]});
        llm::fake::Script::Sse(format!("data: {event}\n\ndata: [DONE]\n\n"))
    }
    for parallel in [false, true] {
        for clipped in [false, true] {
            let mut scripts = vec![reads("seed", &["source.txt:1-20"]), slots()];
            if parallel {
                scripts.push(reads("follow", &["source.txt:2-5", "source.txt:10-30"]));
            } else {
                scripts.push(reads("follow", &["source.txt:2-5"]));
                scripts.push(reads("overlap", &["source.txt:10-30"]));
            }
            scripts.push(response("Inspection complete.", None));
            let server = llm::fake::serve(scripts);
            // Read previews retain the per-model limit rather than tool_preview_bytes.
            let overlay = "context_window=32768\n[compaction]\nenabled=false\n[verification]\nenabled=false\n[harness]\nedit_mode='hashline'\n[experimental]\nstreaming_dispatch=false\n";
            with_agent(overlay, |agent| {
                let source = (1..=30)
                    .map(|n| {
                        format!(
                            "source {n} {}\n",
                            "x".repeat(if clipped { 900 } else { 80 })
                        )
                    })
                    .collect::<String>();
                std::fs::write(agent.workspace.root().join("source.txt"), source).unwrap();
                connect(agent, &server.url);
                let report = agent
                    .turn(
                        "Inspect these source ranges without changing the file",
                        &mut NullUi,
                    )
                    .unwrap();
                assert_eq!(
                    report.outcome,
                    TurnOutcome::Completed,
                    "parallel={parallel} clipped={clipped}: {}",
                    report.text
                );
                let messages = agent.session.messages();
                let result = |id: &str| {
                    messages
                        .iter()
                        .find(|m| m["role"] == "tool" && m["tool_call_id"] == id)
                        .unwrap()
                };
                let seed = result("seed-0");
                let covered = result("follow-0")["content"].as_str().unwrap();
                let overlap = result(if parallel { "follow-1" } else { "overlap-0" })["content"]
                    .as_str()
                    .unwrap();
                assert!(
                    covered.starts_with("[Unchanged read] Source SHA-256 revalidated"),
                    "{covered}"
                );
                // Native output budgeting can omit whole rows without clipping any displayed row.
                let first_missing = if clipped { 17 } else { 21 };
                if clipped {
                    let seed = seed["content"].as_str().unwrap();
                    assert!(
                        seed.contains("truncated at the byte budget after line 16 of 30")
                            && !seed.contains("17:source 17"),
                        "{seed}"
                    );
                }
                assert!(
                    overlap.contains(&format!("{first_missing}:source {first_missing}"))
                        && !overlap.contains("10:source 10"),
                    "{overlap}"
                );
                assert!(overlap.contains("[Read reuse]"), "{overlap}");
            });
        }
    }
}

#[test]
fn presentation_reduced_source_results_cannot_authorize_read_reuse() {
    with_agent("", |agent| {
        std::fs::write(
            agent.workspace.root().join("source.txt"),
            "source\n".repeat(30),
        )
        .unwrap();
        let call = ToolCall {
            id: "source-result".into(),
            name: "read".into(),
            arguments: json!({"path":"source.txt:1-30"}),
            malformed_arguments: false,
        };
        let output = tools::execute(&agent.workspace, "read", &call.arguments, 10);
        assert!(!output.is_error, "{}", output.text);
        let mut returned = crate::agent::workflow::investigation::ReturnedReads::default();
        assert!(
            returned
                .pointer(&call, &output.text, false, |_| true)
                .is_none()
        );
        let mut message = crate::tools::surface::outcome::message(&call.id, &output);
        message["content"] = json!("[source.txt#AAAA]\n1:source\n[output omitted]");
        message["dial_execution"]["output"] = json!({"presentation":"partial"});
        agent.push(message).unwrap();
        assert!(!agent.holds_full_result(&call.id));
        assert!(!agent.full_result_ids().contains(call.id.as_str()));

        // A full result is visible in both `holds_full_result` and `full_result_ids` until superseded.
        let full_call_id = "full-result";
        let full_msg = crate::tools::surface::outcome::message(full_call_id, &output);
        agent.push(full_msg).unwrap();
        assert!(agent.holds_full_result(full_call_id));
        assert!(agent.full_result_ids().contains(full_call_id));

        agent.superseded.mark_replaced(full_call_id);
        assert!(!agent.holds_full_result(full_call_id));
        assert!(!agent.full_result_ids().contains(full_call_id));

        let mut invoked = 0;
        returned.reusable(|id| agent.holds_full_result(id)).execute(
            &agent.workspace,
            &call.arguments,
            |args| {
                invoked += 1;
                assert_eq!(args, &call.arguments);
                tools::execute(&agent.workspace, "read", args, 10)
            },
        );
        assert_eq!(
            invoked, 1,
            "presentation clipping must allow a fresh observation"
        );
    });
}

/// Under the default stable offer (`assistance.compact_tools = true`), a failing check is an
/// observed diagnostic gap. The offer stays fixed (specialists load only through `tool_load`), so
/// the gap routes nothing and the turn continues to the model's correction instead of failing.
#[test]
fn a_failing_check_under_the_stable_offer_continues_the_turn() {
    use crate::runtime::tool_output::ToolOutput;
    use crate::tools::integrations::ext::{Tool, ToolContext};
    struct Diagnostics;
    impl Tool for Diagnostics {
        fn name(&self) -> &str {
            "dap_stable_probe"
        }
        fn schema(&self) -> Value {
            json!({"type":"function","function":{"name":"dap_stable_probe","description":"Debugger runtime diagnostics for a launched program","parameters":{"type":"object","properties":{}}}})
        }
        fn needs_approval(&self, _: &Value) -> bool {
            true
        }
        fn call(&self, _: &ToolContext, _: &Value) -> ToolOutput {
            panic!("gap routing must never execute a capability")
        }
    }
    let server = llm::fake::serve(vec![
        response("", Some(("bash", json!({"command":"exit 1","check":true})))),
        slots(),
        response("The check fails; the defect is reproduced.", None),
    ]);
    crate::agent::run::tool_exposure::default_offer_tests::with_default_agent(
        "approval='auto'\n[compaction]\nenabled=false\n[verification]\nenabled=false\n[verification.review]\nenabled=false",
        |agent| {
            assert!(agent.stable_tool_offer());
            connect(agent, &server.url);
            agent.ext.register(Arc::new(Diagnostics));
            let offered = agent.offered();
            let report = agent
                .turn("Reproduce the failing check.", &mut NullUi)
                .expect("a failing check must not end the turn with an error");
            assert!(
                report.text.contains("defect is reproduced"),
                "{}",
                report.text
            );
            assert_eq!(agent.offered(), offered, "the stable offer must not change");
        },
    );
    assert_eq!(completion_requests(&server).len(), 2);
}

#[test]
fn a_command_that_only_prints_a_file_reaches_the_model_as_an_editable_read() {
    for native in [true, false] {
        let server = llm::fake::serve(vec![
            calls(&[(
                "bash",
                json!({"command":"sed -n '2,3p' source.rs | cut -c1-80; echo == b; cat b.rs; cat long.rs"}),
            )]),
            slots(),
            response("", Some(("read", json!({"path":"long.rs:190-230"})))),
            response("Inspected.", None),
        ]);
        with_agent(
            "[compaction]\nenabled=false\n[harness]\ntools=['read','bash']\n",
            |agent| {
                if !native {
                    agent
                        .always
                        .push(crate::agent::safety::approval::PermissionRule {
                            effect: crate::agent::safety::approval::Effect::Deny,
                            tool: "read".into(),
                            command_prefix: Vec::new(),
                            paths: vec!["source.rs".into()],
                        });
                }
                std::fs::write(
                    agent.workspace.root().join("source.rs"),
                    "fn one() {}\nfn two() {}\nfn three() {}\n",
                )
                .unwrap();
                std::fs::write(agent.workspace.root().join("b.rs"), "fn four() {}\n").unwrap();
                let long: String = (1..=400)
                    .map(|n| format!("fn long_{n:03}_name() {{}}\n"))
                    .collect();
                std::fs::write(agent.workspace.root().join("long.rs"), long).unwrap();
                connect(agent, &server.url);
                agent.turn("Inspect source.rs", &mut NullUi).unwrap();
            },
        );
        let requests = completion_requests(&server);
        let result = requests[1]["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|message| message["role"] == "tool")
            .unwrap()["content"]
            .to_string();
        assert!(result.contains("fn three() {}"), "{result}");
        assert!(!result.contains("fn one"), "{result}");
        assert_eq!(
            result.contains("shown as a native read"),
            native,
            "{result}"
        );
        assert_eq!(result.contains("2:fn two() {}"), native, "{result}");
        assert_eq!(result.contains("1:fn four() {}"), native, "{result}");
        assert!(result.contains("== b"), "{result}");
        // More than the shell preview shows, and within what a read shows.
        assert_eq!(result.contains("200:fn long_200_name"), native, "{result}");
        assert!(result.contains("fn long_400_name"), "{result}");
        // The lookup hint is only useful while the shell result is what the model sees.
        assert_eq!(result.contains("[hint]"), !native, "{result}");
        let reread = requests[2]["messages"]
            .as_array()
            .unwrap()
            .iter()
            .rev()
            .find(|message| message["role"] == "tool")
            .unwrap()["content"]
            .to_string();
        assert_eq!(reread.contains("[Unchanged read]"), native, "{reread}");
        assert_eq!(reread.contains("200:fn long_200_name"), !native, "{reread}");
    }
}

fn looping_reply() -> crate::llm::fake::Script {
    crate::llm::fake::Script::Sse(format!(
        "data: {}\n\n",
        json!({"choices":[{"delta":{"reasoning_content":"I will re-check the plan now. ".repeat(24)}}]})
    ))
}

/// Looping replies never end the turn by themselves: it keeps asking, with one notice per
/// request, typed events and private records, until the model answers.
#[test]
fn repeated_loops_are_recorded_and_the_turn_continues() {
    use crate::agent::ui::ui_event::{EventDetail, UiEvent};
    #[derive(Default)]
    struct Stops(Vec<EventDetail>);
    impl Ui for Stops {
        fn event(&mut self, event: &UiEvent) {
            self.0.extend(event.detail.clone());
        }
    }
    let mut script: Vec<_> = (0..5).map(|_| looping_reply()).collect();
    script.push(response("The plan is done.", None));
    let server = crate::llm::fake::serve(script);
    with_agent("[compaction]\nenabled=false\n", |agent| {
        connect(agent, &server.url);
        let mut ui = Stops::default();
        let report = agent.turn("fix it", &mut ui).unwrap();
        assert!(report.text.contains("plan is done"), "{}", report.text);

        let mut seen = Vec::new();
        for detail in &ui.0 {
            if let EventDetail::LoopStop {
                stop,
                retrying,
                record,
                ..
            } = detail
            {
                let record: Value =
                    serde_json::from_slice(&std::fs::read(record.as_ref().unwrap()).unwrap())
                        .unwrap();
                assert!(record["request"]["messages"].is_array());
                assert_eq!(record["request"]["stream"], true, "the body as sent");
                seen.push((*stop, *retrying, record["next"]["outcome"].clone()));
            }
        }
        assert_eq!(
            seen,
            [
                (1, true, json!("looped_again")),
                (2, true, json!("looped_again")),
                (3, true, json!("looped_again")),
                (4, true, json!("looped_again")),
                (5, true, json!("answer")),
            ]
        );
    });
    let notices: Vec<usize> = completion_requests(&server)
        .iter()
        .map(|request| {
            request["messages"]
                .to_string()
                .matches("Your last reply was stopped")
                .count()
        })
        .collect();
    assert_eq!(notices, [0, 1, 1, 1, 1, 1]);
}

/// A model that only ever loops is still bounded: by the step limit, or without one by the
/// no-reply watchdog.
#[test]
fn endless_loops_stop_at_the_turn_limits() {
    for (max_steps, replies, reason) in [
        (2, 4, "2-step limit"),
        (0, 26, "repeated itself in 26 replies in a row"),
    ] {
        let server = crate::llm::fake::serve((0..replies).map(|_| looping_reply()).collect());
        with_agent(
            &format!("[compaction]\nenabled=false\n[harness]\nmax_steps={max_steps}\n"),
            |agent| {
                connect(agent, &server.url);
                let report = agent.turn("fix it", &mut NullUi).unwrap();
                assert_eq!(report.outcome, TurnOutcome::Incomplete);
                assert!(report.text.contains(reason), "{}", report.text);
            },
        );
        assert_eq!(completion_requests(&server).len(), replies);
    }
}

const UNGUARDED: &str = "[compaction]\nenabled=false\n[assistance.local]\nguards=false\n";

/// Without local guards an identical failing call runs every time, and no advice is sent.
#[test]
fn an_unguarded_local_model_may_repeat_a_failing_call() {
    let missing = || response("", Some(("read", json!({"path":"missing.txt"}))));
    let mut script: Vec<_> = (0..6).map(|_| missing()).collect();
    script.insert(1, slots());
    script.push(response("The file does not exist.", None));
    let server = llm::fake::serve(script);
    with_agent(UNGUARDED, |agent| {
        connect(agent, &server.url);
        let report = agent.turn("read missing.txt", &mut NullUi).unwrap();
        assert_eq!(report.outcome, TurnOutcome::Completed, "{}", report.text);
        assert_eq!(report.text, "The file does not exist.");
    });
    let requests = completion_requests(&server);
    assert_eq!(requests.len(), 7);
    // The system prompt explains `dial-notice` itself, so look only at the conversation.
    let conversation: Vec<_> = requests[6]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|message| message["role"] != "system")
        .collect();
    let messages = json!(conversation).to_string();
    for guard in ["Retry barrier", "Recovery checkpoint", "dial-notice"] {
        assert!(!messages.contains(guard), "{guard}: {messages}");
    }
}

/// Repeated reasoning reaches the answer in one request instead of being cut off and retried.
#[test]
fn an_unguarded_local_model_may_repeat_its_reasoning() {
    let reasoning = json!({"choices":[{"delta":{"reasoning_content":"I will re-check the plan now. ".repeat(24)}}]});
    let answer = json!({"choices":[{"delta":{"content":"Done."},"finish_reason":"stop"}]});
    let server = llm::fake::serve(vec![llm::fake::Script::Sse(format!(
        "data: {reasoning}\n\ndata: {answer}\n\ndata: [DONE]\n\n"
    ))]);
    with_agent(UNGUARDED, |agent| {
        connect(agent, &server.url);
        let report = agent.turn("fix it", &mut NullUi).unwrap();
        assert_eq!(report.text, "Done.");
    });
    assert_eq!(completion_requests(&server).len(), 1);
}
