//! Training labels, harvested requests and solution validation.
use super::*;

#[test]
fn explicit_completion_records_its_actual_request_for_training() {
    let server = serve(vec![Reply::Call(
        "plan",
        json!({"action":"finish","outcome":"completed","summary":"Evidence checked."}),
    )]);
    let mut e = env(&server.url, "auto");
    e.config.training.retain_session_requests = true;
    let store = Store::open(&e.layout.state_dir, "scripted", "t", &e.config.harness).unwrap();
    let mut a = agent_with(&e, Some(&store), Arc::new(AtomicBool::new(false)));
    let report = a
        .turn("inspect evidence", &mut Recorder::default())
        .unwrap();
    let payload = store
        .trajectory_messages(report.trajectory.unwrap())
        .unwrap()
        .unwrap();
    let messages = payload["examples"][0]["messages"].as_array().unwrap();
    assert_eq!(
        json!(&messages[..messages.len() - 1]),
        server.requests.lock()[0]["messages"]
    );
    let function = &messages.last().unwrap()["tool_calls"][0]["function"];
    assert_eq!(function["name"], "plan");
    let arguments: Value = serde_json::from_str(function["arguments"].as_str().unwrap()).unwrap();
    assert_eq!(arguments["action"], "finish");
}

#[test]
fn model_selected_successful_shell_command_is_not_a_training_label() {
    let server = serve(vec![
        Reply::Call(
            "shell",
            json!({"action":"run","command":"echo cargo test; true"}),
        ),
        Reply::Text("Everything passed."),
    ]);
    let e = env(&server.url, "auto");
    let store = Store::open(&e.layout.state_dir, "scripted", "t", &e.config.harness).unwrap();
    let mut backend = make_backend(&e.config).unwrap();
    let mut a = agent(&e, &mut backend, Some(&store));
    let report = a
        .turn("Check the project.", &mut Recorder::default())
        .unwrap();
    assert!(store.verified_successes(100.0, 10).unwrap().is_empty());
    assert!(
        store
            .trajectory_messages(report.trajectory.unwrap())
            .unwrap()
            .is_some()
    );
    assert_eq!(store.live_score(a.version().id).unwrap(), (0, None));
}

#[test]
fn budget_exhaustion_never_passes_a_file_only_verifier() {
    let server = serve(vec![Reply::Call(
        "write",
        json!({"path":"out.txt","content":"correct"}),
    )]);
    let mut e = env(&server.url, "auto");
    e.config.harness.max_steps = 1;
    let version = dial::config::types::Version {
        id: 1,
        parent: None,
        kind: "initial".into(),
        harness: e.config.harness.clone(),
        adapter: None,
        status: "active".into(),
    };
    let result = dial::agent::check_case(
        &mut dial::agent::Runtime::new(),
        &e.config,
        &version,
        "Write out.txt and explain what you changed.",
        &Default::default(),
        &dial::learn::verify::Check::FileEquals {
            path: "out.txt".into(),
            content: "correct".into(),
        },
    )
    .unwrap();
    assert!(
        !result,
        "finishing the workspace mutation alone cannot excuse an unfinished run"
    );
}

