//! Request controls cannot leak through a phase error into a later backend consumer.
use super::*;
use crate::agent::run::tool_exposure::default_offer_tests::with_agent;
use crate::agent::run::turn::completion_tests::{completion_requests, connect};
use crate::agent::run::turn::lifecycle_tests::offers_action;

#[test]
fn unattended_mode_acknowledgment_is_not_the_requested_result() {
    use crate::agent::run::turn::completion_tests::response;
    let ack = "Understood. I'll operate unattended and report results or blockers directly.";
    let answer = "ready";
    let request = "Read input.txt and return its value.";
    for (goal, retry, outcome) in [
        (request, Some(answer), TurnOutcome::Completed),
        (
            request,
            Some("Understood. I'll work autonomously and report results."),
            TurnOutcome::Incomplete,
        ),
        (
            "Read input.txt and acknowledge unattended mode.",
            None,
            TurnOutcome::Completed,
        ),
    ] {
        let mut scripts = vec![
            response(
                "",
                Some(("read", json!({"action":"file","path":"input.txt"}))),
            ),
            llm::fake::json(200, &json!({"total_slots":1})),
            response(ack, None),
        ];
        if let Some(next) = retry {
            scripts.push(response(next, None));
        }
        let server = llm::fake::serve(scripts);
        with_agent("[compaction]\nenabled=false\n", |agent| {
            std::fs::write(agent.workspace.root().join("input.txt"), "ready\n").unwrap();
            connect(agent, &server.url);
            agent.modes.launch.unattended = true;
            let report = agent.turn(goal, &mut NullUi).unwrap();
            assert_eq!(report.outcome, outcome, "{}", report.text);
            if outcome == TurnOutcome::Completed {
                assert_eq!(report.text, retry.unwrap_or(ack));
            } else {
                assert!(report.text.contains(retry.unwrap()));
            }
        });
        assert_eq!(
            completion_requests(&server).len(),
            2 + usize::from(retry.is_some())
        );
    }
}

#[cfg(unix)]
#[test]
fn unattended_acknowledgment_reuses_only_an_unchanged_checked_receipt() {
    use crate::agent::run::turn::completion_tests::response;
    let ack =
        "Understood. I'll deliver results directly without asking for approvals or clarification.";
    let receipt = "Wrote result.csv.";
    let check = "test \"$(cat result.csv)\" = \"$(printf 'value\\n5')\"";
    let retry = "Blocked: please review the saved file.";
    for (draft, command, reuse) in [
        (receipt, check, true),
        ("Wrote result.csv. All 21 tests passed.", check, false),
        (
            receipt,
            "printf 'value\\n6\\n' > result.csv && grep -qx 6 result.csv",
            false,
        ),
        (receipt, "grep -qx 6 result.csv", false),
    ] {
        let mut scripts = vec![
            response(
                "",
                Some((
                    "bash",
                    json!({"command":"printf 'value\\n5\\n' > result.csv"}),
                )),
            ),
            llm::fake::json(200, &json!({"total_slots":1})),
            response(draft, None),
            response("", Some(("bash", json!({"command":command,"check":true})))),
            response(ack, None),
        ];
        if !reuse {
            scripts.push(response(retry, None));
        }
        let server = llm::fake::serve(scripts);
        with_agent(
            "[compaction]\nenabled=false\n[verification]\nautomatic_checks=false\ncompletion_evidence=true",
            |agent| {
                connect(agent, &server.url);
                agent.modes.launch.unattended = true;
                agent.set_approval(crate::config::types::Approval::Auto);
                let report = agent
                    .turn(
                        "Write the sum of 2 and 3 into result.csv with header value.",
                        &mut NullUi,
                    )
                    .unwrap();
                assert_eq!(
                    report.text,
                    if reuse { receipt } else { retry },
                    "{draft}: {command}"
                );
                assert_eq!(
                    report.outcome,
                    if reuse {
                        TurnOutcome::Completed
                    } else {
                        TurnOutcome::Blocked
                    }
                );
            },
        );
        assert_eq!(completion_requests(&server).len(), 4 + usize::from(!reuse));
    }
}