#[test]
fn live_training_targets_match_actual_requests_across_turns_and_harvest_final_solution() {
    let server = serve(vec![
        Reply::Call(
            "plan",
            json!({"action":"update","op":"state_update","state":{"goal":"preserve SQLite constraints"}}),
        ),
        Reply::Call("read", json!({"path":"facts.txt"})),
        Reply::Text("first answer"),
        Reply::Text("continued answer"),
    ]);
    let mut e = env(&server.url, "auto");
    e.config.training.retain_session_requests = true;
    e.config.memory.backend = dial::config::memory_backend::MemoryBackendId::Provenance;
    e.config.training.max_seq_length = 131072;
    std::fs::write(e.project.path().join("facts.txt"), "SQLite evidence").unwrap();
    let store = Store::open(&e.layout.state_dir, "scripted", "t", &e.config.harness).unwrap();
    let mut a = agent_with(&e, Some(&store), Arc::new(AtomicBool::new(false)));
    let mut ui = Recorder::default();
    let first = a
        .turn("Read facts.txt; preserve SQLite constraints", &mut ui)
        .unwrap();
    // Simulate a note retained by another session, absent from this turn's tool results.
    dial::tools::provenance::ProvenanceMemory::open(&e.layout)
        .unwrap()
        .retain(
            dial::tools::provenance::Scope::Project,
            "SQLite uses transactions for atomic updates.",
            "test fixture",
            "other-session",
            None,
        )
        .unwrap();
    let second = a
        .turn("Continue the SQLite transactions task", &mut ui)
        .unwrap();
    let requests = server.requests.lock();
    let first_payload = store
        .trajectory_messages(first.trajectory.unwrap())
        .unwrap()
        .unwrap();
    let snapshots = first_payload["examples"].as_array().unwrap();
    assert_eq!(snapshots.len(), 3);
    for (snapshot, request) in snapshots.iter().zip(requests.iter()) {
        let messages = snapshot["messages"].as_array().unwrap();
        assert_eq!(json!(&messages[..messages.len() - 1]), request["messages"]);
        assert_eq!(snapshot["tools"], request["tools"]);
        assert!(messages.iter().all(|m| {
            m.get("dial_evidence").is_none() && m.get("dial_context_source_entry_id").is_none()
        }));
    }
    let second_payload = store
        .trajectory_messages(second.trajectory.unwrap())
        .unwrap()
        .unwrap();
    let messages = second_payload["examples"][0]["messages"]
        .as_array()
        .unwrap();
    assert_eq!(
        json!(&messages[..messages.len() - 1]),
        requests[3]["messages"]
    );
    let context = json!(&messages[..messages.len() - 1]).to_string();
    assert!(context.contains("first answer") && context.contains("preserve SQLite constraints"));
    // Recalled notes travel with the user message they were recalled for; the working state the model wrote is
    // visible in its own earlier call instead of being re-inserted before the conversation on every request.
    assert!(messages.iter().any(|m| {
        m["role"] == "user"
            && m["content"].as_str().is_some_and(|text| {
                text.contains("Relevant persistent notes")
                    && text.contains("SQLite uses transactions")
            })
    }));
    // This loopback Chat Completions route sends one initial system message (frozen guidance,
    // stable context, the tool-search addendum and the memory guidance joined), and training
    // records exactly that layout.
    let system_count = messages.iter().filter(|m| m["role"] == "system").count();
    assert_eq!(system_count, 1, "{:?}", messages[0]);
    assert_eq!(messages[0]["role"], "system");
    assert!(messages.iter().any(|m| {
        m["tool_calls"].to_string().contains("state_update")
            && m["tool_calls"]
                .to_string()
                .contains("preserve SQLite constraints")
    }));
    assert!(messages.contains(&json!({"role":"assistant","content":"first answer"})));
    assert_eq!(
        messages.last().unwrap(),
        &json!({"role":"assistant","content":"continued answer"})
    );
    drop(requests);
    // No self-label: only the externally accepted second turn is harvested.
    assert!(store.verified_successes(100.0, 10).unwrap().is_empty());
    store
        .outcome(&dial::config::types::Outcome {
            trajectory: second.trajectory.unwrap(),
            score: 100.0,
            source: "user".into(),
            reference: None,
        })
        .unwrap();
    let report = dial::learn::harvest::harvest(&e.config, &store, &Default::default()).unwrap();
    assert_eq!(report.from_successes, 1, "{report:?}");
    let records: Vec<Value> = [&e.config.training.train_data, &e.config.training.valid_data]
        .iter()
        .flat_map(|p| {
            std::fs::read_to_string(p)
                .unwrap_or_default()
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect::<Vec<_>>()
        })
        .collect();
    assert_eq!(records.len(), 1);
    assert_eq!(
        records[0]["messages"].as_array().unwrap().last().unwrap()["content"],
        "continued answer"
    );
    assert!(
        records[0]["messages"]
            .to_string()
            .contains("SQLite evidence")
    );
}

#[test]
fn independent_training_failure_gets_one_repair_and_only_success_is_harvestable() {
    if skip_without_sandbox() {
        return;
    }
    let server = serve(vec![Reply::Text("wrong"), Reply::Text("42")]);
    let state = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let mut config = Config::default();
    config.endpoint = Some(dial::config::types::EndpointConfig {
        headers: None,
        base_url: server.url.clone(),
        api_key_env: None,
        allow_insecure: false,
        protocol: None,
        account_id: None,
    });
    config.model = "test-model".into();
    config.state_dir = state.path().into();
    config.project_root = project.path().into();
    let store = Store::open(state.path(), &config.model, "test", &config.harness).unwrap();
    let task = dial::learn::curriculum::Task {
        family: "repair-test",
        prompt: "Return 42".into(),
        files: Default::default(),
        check: dial::learn::verify::Check::AnswerExact {
            expected: "42".into(),
        },
    };
    let passed = dial::agent::selfplay_run(
        &mut dial::agent::Runtime::new(),
        &config,
        &store,
        &store.active().unwrap(),
        &task,
    )
    .unwrap();
    assert!(passed);
    let requests = server.requests.lock();
    assert_eq!(requests.len(), 2);
    assert!(requests[1]["messages"].as_array().unwrap().iter().any(|m| {
        m["content"]
            .as_str()
            .is_some_and(|s| s.contains("independent training-task verifier rejected"))
    }));
    let successes = store.verified_successes(100.0, 10).unwrap();
    assert_eq!(successes.len(), 1);
}