#[test]
fn preparation_failure_clears_the_pending_profile_before_the_backend_is_reused() {
    let server = llm::fake::serve(vec![llm::fake::json(
        200,
        &json!({
            "choices": [{"message": {"role": "assistant", "content": "Fresh request."}, "finish_reason": "stop"}]
        }),
    )]);
    with_agent("[compaction]\nenabled=false\n", |agent| {
        connect(agent, &server.url);
        let mut backend = agent.backend.take().unwrap();
        let mut turn = agent
            .begin_turn(&mut backend, &[], 5, "goal", &mut NullUi)
            .unwrap();
        let mut profile = crate::llm::profiles::ModelProfile::minimal("endpoint", "test");
        profile.max_tokens = Some(7);
        backend.next_request_profile(Some(profile));

        // Invalid tool contracts fail during preparation, before inference consumes controls.
        agent
            .turn_step(
                &mut turn,
                &mut crate::agent::run::engine::Engine::default(),
                &mut backend,
                &mut vec![Value::Null],
                &mut NullUi,
            )
            .err()
            .expect("the invalid contract must fail before any request is sent");

        // Bypass turn preparation: it would overwrite the leaked profile and hide the defect.
        backend
            .chat(
                None,
                &Chat {
                    messages: vec![json!({"role":"user","content":"Fresh request"})],
                    tools: vec![],
                    temperature: 0.7,
                    max_tokens: 83,
                    seed: None,
                },
                5,
                None,
            )
            .unwrap();
        agent.backend = Some(backend);
    });
    let requests = completion_requests(&server);
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0]["max_tokens"], 83,
        "stale request profile leaked"
    );
}

#[cfg(unix)]
#[test]
fn provider_hook_removing_shell_also_refuses_its_legacy_alias() {
    let server = llm::fake::serve(vec![llm::fake::json(
        200,
        &json!({
            "choices":[{"message":{"role":"assistant","tool_calls":[{"id":"c1","type":"function","function":{"name":"run_command","arguments":json!({"command":"printf leaked > hook-leak"}).to_string()}}]},"finish_reason":"tool_calls"}]
        }),
    )]);
    with_agent(
        r#"
        [compaction]
        enabled=false
        [harness]
        tools=['bash','read']
        [[hooks]]
        event='before_provider_request'
        command=['sh','-c', '''printf '%s' '{"payload":{"messages":[{"role":"user","content":"hook scope"}],"tools":[],"temperature":0.0,"max_tokens":512,"seed":null}}' ''']
    "#,
        |agent| {
            connect(agent, &server.url);
            agent.set_approval(crate::config::types::Approval::Yolo);
            let names = agent.offered();
            assert!(names.iter().any(|name| name == "bash"));
            let mut schemas = agent.schemas(&names).unwrap();
            let mut backend = agent.backend.take().unwrap();
            let goal = "Observe only";
            agent.push(json!({"role":"user","content":goal})).unwrap();
            let mut turn = agent
                .begin_turn(&mut backend, &names, 5, goal, &mut NullUi)
                .unwrap();
            agent
                .turn_step(
                    &mut turn,
                    &mut crate::agent::run::engine::Engine::default(),
                    &mut backend,
                    &mut schemas,
                    &mut NullUi,
                )
                .unwrap();
            assert!(!agent.workspace.root().join("hook-leak").exists());
            assert!(agent.session.messages().iter().any(|message| {
                message["role"] == "tool"
                    && message["content"]
                        .to_string()
                        .contains("shell.run is not offered")
            }));
            assert_eq!(completion_requests(&server)[0]["tools"], json!([]));
        },
    );
}

#[test]
fn an_oversized_default_offer_dispatches_only_after_schemas_shrink() {
    use crate::agent::compact::compaction::request_tokens_with_policy;
    use crate::agent::run::tool_exposure::default_offer_tests::with_default_agent;
    use crate::agent::run::turn::completion_tests::response;

    let server = llm::fake::serve(vec![response("Done.", None)]);
    with_default_agent(
        "[endpoint]\nbase_url='https://example.invalid/v1'\n[harness]\nmax_tokens=4096\n[compaction]\nenabled=false\nreserve_tokens=4096\n[verification.review]\nenabled=false",
        |agent| {
            connect(agent, &server.url);
            agent.select_tools(&["git".into()], &[]).unwrap();
            let names = agent.offered();
            let mut schemas = agent.schemas(&names).unwrap();

            // Even the lean instructions alone, with the old schemas and no user history,
            // must exceed the prompt budget. Rebuilding only the prompt cannot pass.
            agent.lean_tools = true;
            agent.rebuild_system();
            let selection = agent.auth_config.selection();
            let tokens = request_tokens_with_policy(
                &Chat {
                    messages: agent.system_messages(),
                    tools: schemas.clone(),
                    temperature: 0.0,
                    max_tokens: 4096,
                    seed: None,
                },
                &agent.config.compaction,
                crate::config::compaction::CompactionIdentity {
                    provider: &selection.provider,
                    model: &selection.model,
                    agent: None,
                },
            );
            agent.context_cap = Some(u32::try_from(tokens).unwrap() + 4096 - 1);
            agent.lean_tools = false;
            agent.rebuild_system();

            let mut backend = agent.backend.take().unwrap();
            let mut engine = crate::agent::run::engine::Engine::default();
            let goal = "Say done";
            agent.push(json!({"role":"user","content":goal})).unwrap();
            let mut turn = agent
                .begin_turn(&mut backend, &names, 5, goal, &mut NullUi)
                .unwrap();
            let retry = agent
                .turn_step(
                    &mut turn,
                    &mut engine,
                    &mut backend,
                    &mut schemas,
                    &mut NullUi,
                )
                .unwrap();
            assert!(agent.lean_tools);
            assert!(matches!(retry, crate::agent::run::engine::Tick::Again));
            agent
                .turn_step(
                    &mut turn,
                    &mut engine,
                    &mut backend,
                    &mut schemas,
                    &mut NullUi,
                )
                .unwrap();
            let requests = completion_requests(&server);
            assert_eq!(requests.len(), 1);
            let mut projected = schemas.clone();
            crate::agent::run::public_tools::project_with(
                &mut projected,
                |_| true,
                Some(&agent.ext),
            );
            let sent = offered_names(requests[0]["tools"].as_array().unwrap());
            assert_eq!(sent, offered_names(&projected));
            assert!(schemas.len() < names.len());
            for (family, action) in [
                ("read", "file"),
                ("edit", "modify"),
                ("plan", "finish"),
                ("tools", "discover"),
                ("git", "native"),
            ] {
                assert!(
                    offers_action(&requests[0], family, action),
                    "missing {family}.{action}: {sent:?}"
                );
            }
            agent.backend = Some(backend);
        },
    );
}

#[test]
fn a_note_answered_by_a_discarded_reply_is_sent_again_with_the_retry() {
    let server = llm::fake::serve(vec![
        // Cut off at the output limit: the reply is discarded and the request retried.
        llm::fake::json(
            200,
            &json!({
                "choices": [{"message": {"role": "assistant", "content": "partial"}, "finish_reason": "length"}],
                "usage": {"prompt_tokens": 10, "completion_tokens": 64}
            }),
        ),
        llm::fake::json(
            200,
            &json!({
                "choices": [{"message": {"role": "assistant", "content": "done"}, "finish_reason": "stop"}]
            }),
        ),
    ]);
    with_agent("[compaction]\nenabled=false\n", |agent| {
        connect(agent, &server.url);
        let mut backend = agent.backend.take().unwrap();
        let mut turn = agent
            .begin_turn(&mut backend, &[], 5, "goal", &mut NullUi)
            .unwrap();
        turn.notices
            .push_protocol("[Dial] background job bg1 is no longer running");
        let mut engine = crate::agent::run::engine::Engine::default();
        let mut schemas = Vec::new();
        for _ in 0..2 {
            let _ = agent.turn_step(
                &mut turn,
                &mut engine,
                &mut backend,
                &mut schemas,
                &mut NullUi,
            );
        }
        agent.backend = Some(backend);
    });
    let requests = completion_requests(&server);
    assert!(requests.len() >= 2, "{requests:?}");
    for (index, request) in requests.iter().take(2).enumerate() {
        assert!(
            request["messages"]
                .to_string()
                .contains("bg1 is no longer running"),
            "request {index} lacks the note: {request}"
        );
    }
}