#[test]
fn isolated_search_applies_smallest_verified_patch_without_touching_other_files() {
    if skip_without_sandbox() {
        return;
    }
    let main_step = AtomicUsize::new(0);
    let server = serve_fn(
        Arc::new(move |request| {
            let main = offers_action(request, "agent", "solve")
                || request["messages"].as_array().is_some_and(|ms| {
                    ms.iter().any(|m| {
                        m["role"] == "user"
                            && m["content"].as_str().is_some_and(|s| {
                                s.contains("Fix the value using verified candidates")
                            })
                    })
                });
            if main {
                // Only call the sensitive operation after an explicit load has updated the offer.
                return match main_step.fetch_add(1, Ordering::SeqCst) {
                    0 => Reply::Call("tools", json!({"action":"load","names":["agent.solve"]})),
                    1 => Reply::Call(
                        "agent",
                        json!({
                            "action":"solve","goal":"Make value.txt begin with fixed", "allowed_paths":["value.txt"],
                            "candidates":["minimal fix", "include extra explanatory content"],
                            "checks":[{"command":"test \"$(head -n 1 value.txt)\" = fixed","timeout_secs":5}]
                        }),
                    ),
                    _ => {
                        Reply::Text("Both candidates were checked; the smaller patch was applied.")
                    }
                };
            }
            let messages = request["messages"].as_array().unwrap();
            let results = messages.iter().filter(|m| m["role"] == "tool").count();
            // Overwriting an existing file requires a prior read of it (read witness).
            if results == 0 {
                return Reply::Call("read", json!({"path":"value.txt"}));
            }
            if results > 1 {
                return Reply::Text("Patch implemented.");
            }
            let extra = messages.iter().any(|m| {
                m["content"]
                    .as_str()
                    .is_some_and(|s| s.contains("include extra explanatory content"))
            });
            Reply::Call(
                "write",
                json!({"path":"value.txt","content":if extra {"fixed\nextra\n"} else {"fixed\n"}}),
            )
        }),
        None,
        None,
    );
    let mut e = env(&server.url, "auto");
    e.config.solve.enabled = true;
    std::fs::write(e.project.path().join("value.txt"), "broken\n").unwrap();
    std::fs::write(e.project.path().join("unrelated.txt"), "dirty user work\n").unwrap();
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let report = a
        .turn(
            "Fix the value using verified candidates",
            &mut Recorder::default(),
        )
        .unwrap();
    assert_eq!(report.outcome, TurnOutcome::Completed);
    assert_eq!(
        std::fs::read_to_string(e.project.path().join("value.txt")).unwrap(),
        "fixed\n"
    );
    assert_eq!(
        std::fs::read_to_string(e.project.path().join("unrelated.txt")).unwrap(),
        "dirty user work\n"
    );
    let requests = server.requests.lock();
    assert!(offers_action(&requests[1], "agent", "solve"));
    let last = requests.last().unwrap()["messages"].to_string();
    assert!(last.contains("\\\"winner\\\":1"), "{last}");
}

#[test]
fn escalation_rejects_nonlocal_route_before_disclosing_evidence() {
    let call = || {
        Reply::Call(
            "agent",
            json!({"action":"consult","goal":"Fix behavior","question":"Which invariant is missing?",
            "evidence":["PRIVATE_PROJECT_EVIDENCE"],"rejected_hypotheses":["syntax alone"]}),
        )
    };
    // Explicit loading can advertise the operation but cannot grant remote disclosure.
    let server = serve(vec![
        Reply::Call("tools", json!({"action":"load","names":["agent.consult"]})),
        call(),
        Reply::Text("Remote escalation requires operator opt-in."),
    ]);
    let mut e = env(&server.url, "auto");
    e.config.escalation.enabled = true;
    e.config.model_roles.insert(
        "coach".into(),
        dial::llm::model_config::ModelSelection {
            provider: "endpoint".into(),
            model: "stronger".into(),
            base_url: Some("https://must-not-contact.invalid/v1".into()),
            ..Default::default()
        },
    );
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    a.turn("Ask a narrow question", &mut Recorder::default())
        .unwrap();
    let requests = server.requests.lock();
    assert_eq!(requests.len(), 3);
    assert!(offers_action(&requests[1], "agent", "consult"));
    let tools: Vec<String> = a
        .session()
        .messages()
        .iter()
        .filter(|m| m["role"] == "tool")
        .map(|m| m["content"].to_string())
        .collect();
    assert!(
        tools.iter().any(|s| s.contains("allow_remote")),
        "{tools:?}"
    );
}