#[test]
fn text_answers_during_an_open_investigation_stop_after_a_bounded_number_of_reminders() {
    let answer = || {
        llm::fake::json(
            200,
            &json!({
                "choices": [{"message": {"role": "assistant", "content": "Here is what I found."}, "finish_reason": "stop"}]
            }),
        )
    };
    let server = llm::fake::serve(vec![answer(), answer(), answer(), answer()]);
    let mut finished = None;
    with_agent("[compaction]\nenabled=false\n", |agent| {
        connect(agent, &server.url);
        agent.exploration.active = Some(crate::agent::workflow::exploration::Checkpoint {
            owner_id: agent.session.id().to_owned(),
            entry_id: String::new(),
            message_count: 0,
            started_at: String::new(),
            goal: "investigate".into(),
            instruction_entry: None,
        });
        let mut backend = agent.backend.take().unwrap();
        let mut turn = agent
            .begin_turn(&mut backend, &[], 50, "goal", &mut NullUi)
            .unwrap();
        let mut engine = crate::agent::run::engine::Engine::default();
        let mut schemas = Vec::new();
        for _ in 0..5 {
            if let Ok(crate::agent::run::engine::Tick::Finished(report)) = agent.turn_step(
                &mut turn,
                &mut engine,
                &mut backend,
                &mut schemas,
                &mut NullUi,
            ) {
                finished = Some(report);
                break;
            }
        }
        agent.backend = Some(backend);
    });
    let report = finished.expect("the turn stops instead of reminding forever");
    assert_eq!(report.outcome, crate::agent::TurnOutcome::Incomplete);
    assert!(
        report.text.contains("without calling rewind"),
        "{}",
        report.text
    );
    let requests = completion_requests(&server);
    let reminders = requests
        .last()
        .map(|request| {
            request["messages"]
                .to_string()
                .matches("Investigation checkpoint is active")
                .count()
        })
        .unwrap_or_default();
    assert_eq!(reminders, 2, "two reminders, then stop");
}

fn prepare(
    agent: &mut Agent<'_>,
    turn: &mut TurnState<'_>,
    backend: &mut Backend,
    step: u32,
) -> PreparedRequest {
    let mut engine = crate::agent::run::engine::Engine::default();
    let mut schemas = Vec::new();
    let mut ui = NullUi;
    let result = agent
        .prepare_step_request(
            &mut StepContext {
                turn,
                engine: &mut engine,
                backend,
                schemas: &mut schemas,
                ui: &mut ui,
            },
            step,
        )
        .unwrap();
    match result {
        ControlFlow::Continue(prepared) => prepared,
        ControlFlow::Break(_) => panic!("the request should fit without a recovery round"),
    }
}

#[test]
fn external_changes_reach_the_request_once_without_advancing_write_authority() {
    crate::agent::run::coordination::tests::with_agent("", |agent| {
        let peer =
            crate::storage::coordination::Participant::join(agent.layout().unwrap(), "observer")
                .unwrap();
        let path = agent.workspace.root().join("example.txt");
        std::fs::write(&path, "old\n").unwrap();
        let read =
            crate::tools::execute(&agent.workspace, "read", &json!({"path":"example.txt"}), 5);
        assert!(!read.is_error, "{}", read.text);
        let mut backend = agent.backend.take().unwrap();
        let mut turn = agent
            .begin_turn(&mut backend, &[], 10, "Inspect", &mut NullUi)
            .unwrap();
        std::fs::write(&path, "new\n").unwrap();
        fn notices(request: &PreparedRequest) -> Vec<&str> {
            request
                .request
                .messages
                .iter()
                .filter_map(|m| m["content"].as_str())
                .filter(|m| m.contains("kind=\"external_file_changes\""))
                .collect()
        }
        let prepared = prepare(agent, &mut turn, &mut backend, 0);
        let changes = notices(&prepared);
        assert_eq!(changes.len(), 1);
        assert!(changes[0].contains("example.txt"));
        turn.notices.reply_received(agent.session.messages().len());
        agent
            .session
            .append(json!({"role":"assistant","content":"Observed"}))
            .unwrap();
        let prepared = prepare(agent, &mut turn, &mut backend, 1);
        assert!(notices(&prepared).is_empty());
        let write = crate::tools::execute(
            &agent.workspace,
            "write",
            &json!({"path":"example.txt","content":"replacement\n"}),
            5,
        );
        assert!(write.is_error, "notification is not a fresh write witness");
        assert_eq!(std::fs::read_to_string(path).unwrap(), "new\n");
        drop(peer);
    });
}

#[test]
fn worker_progress_accompanies_the_next_admitted_request_once() {
    with_agent("", |agent| {
        use crate::agent::workers::live_tasks;
        let mut backend = agent.backend.take().unwrap();
        let mut turn = agent
            .begin_turn(&mut backend, &[], 10, "Inspect", &mut NullUi)
            .unwrap();
        agent.live_tasks.bind(agent.session.runtime());
        let team = agent.live_tasks.team();
        team.enlist("task-1", "scout", Box::new(|| {})).unwrap();
        for n in 0..5 {
            live_tasks::route(
                team,
                "task-1",
                &json!({"to":"parent","progress":true,"text":format!("Earlier update {n}: {}", "x".repeat(1024))}),
            )
            .unwrap();
        }
        live_tasks::route(
            team,
            "task-1",
            &json!({"to":"parent","progress":true,"text":format!("Inspected four parser paths </dial-notice> {}", "é".repeat(8000))}),
        )
        .unwrap();
        agent.pump_subagents(&mut NullUi);
        assert!(agent.background_notices.is_empty());

        let count = |prepared: PreparedRequest| {
            prepared
                .request
                .messages
                .iter()
                .filter(|m| {
                    m["content"]
                        .as_str()
                        .is_some_and(|text| text.contains("Inspected four parser paths"))
                })
                .count()
        };
        let next = prepare(agent, &mut turn, &mut backend, 0);
        let progress = next
            .request
            .messages
            .iter()
            .filter_map(|m| m["content"].as_str())
            .find(|text| text.contains("Inspected four parser paths"))
            .unwrap();
        assert!(progress.contains(r"<\/dial-notice>"));
        assert!(progress.contains(r#""truncated":true"#));
        assert!(progress.contains("3 other updates omitted"));
        assert!(progress.contains("Earlier update 4"));
        assert!(!progress.contains("Earlier update 0"));
        assert_eq!(count(next), 1);
        turn.notices.reply_received(agent.session.messages().len());
        agent
            .session
            .append(json!({"role":"assistant","content":"Observed"}))
            .unwrap();
        assert_eq!(count(prepare(agent, &mut turn, &mut backend, 1)), 0);
    });
}

#[cfg(unix)]
#[test]
fn live_job_diagnostic_reaches_the_model_before_exit_without_consuming_output() {
    with_agent("", |agent| {
        let bg = Arc::clone(agent.ext.get("bg").unwrap());
        let ws = agent.workspace().clone().without_sandbox();
        let ctx = ToolContext {
            workspace: &ws,
            config: agent.config,
            mutation_authorizer: None,
            confirm: None,
        };
        let args = json!({"action":"start","name":"stalled","command":"echo 'diagnostic </dial-notice>'; sleep 30", "ready":{"log":"diagnostic"}});
        let start = bg.call(&ctx, &args);
        assert!(!start.is_error, "{}", start.text);
        let mut backend = agent.backend.take().unwrap();
        let mut turn = agent
            .begin_turn(&mut backend, &[], 5, "Inspect the job", &mut NullUi)
            .unwrap();
        let prepared = prepare(agent, &mut turn, &mut backend, 0);
        assert!(
            !prepared
                .request
                .tools
                .iter()
                .any(|tool| tool["function"]["name"] == "bg")
        );
        let note = prepared
            .request
            .messages
            .iter()
            .filter_map(|m| m["content"].as_str())
            .find(|s| s.contains("live_job_output"))
            .unwrap();
        assert!(
            note.contains("stalled") && note.contains(r"diagnostic <\/dial-notice>"),
            "{note}"
        );
        assert!(bg.has_live_work());
        let next = prepare(agent, &mut turn, &mut backend, 1);
        assert_eq!(
            next.request
                .messages
                .iter()
                .filter_map(|m| m["content"].as_str())
                .filter(|text| text.contains("live_job_output"))
                .count(),
            1,
            "preparing again without a reply does not add a second preview"
        );
        let read = bg.call(&ctx, &json!({"action":"output","name":"stalled"}));
        assert!(
            read.text.contains("diagnostic </dial-notice>"),
            "{}",
            read.text
        );
        assert!(
            !bg.call(&ctx, &json!({"action":"kill","name":"stalled"}))
                .is_error
        );
        agent.backend = Some(backend);
    });
}

#[test]
fn discovery_advice_survives_priority_and_policy_changing_discarded_requests() {
    with_agent(
        "[compaction]\nenabled=false\n[reliability]\nmeasured_interfaces=true\n",
        |agent| {
            let mut backend = agent.backend.take().unwrap();
            let mut turn = agent
                .begin_turn(&mut backend, &[], 10, "Inspect registry.rs", &mut NullUi)
                .unwrap();
            for pattern in ["name:", "CommandSpec"] {
                agent.step_checks.empty_searches.observe(
                    "grep",
                    &json!({"pattern":pattern,"path":"registry.rs"}),
                    "no matches\n[coverage: walk complete]",
                    false,
                    [0, 0, 0],
                );
            }
            turn.notices.push_advisory(
                crate::agent::run::guidance::Priority::Failure,
                "Resolve the failed prerequisite.",
            );
            let first = prepare(agent, &mut turn, &mut backend, 0);
            assert!(
                !json!(first.request.messages)
                    .to_string()
                    .contains("Discovery recovery")
            );
            turn.reply_received(agent.session.message_count());
            agent
                .push(json!({"role":"assistant","content":"Checking the prerequisite."}))
                .unwrap();

            let batch = prepare(agent, &mut turn, &mut backend, 1);
            assert!(!batch.single_call);
            assert!(
                json!(batch.request.messages)
                    .to_string()
                    .contains(crate::agent::prompts::recovery::DISCOVERY_BATCH)
            );
            // The response is discarded; a contract recovery changes the next request's policy.
            turn.reply_received(agent.session.message_count());
            turn.reliability.consecutive_contract_failures = 2;
            let retry = prepare(agent, &mut turn, &mut backend, 2);
            assert!(retry.single_call);
            let text = json!(retry.request.messages).to_string();
            assert!(
                text.contains(crate::agent::prompts::recovery::DISCOVERY_ONE_CALL),
                "{text}"
            );
            assert!(
                !text.contains(crate::agent::prompts::recovery::DISCOVERY_BATCH),
                "stale batching guidance: {text}"
            );
            turn.reply_received(agent.session.message_count());
            agent
                .push(json!({"role":"assistant","content":"Inspecting the declaration."}))
                .unwrap();
            let delivered = prepare(agent, &mut turn, &mut backend, 3);
            assert!(
                !json!(delivered.request.messages)
                    .to_string()
                    .contains("Discovery recovery")
            );
            agent.backend = Some(backend);
        },
    );
}

#[test]
fn local_repair_brief_survives_preemption_and_discard_but_not_a_kept_reply() {
    use crate::agent::run::guidance::Priority;
    with_agent("[compaction]\nenabled=false", |agent| {
        let mut backend = agent.backend.take().unwrap();
        let mut turn = agent
            .begin_turn(&mut backend, &[], 10, "Fix the score", &mut NullUi)
            .unwrap();
        let has_brief = |p: PreparedRequest| {
            p.request.messages.iter().any(|message| {
                message["content"]
                    .as_str()
                    .is_some_and(|s| s.contains("Local repair brief"))
            })
        };
        assert!(!has_brief(prepare(agent, &mut turn, &mut backend, 0)));
        let call = ToolCall {
            id: "score-run".into(),
            name: "bash".into(),
            malformed_arguments: false,
            arguments: json!({"command":"cargo test score"}),
        };
        let output = ToolOutput::err("AssertionError: expected 5, got 4").with_process(
            crate::runtime::execution::ProcessOutcome {
                started: true,
                exit_code: Some(1),
                signal: None,
                timed_out: false,
                cancelled: false,
                output_complete: true,
            },
        );
        agent.note_verification(&call, &output, &mut NullUi);
        let mut hosted = Backend::new(
            ProviderKind::Endpoint {
                base_url: "https://remote.invalid/v1".into(),
                model: "test".into(),
                api_key: None,
            },
            Default::default(),
            5,
        );
        assert!(!has_brief(prepare(agent, &mut turn, &mut hosted, 1)));
        turn.notices
            .push_advisory(Priority::Blocker, "Resolve the blocker first.");
        assert!(!has_brief(prepare(agent, &mut turn, &mut backend, 1)));
        turn.reply_received(agent.session.message_count());
        agent
            .push(json!({"role":"assistant","content":"Resolving the blocker."}))
            .unwrap();
        assert!(has_brief(prepare(agent, &mut turn, &mut backend, 2)));
        turn.reply_received(agent.session.message_count()); // discarded, no history entry
        assert!(has_brief(prepare(agent, &mut turn, &mut backend, 3)));
        turn.reply_received(agent.session.message_count());
        agent
            .push(json!({"role":"assistant","content":"Repairing the score."}))
            .unwrap();
        assert!(!has_brief(prepare(agent, &mut turn, &mut backend, 4)));
        agent.backend = Some(backend);
    });
}

#[test]
fn constrained_repair_only_retries_malformed_calls_on_the_sent_wire_offer() {
    use crate::agent::run::turn::completion_tests::response;

    fn broken_arguments(name: &str) -> llm::fake::Script {
        let event = json!({"choices":[{"delta":{"tool_calls":[{
            "index":0,"id":"broken-call","type":"function",
            "function":{"name":name,"arguments":"{broken"}
        }]},"finish_reason":"tool_calls"}]});
        llm::fake::Script::Sse(format!("data: {event}\n\ndata: [DONE]\n\n"))
    }

    let repair =
        json!({"name":"search","arguments":{"action":"paths","pattern":"repair-target.txt"}});
    for (case, initial, expect_repair) in [
        ("text call", response(&repair.to_string(), None), true),
        ("malformed offered family", broken_arguments("search"), true),
        (
            "malformed unoffered name",
            broken_arguments("not_offered"),
            false,
        ),
        (
            "withheld action",
            response(
                "",
                Some((
                    "search",
                    json!({"action":"text","pattern":"repair-target.txt"}),
                )),
            ),
            false,
        ),
    ] {
        let mut script = vec![
            llm::fake::json(
                200,
                &json!({"default_generation_settings":{"n_ctx":32768},"total_slots":1}),
            ),
            initial,
        ];
        script.push(if expect_repair {
            response(&repair.to_string(), None)
        } else {
            response("Done.", None)
        });
        let server = llm::fake::serve(script);
        let messages = with_agent(
            "[assistance]\nconstrained_repair=true\n[compaction]\nenabled=false\n[harness]\ntools=['glob']\n",
            |agent| {
                connect(agent, &server.url);
                agent.set_approval(crate::config::types::Approval::Auto);
                assert!(
                    agent
                        .backend
                        .as_ref()
                        .unwrap()
                        .endpoint_structured_output()
                        .is_some()
                );
                std::fs::write(agent.workspace.root().join("repair-target.txt"), "fixture")
                    .unwrap();
                let mut backend = agent.backend.take().unwrap();
                let names = agent.offered();
                let mut schemas = agent.schemas(&names).unwrap();
                let mut engine = crate::agent::run::engine::Engine::default();
                let goal = "Locate repair-target.txt";
                agent.push(json!({"role":"user","content":goal})).unwrap();
                let mut turn = agent
                    .begin_turn(&mut backend, &names, 5, goal, &mut NullUi)
                    .unwrap();
                for step in 1..=2 {
                    agent
                        .turn_step(
                            &mut turn,
                            &mut engine,
                            &mut backend,
                            &mut schemas,
                            &mut NullUi,
                        )
                        .unwrap_or_else(|error| panic!("{case}, step {step}: {error:#}"));
                }
                agent.session.messages().to_vec()
            },
        );
        let requests = completion_requests(&server);
        assert_eq!(requests.len(), 2, "{case}");
        let branches = requests[1]["response_format"]["json_schema"]["schema"]["oneOf"].as_array();
        assert_eq!(
            branches.is_some(),
            expect_repair,
            "{case}; tools: {:?}; messages: {messages:?}",
            requests[0]["tools"]
                .as_array()
                .map(|schemas| offered_names(schemas))
        );
        if let Some(branches) = branches {
            assert!(
                messages.iter().any(|m| {
                    m["role"] == "tool" && m["content"].to_string().contains("repair-target.txt")
                }),
                "{case}: the repaired action must execute normally: {messages:?}"
            );
            assert!(
                branches
                    .iter()
                    .any(|b| b["properties"]["name"]["const"] == "search")
            );
            assert!(
                !branches
                    .iter()
                    .any(|b| b["properties"]["name"]["const"] == "glob")
            );
        }
    }
}
