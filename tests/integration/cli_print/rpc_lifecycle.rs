//! Protocol lifecycle regressions use the existing local provider fixture, never real accounts.
use super::*;

/// Upper bound for a spawned RPC process to start or settle. A passing run returns as soon as the
/// child settles; the bound only has to outlast process startup in a loaded parallel suite.
const SETTLE: Duration = Duration::from_secs(30);

fn start(env: &Env, server: &Server, args: &[&str]) -> std::process::Child {
    Command::new(env!("CARGO_BIN_EXE_dial"))
        .args(args)
        .args([
            "--endpoint",
            &server.url,
            "--model",
            "scripted",
            "--sandbox",
            "off",
        ])
        .env("DIAL_HOME", env.home.path())
        .current_dir(env.project.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

fn finish(mut child: std::process::Child) -> Output {
    if !dial::platform::process::wait_exited(&child, SETTLE).unwrap() {
        let _ = child.kill();
        let output = child.wait_with_output().unwrap();
        panic!(
            "RPC did not settle after EOF: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    child.wait_with_output().unwrap()
}

#[test]
fn private_stdio_rejects_retired_broker_requests_without_taking_the_busy_slot() {
    let env = Env::new();
    let server = Server::new(vec![]);
    let mut rpc = RpcChild::start_transport(&env, &server, "rpc");
    let ready = rpc.next();
    assert_eq!(ready["event"], "ready");
    let methods = ready["methods"].as_array().unwrap();
    assert!(methods.contains(&json!("state")));
    rpc.send(1, "hello", json!({"protocol_version":2}));
    rpc.result(1);
    let retired = [
        "abort_request",
        "steer_request",
        "worker_request",
        "activate_import",
        "shared_mcp_toggle",
        "shared_model_collections",
        "edit_project_model",
        "record_outcome",
        "session_research",
        "experiment_action",
        "learning_action",
        "direct_image",
        "tan",
    ];
    for (id, method) in (2..).zip(retired) {
        assert!(!methods.contains(&json!(method)));
        rpc.send(id, method, json!({}));
    }
    let state_id = retired.len() as u64 + 2;
    rpc.send(state_id, "state", json!({}));
    for id in 2..state_id {
        let reply = error_response(&rpc, id);
        assert_eq!(reply["error"]["code"], "unknown_method", "{reply}");
    }
    let state = rpc.result(state_id);
    assert_eq!(state["busy"], false);
    assert_eq!(state["session_id"], ready["session_id"]);
    rpc.send(state_id + 1, "shutdown", json!({}));
    assert_eq!(rpc.result(state_id + 1)["closing"], true);
    assert!(server.requests.lock().is_empty());
}

#[test]
fn private_stdio_lists_configured_mcp_servers_without_exposing_definitions() {
    let env = Env::new();
    let server = Server::new(vec![]);
    std::fs::write(
        env.home.path().join("config.toml"),
        "[mcp.fixture]\nenabled = false\nurl = 'https://example.invalid/not-for-the-client'\n",
    )
    .unwrap();
    let mut rpc = RpcChild::start_transport(&env, &server, "rpc");
    let ready = rpc.next();
    assert!(
        ready["methods"]
            .as_array()
            .unwrap()
            .contains(&json!("list_mcp_servers"))
    );
    rpc.send(1, "hello", json!({"protocol_version":2}));
    rpc.result(1);
    rpc.send(2, "list_mcp_servers", json!({"name":"fixture"}));
    let inventory = rpc.result(2);
    assert_eq!(inventory["servers"].as_array().unwrap().len(), 1);
    assert_eq!(inventory["servers"][0]["name"], "fixture");
    assert_eq!(inventory["servers"][0]["enabled"], false);
    assert_eq!(inventory["servers"][0]["transport"], "http");
    assert!(!inventory.to_string().contains("not-for-the-client"));
    rpc.send(3, "list_mcp_servers", json!({"name":"missing"}));
    assert_eq!(error_response(&rpc, 3)["error"]["code"], "refused");
    rpc.send(4, "shutdown", json!({}));
    assert_eq!(rpc.result(4)["closing"], true);
    assert!(server.requests.lock().is_empty());
}

#[test]
fn missing_local_weights_leave_rpc_connected_for_model_repair() {
    let env = Env::new();
    let missing = env.project.path().join("moved.gguf");
    let server = Server::new(vec![text("fixture reply after repair")]);
    let config = env.home.path().join("config.toml");
    let previous = std::fs::read_to_string(&config).unwrap();
    std::fs::write(&config, format!("{previous}\n[model_roles.tester]\nprovider = 'openai-compatible'\nmodel = 'scripted'\nbase_url = '{}'\n", server.url)).unwrap();
    let launch = dial_client::Launch::new(env!("CARGO_BIN_EXE_dial"))
        .args(["--model", missing.to_str().unwrap()])
        .env("DIAL_HOME", env.home.path())
        .current_dir(env.project.path());
    let mut client = dial_client::Client::connect(&launch, SETTLE).unwrap();
    let session = client.ready().session_id.clone();
    let notice = client.poll(SETTLE).expect("missing-weight diagnostic");
    assert!(
        matches!(notice, dial_client::Message::Event(event) if event.kind == "notice" && event.body["message"].as_str().unwrap().contains("moved.gguf"))
    );
    let retry = client
        .call(
            "set_model",
            json!({"provider":"mlx", "model_id":missing, "prepare_local_model":true}),
            SETTLE,
        )
        .unwrap_err();
    assert!(
        retry.to_string().contains("no complete downloaded weights"),
        "{retry}"
    );
    let selected = client
        .call(
            "set_model",
            json!({"provider":"openai-compatible", "model_id":"scripted"}),
            SETTLE,
        )
        .unwrap();
    assert_eq!(selected["model"], "scripted");
    let reply = client
        .call("send", json!({"text":"test the repaired session"}), SETTLE)
        .unwrap();
    assert_eq!(reply["outcome"], "completed", "{reply}");
    assert_eq!(server.requests.lock()[0]["model"], "scripted");
    assert_eq!(
        client.call("state", json!({}), SETTLE).unwrap()["session_id"],
        session
    );
}

#[test]
fn finite_piped_state_and_shutdown_receive_responses_before_eof_cleanup() {
    let env = Env::new();
    let server = Server::new(vec![]);
    for payload in [
        "{\"id\":1,\"method\":\"state\"}\n",
        "{\"id\":1,\"method\":\"state\"}\n{\"id\":2,\"method\":\"shutdown\"}\n",
        "{\"id\":1,\"method\":\"new_session\"}",
    ] {
        let mut child = start(&env, &server, &["rpc"]);
        child
            .stdin
            .take()
            .unwrap()
            .write_all(payload.as_bytes())
            .unwrap();
        let output = finish(child);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let rows = events(&output);
        let first = rows
            .iter()
            .find(|row| row["id"] == 1)
            .expect("accepted request must receive a response");
        assert!(first["result"]["session_id"].is_string(), "{first}");
        if payload.contains("shutdown") {
            assert!(
                rows.iter()
                    .any(|row| row["id"] == 2 && row["result"]["closing"] == true)
            );
        }
    }
}

#[test]
fn eof_cancels_active_silent_inference_without_discarding_its_response() {
    let env = Env::new();
    let server = Server::new(vec![json!({"wait_for_interrupt":true})]);
    let mut child = start(&env, &server, &["rpc"]);
    let mut input = child.stdin.take().unwrap();
    writeln!(
        input,
        "{}",
        json!({"id":1,"method":"send","params":{"text":"wait"}})
    )
    .unwrap();
    input.flush().unwrap();
    if let Err(error) = server.wait_for_request(SETTLE) {
        let _ = child.kill();
        let output = child.wait_with_output().unwrap();
        panic!(
            "inference did not start ({error}): {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    drop(input);
    let output = finish(child);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        events(&output)
            .iter()
            .any(|row| row["id"] == 1 && row["result"]["interrupted"] == true)
    );
}

#[test]
fn protocol_plan_launch_is_explicitly_rejected_for_commands_and_mode_routes() {
    let env = Env::new();
    let server = Server::new(vec![]);
    for args in [
        // ModeArgs are root-only. Its optional model value must also stay empty rather
        // than consuming the following subcommand as a named planner model.
        vec!["--plan=", "rpc"],
        vec!["--plan=@main", "rpc"],
        vec!["--plan=", "acp"],
        vec!["--mode", "rpc", "--plan"],
        vec!["--mode", "acp", "--plan"],
    ] {
        let mut child = start(&env, &server, &args);
        drop(child.stdin.take());
        let output = finish(child);
        assert!(!output.status.success());
        let diagnostic = String::from_utf8_lossy(&output.stderr);
        assert!(
            diagnostic.contains("--plan") && diagnostic.contains("cannot be used with"),
            "{diagnostic}"
        );
        assert!(
            output.stdout.is_empty(),
            "must reject before protocol session creation"
        );
    }
    assert!(server.requests.lock().is_empty());
}

fn initialize_acp(rpc: &mut RpcChild) {
    rpc.send(
        1,
        "initialize",
        json!({"protocolVersion":1,"clientCapabilities":{}}),
    );
    let initialized = rpc.result(1);
    assert_eq!(initialized["protocolVersion"], 1);
    assert_eq!(initialized["agentCapabilities"]["loadSession"], true);
}

fn session_params(env: &Env, session: Option<&str>) -> Value {
    let mut params = json!({"cwd":env.project.path(),"mcpServers":[]});
    if let Some(session) = session {
        params["sessionId"] = json!(session);
    }
    params
}

fn assert_replayed_history(updates: &[Value], session: &str, prompt: &str, answer: &str) {
    for (kind, text) in [
        ("user_message_chunk", prompt),
        ("agent_message_chunk", answer),
    ] {
        assert!(
            updates.iter().any(|event| {
                event["method"] == "session/update"
                    && event["params"]["sessionId"] == session
                    && event["params"]["update"]["sessionUpdate"] == kind
                    && event["params"]["update"]["content"]["text"] == text
            }),
            "missing {kind} {text:?} for {session}: {updates:?}"
        );
    }
}

#[test]
fn acp_parked_sessions_restore_their_own_plan_mode_and_history() {
    let env = Env::new();
    let server = Server::new(vec![text("answer from A"), text("answer from B")]);
    let mut rpc = RpcChild::start_acp(&env, &server);
    initialize_acp(&mut rpc);
    rpc.send(2, "session/new", session_params(&env, None));
    let a = rpc.result(2)["sessionId"].as_str().unwrap().to_owned();
    rpc.send(
        3,
        "session/prompt",
        json!({"sessionId":a,"prompt":[{"type":"text","text":"prompt for A"}]}),
    );
    assert_eq!(rpc.result(3)["stopReason"], "end_turn");
    rpc.send(
        4,
        "session/set_mode",
        json!({"sessionId":a,"modeId":"plan"}),
    );
    rpc.result(4);

    rpc.send(5, "session/new", session_params(&env, None));
    let new_b = rpc.result(5);
    let b = new_b["sessionId"].as_str().unwrap().to_owned();
    assert_ne!(a, b);
    assert_eq!(new_b["modes"]["currentModeId"], "default");
    rpc.send(
        6,
        "session/prompt",
        json!({"sessionId":b,"prompt":[{"type":"text","text":"prompt for B"}]}),
    );
    assert_eq!(rpc.result(6)["stopReason"], "end_turn");

    rpc.send(7, "session/load", session_params(&env, Some(&a)));
    let (loaded_a, replay_a) = rpc.result_with_events(7);
    assert_eq!(loaded_a["modes"]["currentModeId"], "plan");
    assert_replayed_history(&replay_a, &a, "prompt for A", "answer from A");
    assert!(
        !replay_a
            .iter()
            .any(|event| event["params"]["update"]["content"]["text"] == "answer from B")
    );

    rpc.send(8, "session/load", session_params(&env, Some(&b)));
    let (loaded_b, replay_b) = rpc.result_with_events(8);
    assert_eq!(loaded_b["modes"]["currentModeId"], "default");
    assert_replayed_history(&replay_b, &b, "prompt for B", "answer from B");
    // Loading B parks A again; taking it out must retain the same bundled mode.
    rpc.send(9, "session/load", session_params(&env, Some(&a)));
    assert_eq!(rpc.result(9)["modes"]["currentModeId"], "plan");
    assert_eq!(
        server.requests.lock().len(),
        2,
        "loading history must not infer"
    );
}

#[test]
fn acp_forks_parked_history_and_reopens_closed_sessions_with_fresh_mode() {
    let env = Env::new();
    let server = Server::new(vec![text("original answer"), text("fork-only answer")]);
    let mut rpc = RpcChild::start_acp(&env, &server);
    initialize_acp(&mut rpc);
    rpc.send(2, "session/new", session_params(&env, None));
    let a = rpc.result(2)["sessionId"].as_str().unwrap().to_owned();
    rpc.send(
        3,
        "session/prompt",
        json!({"sessionId":a,"prompt":[{"type":"text","text":"original prompt"}]}),
    );
    assert_eq!(rpc.result(3)["stopReason"], "end_turn");
    rpc.send(
        4,
        "session/set_mode",
        json!({"sessionId":a,"modeId":"plan"}),
    );
    rpc.result(4);
    rpc.send(5, "session/new", session_params(&env, None));
    let b = rpc.result(5)["sessionId"].as_str().unwrap().to_owned();

    rpc.send(6, "session/fork", session_params(&env, Some(&a)));
    let forked = rpc.result(6);
    let fork = forked["sessionId"].as_str().unwrap().to_owned();
    assert_ne!(fork, a);
    assert_ne!(fork, b);
    assert_eq!(forked["modes"]["currentModeId"], "default");
    rpc.send(
        7,
        "session/prompt",
        json!({"sessionId":fork,"prompt":[{"type":"text","text":"fork-only prompt"}]}),
    );
    assert_eq!(rpc.result(7)["stopReason"], "end_turn");
    assert!(
        server.requests.lock()[1]["messages"]
            .to_string()
            .contains("original answer")
    );

    // Closing a parked session must release its writer and forget its transient mode.
    rpc.send(8, "session/close", json!({"sessionId":a}));
    rpc.result(8);
    rpc.send(9, "session/load", session_params(&env, Some(&a)));
    let (reopened, replay) = rpc.result_with_events(9);
    assert_eq!(reopened["modes"]["currentModeId"], "default");
    assert_replayed_history(&replay, &a, "original prompt", "original answer");
    assert!(
        !replay
            .iter()
            .any(|event| event["params"]["update"]["content"]["text"] == "fork-only prompt")
    );

    // Closing the active session leaves no current actor session; a parked fork still loads.
    rpc.send(10, "session/close", json!({"sessionId":a}));
    rpc.result(10);
    rpc.send(11, "session/load", session_params(&env, Some(&fork)));
    let (loaded_fork, replay_fork) = rpc.result_with_events(11);
    assert_eq!(loaded_fork["modes"]["currentModeId"], "default");
    assert_replayed_history(&replay_fork, &fork, "original prompt", "original answer");
    assert_replayed_history(&replay_fork, &fork, "fork-only prompt", "fork-only answer");
    assert_eq!(server.requests.lock().len(), 2);
}

/// The response to `id`, which must be an error. Other responses are kept for `result`.
fn error_response(rpc: &RpcChild, id: u64) -> Value {
    if let Some(event) = rpc.pending.borrow_mut().remove(&id) {
        assert!(event.get("error").is_some(), "{event}");
        return event;
    }
    loop {
        let event = rpc.next();
        if event["id"] == id {
            assert!(event.get("error").is_some(), "{event}");
            return event;
        }
        if let Some(other) = event["id"].as_u64() {
            rpc.pending.borrow_mut().insert(other, event);
        }
    }
}

fn listed(page: &Value) -> Vec<String> {
    page["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|session| session["session_id"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn native_session_model_and_settings_methods_answer_during_a_turn() {
    let env = Env::new();
    let server = Server::new(vec![
        text("first answer"),
        json!({"wait_for_interrupt":true}),
    ]);
    let mut rpc = RpcChild::start(&env, &server);
    rpc.send(1, "send", json!({"text":"first prompt"}));
    rpc.result(1);
    rpc.send(2, "state", json!({}));
    let state = rpc.result(2);
    let a = state["session_id"].as_str().unwrap().to_owned();
    assert_eq!(state["current_model"]["model_id"], "scripted");
    rpc.send(3, "new_session", json!({}));
    let b = rpc.result(3)["session_id"].as_str().unwrap().to_owned();

    rpc.send(4, "send", json!({"text":"wait"}));
    server.wait_for_request(SETTLE).unwrap();
    server.wait_for_request(SETTLE).unwrap();
    // These are controller methods: they answer while the turn holds the actor.
    rpc.send(5, "list_sessions", json!({}));
    let page = rpc.result(5);
    let ids = listed(&page);
    assert!(ids.contains(&a) && ids.contains(&b), "{page}");
    rpc.send(6, "pin_session", json!({"session_id":a,"pinned":true}));
    assert_eq!(rpc.result(6)["changed"], true);
    rpc.send(7, "list_sessions", json!({}));
    assert_eq!(listed(&rpc.result(7))[0], a);
    rpc.send(8, "list_models", json!({}));
    let models = rpc.result(8)["models"].as_array().unwrap().clone();
    assert!(
        models
            .iter()
            .any(|model| model["model_id"] == "scripted" && model["current"] == true),
        "{models:?}"
    );
    rpc.send(9, "delete_session", json!({"session_id":b}));
    let refused = error_response(&rpc, 9);
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap()
            .contains("active session"),
        "{refused}"
    );
    rpc.send(
        10,
        "set_setting",
        json!({"key":"harness.max_steps","value":5}),
    );
    assert_eq!(rpc.result(10)["saved"], true);
    rpc.send(11, "get_settings", json!({"key":"harness.max_steps"}));
    assert_eq!(rpc.result(11)["value"], 5);
    rpc.send(
        12,
        "set_setting",
        json!({"key":"harness.max_steps","value":"many"}),
    );
    error_response(&rpc, 12);

    rpc.send(13, "abort", json!({}));
    rpc.result(13);
    assert_eq!(rpc.result(4)["interrupted"], true);

    rpc.send(14, "delete_session", json!({"session_id":a}));
    assert_eq!(rpc.result(14)["deleted"], true);
    rpc.send(15, "fork_session", json!({}));
    let forked = rpc.result(15);
    assert_eq!(forked["forked_from"], b.as_str());
    assert_ne!(forked["session_id"], b.as_str());
    rpc.send(16, "list_sessions", json!({}));
    let ids = listed(&rpc.result(16));
    assert!(!ids.contains(&a));
    rpc.send(17, "reset_setting", json!({"key":"harness.max_steps"}));
    assert_eq!(rpc.result(17)["removed"], true);
    rpc.send(1000, "shutdown", json!({}));
    rpc.result(1000);
}

#[test]
fn linked_settings_publish_together_or_leave_the_previous_layer_unchanged() {
    let env = Env::new();
    let server = Server::new(vec![]);
    let mut rpc = RpcChild::start(&env, &server);
    rpc.send(99, "hello", json!({"protocol_version":2}));
    rpc.result(99);
    let set = |max_steps, window| {
        json!({"scope":"project", "values": {
            "harness.max_steps":max_steps, "context_window":window
        }})
    };
    rpc.send(1, "set_settings", set(json!(7), json!(4096)));
    assert_eq!(
        rpc.result(1),
        json!({"scope":"project", "saved":true, "restart_required":true})
    );
    rpc.send(2, "set_settings", set(json!(9), json!("not a window")));
    assert!(error_response(&rpc, 2)["error"]["message"].is_string());
    for (id, key, expected) in [(3, "harness.max_steps", 7), (4, "context_window", 4096)] {
        rpc.send(id, "get_settings", json!({"key":key}));
        let value = rpc.result(id);
        assert_eq!(value["value"], expected);
        assert_eq!(value["scope"], "project");
    }
    rpc.send(
        5,
        "set_settings",
        json!({"values":{"harness": {}, "harness.max_steps": 11}}),
    );
    assert_eq!(error_response(&rpc, 5)["error"]["code"], "invalid_params");
}

#[test]
fn model_and_reasoning_change_together_and_survive_a_settings_rebuild() {
    let env = Env::new();
    let server = Server::new(vec![]);
    let config = env.home.path().join("config.toml");
    let previous = std::fs::read_to_string(&config).unwrap();
    let mut text = previous;
    for (role, model) in [("small", "beta"), ("tester", "gamma")] {
        text.push_str(&format!(
            "\n[model_roles.{role}]\nprovider = 'openai-compatible'\nmodel = '{model}'\nbase_url = '{}'\n\
             [model_profiles.{model}]\nprovider = 'openai-compatible'\nmodel = '{model}'\nreasoning_effort = 'low'\n\
             [model_profiles.{model}.capabilities]\nreasoning = 'openai-effort'\nreasoning_efforts = ['low', 'high']\n",
            server.url
        ));
    }
    std::fs::write(&config, text).unwrap();
    let mut rpc = RpcChild::start(&env, &server);
    rpc.send(1, "state", json!({}));
    let state = rpc.result(1);
    let session = state["session_id"].as_str().unwrap();
    let select = |session: &str, model: &str, level: &str| {
        json!({
            "session_id":session, "provider":"openai-compatible", "model_id":model, "level":level
        })
    };

    rpc.send(2, "set_model_selection", select(session, "beta", "high"));
    let chosen = rpc.result(2);
    assert_eq!(chosen["model_id"], "beta");
    assert_eq!(chosen["thinking"]["level"], "high");
    rpc.send(3, "set_model_selection", select(session, "gamma", "max"));
    let invalid = error_response(&rpc, 3);
    assert!(
        invalid["error"]["message"]
            .as_str()
            .unwrap()
            .contains("reasoning"),
        "{invalid}"
    );
    rpc.send(
        4,
        "set_model_selection",
        select("another-chat", "gamma", "low"),
    );
    assert!(error_response(&rpc, 4)["error"]["message"].is_string());
    let assert_choice = |rpc: &mut RpcChild, id| {
        rpc.send(id, "state", json!({}));
        let state = rpc.result(id);
        assert_eq!(state["session_id"], session);
        assert_eq!(state["current_model"]["model_id"], "beta");
        assert_eq!(state["current_model"]["thinking"]["level"], "high");
    };
    assert_choice(&mut rpc, 5);
    rpc.send(6, "apply_settings", json!({"reconnect":true}));
    assert_eq!(rpc.result(6)["rebuilt"], true);
    assert_choice(&mut rpc, 7);
    rpc.send(8, "set_model_selection", select(session, "beta", "default"));
    assert_eq!(rpc.result(8)["thinking"]["level"], "low");
    rpc.send(
        9,
        "set_model",
        json!({"provider":"openai-compatible", "model_id":"gamma"}),
    );
    assert_eq!(rpc.result(9)["model"], "gamma");
    rpc.send(10, "set_thinking", json!({"level":"high"}));
    assert_eq!(rpc.result(10)["level"], "high");
    rpc.send(11, "set_thinking", json!({"level":"default"}));
    assert_eq!(rpc.result(11)["level"], Value::Null);
}

#[test]
fn local_context_edits_reach_the_window_reported_to_chat() {
    let env = Env::new();
    let server = Server::new(vec![]);
    let mut rpc = RpcChild::start(&env, &server);
    for (i, (key, value, expected)) in [
        ("local_context_window", json!(8192), 8192),
        ("context_window", json!(4096), 4096),
        ("context_window", json!("auto"), 8192),
    ]
    .into_iter()
    .enumerate()
    {
        let id = 4 * i as u64 + 1;
        rpc.send(
            id,
            "set_setting",
            json!({"scope":"project","key":key,"value":value}),
        );
        assert_eq!(rpc.result(id)["saved"], true);
        rpc.send(id + 1, "apply_settings", json!({}));
        rpc.result(id + 1);
        rpc.send(id + 2, "state", json!({}));
        assert_eq!(
            rpc.result(id + 2)["current_model"]["context_window"],
            expected
        );
    }
}

#[test]
fn voice_uses_settings_saved_by_another_rpc_connection() {
    let env = Env::new();
    let server = Server::new(vec![]);
    let mut collab = RpcChild::start(&env, &server);
    let mut settings = RpcChild::start(&env, &server);
    settings.send(1, "set_settings", json!({"scope":"project","values":{
        "voice.live.voice":"fixture-voice", "voice.stt.enabled":false, "voice.tts.backend":"piper"
    }}));
    assert_eq!(settings.result(1)["saved"], true);
    collab.send(2, "live_start", json!({}));
    assert_eq!(collab.result(2)["voice"], "fixture-voice");
    collab.send(3, "live_listen", json!({}));
    assert!(
        error_response(&collab, 3)["error"]["message"]
            .as_str()
            .unwrap()
            .contains("speech recognition is disabled")
    );
    collab.send(4, "live_stop", json!({}));
    assert_eq!(collab.result(4)["live"], false);

    let mut spoken_error = |id, expected: &str| {
        collab.send(id, "live_speak", json!({"text":"hello"}));
        let (response, mut events) = collab.result_with_events(id);
        assert_eq!(response["speaking"], true);
        loop {
            if let Some(event) = events.iter().find(|event| event["event"] == "live_error") {
                assert_eq!(event["speech_request_id"], id);
                assert!(
                    event["message"].as_str().unwrap().contains(expected),
                    "{event}"
                );
                break;
            }
            events.push(collab.next());
        }
    };
    spoken_error(5, "Piper needs voice.tts.piper_model");
    settings.send(6, "set_settings", json!({"scope":"project","values":{
        "voice.tts.backend":"say", "voice.tts.say_program":env.project.path().join("missing-say")
    }}));
    assert_eq!(settings.result(6)["saved"], true);
    spoken_error(7, "macOS say is unavailable");
}

#[cfg(unix)]
#[test]
fn live_tts_queues_progress_without_blocking_tools_and_final_has_a_deadline() {
    use std::os::unix::fs::PermissionsExt;
    use std::time::Instant;

    let env = Env::new();
    let project = env.project.path();
    let tts = project.join("fake-espeak");
    let player = project.join("fake-player");
    std::fs::write(
        &tts,
        "#!/bin/sh\ncat > \"$3\"\ncat \"$3\" >> synth.txt\nprintf '\\n' >> synth.txt\n",
    )
    .unwrap();
    std::fs::write(&player, "#!/bin/sh\ncat \"$1\" >> played.txt\nprintf '\\n' >> played.txt\nif grep -q Checking \"$1\"; then sleep 30; fi\n").unwrap();
    for path in [&tts, &player] {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let say = |text| call("speech", json!({"action":"speak","text":text}));
    let server = Server::new(vec![
        say("Checking the files. Found two. Reading both. I’ll report back."),
        say("Not another update yet."),
        say(&"é".repeat(201)),
        json!({"reply_after_release":text("All done.")}),
        text("Done while muted."),
        say("Checking again."),
        json!({"reply_after_release":text("No playback after abort.")}),
    ]);
    let mut rpc = RpcChild::start_with_companion_kind(&env, &server, "rpc", "conversation");
    rpc.send(1, "set_settings", json!({"scope":"project","values":{
        "voice.tts.backend":"espeak", "voice.tts.espeak_program":tts, "voice.tts.player":[player]
    }}));
    assert_eq!(rpc.result(1)["saved"], true);
    rpc.send(2, "live_start", json!({}));
    assert_eq!(rpc.result(2)["live"], true);
    rpc.send(3, "send", json!({"text":"Check both files"}));
    let mut events = Vec::new();
    loop {
        let event = rpc.next();
        let progress_started = event["phase"] == "progress" && event["speaking"] == true;
        assert_ne!(event["id"], 3, "provider should still be held: {event}");
        events.push(event);
        if progress_started {
            break;
        }
    }
    // The provider receives the queued receipt and both dropped receipts while the player
    // is still blocked, before we allow the final reply to settle.
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        let requests = server.requests.lock();
        if let Some(request) = requests.get(3) {
            let messages = request["messages"].to_string();
            assert!(messages.contains("Queued for speech."), "{messages}");
            assert!(
                messages.contains("one update every 5 seconds"),
                "{messages}"
            );
            assert!(messages.contains("200 characters"), "{messages}");
            break;
        }
        drop(requests);
        assert!(
            Instant::now() < until,
            "provider never got the tool receipts"
        );
        thread::sleep(Duration::from_millis(10));
    }
    let settled = Instant::now();
    server.release_stalled_response();
    let (result, turn_events) = rpc.result_with_events(3);
    assert_eq!(result["text"], "All done.");
    events.extend(turn_events);
    let final_end = |event: &Value| {
        event["event"] == "live_speech" && event["phase"].is_null() && event["speaking"] == false
    };
    while !events.iter().any(final_end) {
        events.push(rpc.next());
    }
    assert!(
        settled.elapsed() < Duration::from_secs(10),
        "final waited for the blocked progress player"
    );
    let speech: Vec<_> = events
        .iter()
        .filter(|e| e["event"] == "live_speech")
        .collect();
    assert_eq!(speech.len(), 4, "{speech:?}");
    assert_eq!(speech[0]["phase"], "progress");
    assert_eq!(speech[1]["phase"], "progress");
    assert_eq!(speech[1]["cancelled"], true);
    assert!(speech[2]["phase"].is_null());
    assert_eq!(speech[2]["speaking"], true);
    assert_eq!(
        std::fs::read_to_string(project.join("played.txt")).unwrap(),
        "Checking the files.\nAll done.\n"
    );
    assert_eq!(
        std::fs::read_to_string(project.join("synth.txt")).unwrap(),
        "Checking the files.\nFound two. Reading both. I’ll report back.\nAll done.\n"
    );

    rpc.send(4, "live_mute", json!({"muted":true}));
    assert_eq!(rpc.result(4)["muted"], true);
    rpc.send(5, "send", json!({"text":"Check again"}));
    let (result, events) = rpc.result_with_events(5);
    assert_eq!(result["text"], "Done while muted.");
    assert!(!events.iter().any(|event| event["event"] == "live_speech"));

    rpc.send(6, "live_start", json!({}));
    assert_eq!(rpc.result(6)["live"], true);
    rpc.send(7, "send", json!({"text":"Check with voice again"}));
    let progress = |event: &Value| event["event"] == "live_speech" && event["phase"] == "progress";
    loop {
        let event = rpc.next();
        assert_ne!(event["id"], 7);
        if progress(&event) && event["speaking"] == true {
            break;
        }
    }
    rpc.send(8, "abort", json!({}));
    let (_, mut events) = rpc.result_with_events(8);
    server.release_stalled_response();
    let (result, turn_events) = rpc.result_with_events(7);
    assert_eq!(result["interrupted"], true);
    events.extend(turn_events);
    let cancelled =
        |event: &Value| progress(event) && event["speaking"] == false && event["cancelled"] == true;
    while !events.iter().any(cancelled) {
        events.push(rpc.next());
    }
    assert!(
        events
            .iter()
            .filter(|event| event["event"] == "live_speech")
            .all(progress)
    );
}

#[cfg(unix)]
#[test]
fn live_reply_synthesizes_four_sentences_in_two_overlapping_clips() {
    use std::{os::unix::fs::PermissionsExt, time::Instant};

    let env = Env::new();
    let project = env.project.path();
    let tts = project.join("fake-espeak");
    let player = project.join("fake-player");
    std::fs::write(&tts, "#!/bin/sh\nset -eu\ncat > \"$3\"\ncat \"$3\" >> synth.txt\nprintf '\\n' >> synth.txt\nif grep -q '^Second sentence' \"$3\"; then touch tail-requested; fi\n").unwrap();
    std::fs::write(&player, "#!/bin/sh\nset -eu\ncat \"$1\" >> played.txt\nprintf '\\n' >> played.txt\nif grep -q '^First sentence' \"$1\"; then\n  touch first-playing\n  for i in $(seq 1 300); do\n    if [ -f tail-requested ]; then touch overlapped; exit 0; fi\n    sleep .01\n  done\n  exit 1\nfi\n").unwrap();
    for path in [&tts, &player] {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let server = Server::new(vec![json!({"split_after_release":[
        "First sentence. Second", " sentence. Third sentence. Fourth sentence."
    ]})]);
    let mut rpc = RpcChild::start_with_companion_kind(&env, &server, "rpc", "conversation");
    rpc.send(1, "set_settings", json!({"scope":"project","values":{
        "voice.tts.backend":"espeak", "voice.tts.espeak_program":tts, "voice.tts.player":[player]
    }}));
    assert_eq!(rpc.result(1)["saved"], true);
    rpc.send(2, "live_start", json!({}));
    assert_eq!(rpc.result(2)["live"], true);
    rpc.send(3, "send", json!({"text":"Say four sentences."}));

    let deadline = Instant::now() + Duration::from_secs(5);
    while !project.join("first-playing").exists() {
        assert!(
            Instant::now() < deadline,
            "first clip waited for the whole reply"
        );
        thread::sleep(Duration::from_millis(10));
    }
    server.release_stalled_response();
    let (result, mut events) = rpc.result_with_events(3);
    assert_eq!(
        result["text"],
        "First sentence. Second sentence. Third sentence. Fourth sentence."
    );
    while !events
        .iter()
        .any(|e| e["event"] == "live_speech" && e["speaking"] == false)
    {
        events.push(rpc.next());
    }
    assert!(
        project.join("overlapped").exists(),
        "tail synthesis did not overlap first playback"
    );
    let clips = "First sentence.\nSecond sentence. Third sentence. Fourth sentence.\n";
    assert_eq!(
        std::fs::read_to_string(project.join("synth.txt")).unwrap(),
        clips
    );
    assert_eq!(
        std::fs::read_to_string(project.join("played.txt")).unwrap(),
        clips
    );

    // Worker announcements use explicit read-aloud and keep one event pair across both clips.
    for name in [
        "synth.txt",
        "played.txt",
        "first-playing",
        "tail-requested",
        "overlapped",
    ] {
        std::fs::remove_file(project.join(name)).unwrap();
    }
    rpc.send(4, "live_speak", json!({"text":result["text"]}));
    let (speaking, mut events) = rpc.result_with_events(4);
    assert_eq!(speaking["speaking"], true);
    while !events.iter().any(|e| {
        e["speech_request_id"] == 4 && e["event"] == "live_speech" && e["speaking"] == false
    }) {
        events.push(rpc.next());
    }
    let speech: Vec<_> = events
        .iter()
        .filter(|e| e["speech_request_id"] == 4 && e["event"] == "live_speech")
        .collect();
    assert_eq!(speech.len(), 2, "{speech:?}");
    assert_eq!(speech[0]["speaking"], true);
    assert_eq!(speech[1]["cancelled"], false);
    assert!(project.join("overlapped").exists());
    assert_eq!(
        std::fs::read_to_string(project.join("synth.txt")).unwrap(),
        clips
    );
    assert_eq!(
        std::fs::read_to_string(project.join("played.txt")).unwrap(),
        clips
    );
}

#[cfg(unix)]
#[test]
fn companion_uses_separate_models_and_streams_while_the_reply_is_still_generating() {
    use std::os::unix::fs::PermissionsExt;
    use std::time::Instant;
    let env = Env::new();
    let server = Server::new(vec![
        json!({"split_after_release":["First sentence. Later", " sentence.\n```collab\n{\"action\":\"answer\"}\n```"]}),
        text("Another sentence. Last sentence.\n```collab\n{\"action\":\"answer\"}\n```"),
    ]);
    let worker_server = Server::new(vec![json!({"reply_after_release":text("Worker done.")})]);
    let route = |role, model, endpoint: &str| {
        format!(
            "\n[model_roles.{role}]\nprovider='endpoint'\nmodel='{model}'\nbase_url='{endpoint}'\n"
        )
    };
    let config = env.home.path().join("config.toml");
    let old = std::fs::read_to_string(&config).unwrap();
    std::fs::write(
        config,
        old + &route("companion", "conversation-fixture", &server.url)
            + &route("task", "worker-fixture", &worker_server.url),
    )
    .unwrap();
    let tts = env.project.path().join("fake-espeak");
    let player = env.project.path().join("fake-player");
    std::fs::write(
        &tts,
        "#!/bin/sh\ncat > \"$3\"\ncat \"$3\" >> spoken.txt\nprintf '\\n' >> spoken.txt\n",
    )
    .unwrap();
    // The second turn's first player can finish only if synthesis of the next
    // sentence starts while it is playing.
    std::fs::write(&player, "#!/bin/sh\nif grep -q Another \"$1\"; then\n  for i in $(seq 1 100); do\n    if grep -q 'Last sentence' spoken.txt; then touch overlapped; exit 0; fi\n    sleep 0.03\n  done\n  exit 1\nfi\n").unwrap();
    for path in [&tts, &player] {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let mut worker = RpcChild::start_with_companion_kind(&env, &worker_server, "rpc", "worker");
    assert_eq!(worker.next()["event"], "ready");
    worker.send(1, "send", json!({"text":"Run the task"}));
    worker_server
        .wait_for_request(Duration::from_secs(5))
        .unwrap();
    let mut chat = RpcChild::start_with_companion_kind(&env, &server, "rpc", "conversation");
    assert_eq!(chat.next()["event"], "ready");
    chat.send(1, "set_settings", json!({"scope":"project","values":{
        "voice.tts.backend":"espeak", "voice.tts.espeak_program":tts, "voice.tts.player":[player]
    }}));
    assert_eq!(chat.result(1)["saved"], true);
    chat.send(2, "live_start", json!({}));
    assert_eq!(chat.result(2)["live"], true);
    chat.send(
        3,
        "send",
        json!({"text":"Hello", "client_context":{"collab_mode":true}}),
    );
    loop {
        let event = chat.next();
        assert_ne!(
            event["id"], 3,
            "final reply settled before early speech: {event}"
        );
        if event["event"] == "live_speech" && event["speaking"] == true {
            break;
        }
    }
    let spoken = env.project.path().join("spoken.txt");
    let deadline = Instant::now() + Duration::from_secs(5);
    while std::fs::read_to_string(&spoken).unwrap_or_default() != "First sentence.\n" {
        assert!(
            Instant::now() < deadline,
            "first sentence did not play while the provider was blocked"
        );
        thread::sleep(Duration::from_millis(10));
    }
    // Stopping audio does not abort the model's in-flight answer or play its queued tail.
    chat.send(4, "live_stop", json!({}));
    let (stopped, mut stop_events) = chat.result_with_events(4);
    assert_eq!(stopped["live"], false);
    server.release_stalled_response();
    let (result, events) = chat.result_with_events(3);
    stop_events.extend(events);
    let cancelled = |event: &Value| {
        event["event"] == "live_speech" && event["speaking"] == false && event["cancelled"] == true
    };
    while !stop_events.iter().any(cancelled) {
        stop_events.push(chat.next());
    }
    assert_eq!(result["interrupted"], false);
    assert!(
        result["text"]
            .as_str()
            .unwrap()
            .starts_with("First sentence. Later sentence.")
    );
    assert_eq!(
        std::fs::read_to_string(&spoken).unwrap(),
        "First sentence.\n"
    );

    // A subsequent reply gets one playback pair for the entire queue, even while the worker
    // remains blocked in its own session.
    chat.send(5, "live_start", json!({}));
    assert_eq!(chat.result(5)["live"], true);
    chat.send(6, "send", json!({"text":"Hello again"}));
    let (result, mut events) = chat.result_with_events(6);
    assert!(
        result["text"]
            .as_str()
            .unwrap()
            .starts_with("Another sentence. Last sentence.")
    );
    let ends = |event: &Value| event["event"] == "live_speech" && event["speaking"] == false;
    while !events.iter().any(ends) {
        events.push(chat.next());
    }
    let speech: Vec<_> = events
        .iter()
        .filter(|event| event["event"] == "live_speech")
        .collect();
    assert_eq!(speech.len(), 2, "{speech:?}");
    assert_eq!(speech[0]["speaking"], true);
    assert_eq!(speech[1]["cancelled"], false);
    assert_eq!(
        std::fs::read_to_string(spoken).unwrap(),
        "First sentence.\nAnother sentence.\nLast sentence.\n"
    );
    assert!(env.project.path().join("overlapped").is_file());

    worker_server.release_stalled_response();
    assert_eq!(worker.result(1)["text"], "Worker done.");
    let requests = server.requests.lock();
    assert_eq!(requests[0]["model"], "conversation-fixture");
    let names: Vec<_> = requests[0]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["function"]["name"].as_str().unwrap())
        .collect();
    // A hands-free Companion turn keeps the normal tools; live speech only adds `speech`.
    assert!(names.contains(&"speech"), "{names:?}");
    for tool in ["read", "edit"] {
        assert!(names.contains(&tool), "voice turn lost {tool}: {names:?}");
    }
    let requests = worker_server.requests.lock();
    assert_eq!(requests[0]["model"], "worker-fixture");
    assert!(
        requests[0]["tools"]
            .as_array()
            .is_some_and(|tools| !tools.is_empty())
    );
}

#[test]
fn durable_run_status_survives_rpc_process_restart() {
    let env = Env::new();
    let server = Server::new(vec![text("first answer")]);
    let mut rpc = RpcChild::start(&env, &server);
    rpc.send(99, "state", json!({}));
    let state = rpc.result(99);
    let owner = state["session_id"].as_str().unwrap();
    let submission = json!({"text":"first prompt","session_id":owner,"submission_id":"client-001"});
    rpc.send(1, "send_once", submission.clone());
    let (result, events) = rpc.result_with_events(1);
    let id = result["run_id"]
        .as_str()
        .expect("durable turn result names its run");
    let starts: Vec<_> = events
        .iter()
        .filter(|event| event["event"] == "run_started")
        .collect();
    assert_eq!(starts.len(), 1);
    let start = starts[0];
    let terminal = events
        .iter()
        .find(|event| event["event"] == "turn_files")
        .unwrap();
    for event in [start, terminal] {
        assert_eq!(event["run_id"], id);
        assert_eq!(event["request_id"], 1);
        assert_eq!(event["session_id"], result["session_id"]);
    }
    assert!(start["seq"].as_u64().unwrap() < terminal["seq"].as_u64().unwrap());
    assert_eq!(terminal["run_terminal"]["outcome"], result["outcome"]);
    let expected_terminal = terminal["run_terminal"].clone();
    drop(rpc);

    let mut rpc = RpcChild::start(&env, &server);
    rpc.send(10, "hello", json!({"protocol_version":2}));
    rpc.result(10);
    rpc.send(11, "resume", json!({"session_id":owner}));
    rpc.result(11);
    rpc.send(
        12,
        "run_status",
        json!({"run_id":id,"session_id":"different"}),
    );
    assert_eq!(error_response(&rpc, 12)["error"]["code"], "not_found");
    rpc.send(13, "run_status", json!({"run_id":id,"session_id":owner}));
    assert_eq!(
        rpc.result(13),
        json!({"session_id":owner,"run_id":id,"terminal":expected_terminal})
    );
    rpc.send(14, "send_once", submission.clone());
    let (duplicate, events) = rpc.result_with_events(14);
    assert_eq!(duplicate["duplicate"], true);
    assert_eq!(duplicate["run_id"], id);
    assert_eq!(duplicate["terminal"], expected_terminal);
    assert!(!events.iter().any(|event| event["event"] == "run_started"));
    assert_eq!(duplicate["events"][0]["ordinal"], 1);
    assert_eq!(duplicate["events"][1]["ordinal"], 2);
    rpc.send(
        15,
        "run_status",
        json!({"run_id":id,"session_id":owner,"after_event":1}),
    );
    assert_eq!(rpc.result(15)["events"], json!([duplicate["events"][1]]));

    for (number, field, value) in [
        (16, "text", "changed prompt"),
        (17, "session_id", "different"),
    ] {
        let mut changed = submission.clone();
        changed[field] = json!(value);
        rpc.send(number, "send_once", changed);
        assert_eq!(error_response(&rpc, number)["error"]["code"], "conflict");
    }
    rpc.send(
        18,
        "submission_status",
        json!({"submission_id":"client-001","session_id":owner,"after_event":1}),
    );
    assert_eq!(
        rpc.result(18),
        json!({"session_id":owner,"run_id":id,"terminal":expected_terminal,"events":[duplicate["events"][1]]})
    );
}

#[test]
fn interrupted_submission_recovers_unknown_without_replaying_an_effect() {
    let env = Env::new();
    let server = Server::new(vec![
        call(
            "write",
            json!({"path":"durable-once.txt","content":"observed"}),
        ),
        json!({"wait_for_interrupt":true}),
    ]);
    let mut rpc = RpcChild::start(&env, &server);
    rpc.send(90, "state", json!({}));
    let state = rpc.result(90);
    let owner = state["session_id"].as_str().unwrap();
    let submission =
        json!({"text":"Write a file", "submission_id":"lost-response", "session_id":owner});
    rpc.send(1, "send_once", submission.clone());
    for _ in 0..2 {
        server.wait_for_request(Duration::from_secs(10)).unwrap();
    }
    let path = env.project.path().join("durable-once.txt");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "observed");
    drop(rpc); // Kill the owner after external effects and before a terminal response.
    drop(server);

    let recovery_server = Server::new(vec![]);
    let mut rpc = RpcChild::start(&env, &recovery_server);
    rpc.send(2, "resume", json!({"session_id":owner}));
    rpc.result(2);
    rpc.send(
        3,
        "submission_status",
        json!({"submission_id":"lost-response","session_id":owner,"after_event":0}),
    );
    let recovered = rpc.result(3);
    assert!(recovered["terminal"].is_null());
    assert_eq!(recovered["events"].as_array().unwrap().len(), 1);
    assert_eq!(recovered["events"][0]["event"], "run_started");
    rpc.send(4, "send_once", submission);
    let duplicate = rpc.result(4);
    assert_eq!(duplicate["duplicate"], true);
    assert_eq!(duplicate["run_id"], recovered["run_id"]);
    assert!(duplicate["terminal"].is_null());
    assert!(recovery_server.requests.lock().is_empty());
    assert_eq!(std::fs::read_to_string(path).unwrap(), "observed");
}

#[test]
fn apply_settings_rebuilds_around_the_same_session_and_gui_reads_answer_during_a_turn() {
    let env = Env::new();
    // The scripted server answers one connection at a time, and the interrupt-waiting reply holds
    // it until the fixture drops, so it comes last.
    let server = Server::new(vec![
        text("first answer"),
        text("after rebuild"),
        json!({"wait_for_interrupt":true}),
    ]);
    let mut rpc = RpcChild::start(&env, &server);
    rpc.send(1, "send", json!({"text":"first prompt"}));
    rpc.result(1);
    rpc.send(2, "state", json!({}));
    let session = rpc.result(2)["session_id"].as_str().unwrap().to_owned();

    // Nothing saved differs from the launch configuration: applied in place.
    rpc.send(3, "apply_settings", json!({}));
    let live = rpc.result(3);
    assert_eq!(live["applied"], "live", "{live}");
    assert_eq!(live["rebuilt"], false);

    rpc.send(
        4,
        "set_setting",
        json!({"key":"harness.max_steps","value":7}),
    );
    assert_eq!(rpc.result(4)["restart_required"], true);
    rpc.send(5, "apply_settings", json!({}));
    let rebuilt = rpc.result(5);
    assert_eq!(rebuilt["applied"], "rebuild", "{rebuilt}");
    assert!(rebuilt["tools"].is_array(), "{rebuilt}");
    rpc.send(6, "state", json!({}));
    let state = rpc.result(6);
    assert_eq!(state["session_id"], session.as_str(), "{state}");
    rpc.send(7, "messages", json!({}));
    // The turn's `dial_turn_files` receipt is history, not conversation.
    let history = rpc.result(7);
    let conversation = history["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|message| message["role"] != "dial_turn_files")
        .count();
    assert_eq!(conversation, 2, "{history}");

    // The rebuilt agent runs turns in the same session.
    rpc.send(8, "send", json!({"text":"again"}));
    assert_eq!(rpc.result(8)["text"], "after rebuild");
    rpc.send(9, "state", json!({}));
    assert_eq!(rpc.result(9)["session_id"], session.as_str());
    rpc.send(19, "evidence", json!({"action":"model_request"}));
    let observation = rpc.result(19);
    assert_eq!(observation["session_id"], session.as_str());
    assert_eq!(observation["last_request"]["model"], "scripted");
    assert_eq!(observation["last_request"]["succeeded"], true);

    rpc.send(10, "send", json!({"text":"wait"}));
    for _ in 0..3 {
        server.wait_for_request(SETTLE).unwrap();
    }
    // Controller reads a GUI polls while the turn holds the actor.
    rpc.send(11, "list_jobs", json!({}));
    assert!(rpc.result(11)["jobs"].is_array());
    rpc.send(20, "schedule_log", json!({"id":"missing"}));
    assert_eq!(rpc.result(20)["found"], false);
    rpc.send(21, "list_schedules", json!({}));
    assert_eq!(rpc.result(21)["schedules"], json!([]));
    rpc.send(22, "schedule_status", json!({}));
    assert_eq!(rpc.result(22)["running"], false);
    rpc.send(17, "list_jobs", json!({"include_persistent":true}));
    let listed = rpc.result(17);
    assert_eq!(listed["persistent_jobs"], json!([]), "{listed}");
    // An unreadable registry does not hide the session namespace.
    std::fs::write(env.home.path().join("background-jobs"), "not a directory").unwrap();
    rpc.send(18, "list_jobs", json!({"include_persistent":true}));
    let unavailable = rpc.result(18);
    assert!(unavailable["jobs"].is_array() && unavailable["persistent_error"].is_string());
    rpc.send(12, "list_dirs", json!({}));
    assert!(rpc.result(12)["dirs"].is_array());
    rpc.send(13, "get_schema", json!({}));
    assert!(rpc.result(13)["$defs"]["request"]["oneOf"].is_array());
    rpc.send(14, "abort", json!({}));
    rpc.result(14);
    assert_eq!(rpc.result(10)["interrupted"], true);
    rpc.send(1000, "shutdown", json!({}));
    rpc.result(1000);
}

#[test]
fn durable_job_administration_refuses_invalid_targets_and_unconfirmed_stop() {
    let env = Env::new();
    let server = Server::new(vec![]);
    let mut rpc = RpcChild::start(&env, &server);
    rpc.send(1, "hello", json!({"protocol_version":2}));
    rpc.result(1);
    for (id, method, params, code) in [
        (
            2,
            "persistent_job_log",
            json!({"name":"../outside"}),
            "invalid_params",
        ),
        (
            3,
            "persistent_job_log",
            json!({"name":"missing"}),
            "refused",
        ),
        (
            4,
            "stop_persistent_job",
            json!({"name":"missing","pin":"0123456789abcdef0123456789abcdef","confirm":false}),
            "refused",
        ),
    ] {
        rpc.send(id, method, params);
        let reply = error_response(&rpc, id);
        assert_eq!(reply["error"]["code"], code, "{reply}");
    }
    assert!(!env.home.path().join("background-jobs").exists());
    rpc.send(5, "shutdown", json!({}));
    rpc.result(5);
}

#[test]
fn acp_sessions_expose_and_switch_the_model_config_option() {
    let env = Env::new();
    let server = Server::new(vec![]);
    let mut rpc = RpcChild::start_acp(&env, &server);
    initialize_acp(&mut rpc);
    rpc.send(2, "session/new", session_params(&env, None));
    let opened = rpc.result(2);
    let session = opened["sessionId"].as_str().unwrap().to_owned();
    let model = opened["configOptions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|option| option["id"] == "model")
        .unwrap_or_else(|| panic!("no model option: {opened}"))
        .clone();
    let current = model["currentValue"].as_str().unwrap().to_owned();
    assert!(current.ends_with("/scripted"), "{model}");
    assert!(
        model["options"]
            .as_array()
            .unwrap()
            .iter()
            .any(|option| option["value"] == current.as_str())
    );
    rpc.send(
        3,
        "session/set_config_option",
        json!({"sessionId":session,"configId":"model","value":current}),
    );
    let (switched, updates) = rpc.result_with_events(3);
    assert_eq!(
        switched["configOptions"][1]["currentValue"],
        current.as_str()
    );
    assert!(
        updates
            .iter()
            .any(|update| update["params"]["update"]["sessionUpdate"] == "config_option_update")
    );
    rpc.send(
        4,
        "session/set_config_option",
        json!({"sessionId":session,"configId":"model","value":"nope/unknown-model"}),
    );
    error_response(&rpc, 4);
}

#[test]
fn extension_actions_save_through_the_overlay_owner_and_mcp_sign_in_names_the_server() {
    let env = Env::new();
    let config = env.home.path().join("config.toml");
    let mut text = std::fs::read_to_string(&config).unwrap();
    text.push_str("[mcp.local]\nprogram = \"true\"\nenabled = false\n");
    std::fs::write(&config, text).unwrap();
    let server = Server::new(vec![]);
    let mut rpc = RpcChild::start(&env, &server);
    rpc.send(1, "hello", json!({"protocol_version":2}));
    rpc.result(1);

    // Enabling runs at once, as in the overlay; the change is saved for `apply_settings`.
    rpc.send(
        2,
        "extension_action",
        json!({"intent":{"op":"toggle_mcp","id":"local","enable":true}}),
    );
    let enabled = rpc.result(2);
    assert_eq!(enabled["ok"], true, "{enabled}");
    assert_eq!(enabled["saved_scope"], "global");
    assert_eq!(enabled["apply_settings"], true);
    assert!(
        std::fs::read_to_string(&config)
            .unwrap()
            .contains("enabled = true")
    );

    // Disabling needs the overlay's confirm step.
    rpc.send(
        3,
        "extension_action",
        json!({"intent":{"op":"toggle_mcp","id":"local","enable":false}}),
    );
    assert_eq!(error_response(&rpc, 3)["error"]["code"], "invalid_params");
    rpc.send(4, "extension_action", json!({"intent":{"op":"no_such_op"}}));
    assert_eq!(error_response(&rpc, 4)["error"]["code"], "invalid_params");

    rpc.send(5, "list_extensions", json!({}));
    let listed = rpc.result(5);
    assert!(
        listed["mcp"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["id"] == "local"),
        "{listed}"
    );

    rpc.send(6, "mcp_login", json!({"server":"missing"}));
    assert_eq!(error_response(&rpc, 6)["error"]["code"], "not_found");
    // A local program has no OAuth sign-in; the owner says so.
    rpc.send(7, "mcp_login", json!({"server":"local"}));
    let local = error_response(&rpc, 7);
    assert!(
        local["error"]["message"]
            .as_str()
            .unwrap()
            .contains("local program"),
        "{local}"
    );
    rpc.send(8, "mcp_logout", json!({"server":"local"}));
    assert_eq!(rpc.result(8), json!({"server":"local","removed":false}));
    rpc.send(1000, "shutdown", json!({}));
    rpc.result(1000);
}

#[test]
fn providers_that_needed_a_terminal_sign_in_through_masked_prompts() {
    let env = Env::new();
    let server = Server::new(vec![]);
    let mut rpc = RpcChild::start(&env, &server);
    rpc.send(1, "hello", json!({"protocol_version":2}));
    rpc.result(1);
    rpc.send(2, "login", json!({"provider":"cloudflare-ai-gateway"}));
    let prompt = loop {
        let event = rpc.next();
        assert!(event.get("error").is_none(), "{event}");
        if event["event"] == "auth_prompt" {
            break event;
        }
    };
    assert_eq!(prompt["provider"], "cloudflare-ai-gateway");
    assert_eq!(prompt["secret"], true, "{prompt}");
    rpc.send(
        3,
        "auth_cancel",
        json!({"provider":"cloudflare-ai-gateway"}),
    );
    rpc.result(3);
    let ended = error_response(&rpc, 2);
    assert!(
        ended["error"]["message"]
            .as_str()
            .unwrap()
            .contains("cancel"),
        "{ended}"
    );
    rpc.send(1000, "shutdown", json!({}));
    rpc.result(1000);
}

#[test]
#[ignore = "requires the provider-registered localhost ports 1455 and 54545 to be available"]
fn headless_subscription_login_offers_a_manual_url_and_remains_cancellable() {
    let env = Env::new();
    let server = Server::new(vec![]);
    let mut rpc = RpcChild::start(&env, &server);
    rpc.send(1, "hello", json!({"protocol_version":2}));
    rpc.result(1);
    for (provider, authorize) in [
        ("openai", "https://auth.openai.com/oauth/authorize?"),
        ("anthropic", "https://claude.ai/oauth/authorize?"),
    ] {
        rpc.send(2, "login", json!({"provider":provider}));
        let notice = loop {
            let event = rpc.next();
            assert_ne!(event["id"], 2, "sign-in ended before sending the URL");
            if event["event"] == "auth_url" {
                break event;
            }
        };
        assert_eq!(notice["provider"], provider);
        let url = notice["url"].as_str().unwrap();
        assert!(url.starts_with(authorize) && url.contains("code_challenge="));
        assert!(!url.contains("code_verifier"));
        rpc.send(3, "auth_cancel", json!({"provider":provider}));
        rpc.result(3);
        let ended = error_response(&rpc, 2);
        assert_eq!(ended["error"]["message"], "interrupted");
    }
    rpc.send(1000, "shutdown", json!({}));
    rpc.result(1000);
}

const VOICE_TEST_PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAACAAAAAgCAIAAAD8GO2jAAAAKklEQVR4nO3NMQ0AAAgDsB34N4BYUMFB0qR/Uz2nIhAIBAKBQCAQCL4EC+w7eFstPuLuAAAAAElFTkSuQmCC";

#[cfg(unix)]
#[test]
fn live_listen_passes_images_to_the_provider() {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use std::os::unix::fs::PermissionsExt;

    let env = Env::new();
    let server = Server::new(vec![text("Seen"), text("Okay"), text("Okay")]);
    let project = env.project.path();
    let mic = project.join("mic");
    let stt = project.join("stt");
    std::fs::write(&mic, "#!/bin/sh\ncat speech.pcm\nexec sleep 5\n").unwrap();
    std::fs::write(
        &stt,
        "#!/bin/sh\nif [ ! -f blank ]; then printf 'Describe the input.\\n'; fi\n",
    )
    .unwrap();
    for path in [&mic, &stt] {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    // Trailing silence must outlast the default end-of-speech pause (1200 ms at 16 kHz).
    let pcm: Vec<_> = [0x2000_i16.to_le_bytes().repeat(12_000), vec![0; 60_000]].concat();
    let model = project.join("speech.pcm");
    std::fs::write(&model, pcm).unwrap();
    std::fs::write(
        project.join("input.png"),
        STANDARD.decode(VOICE_TEST_PNG).unwrap(),
    )
    .unwrap();
    let config = env.home.path().join("config.toml");
    let settings = format!(
        "\n[voice.stt]\nenabled=true\ncapture='command'\ncapture_command=[{mic:?}]\nbackend='whisper-cpp'\nwhisper_cpp_program={stt:?}\nwhisper_cpp_model={model:?}\n"
    );
    std::fs::write(
        &config,
        std::fs::read_to_string(&config).unwrap() + &settings,
    )
    .unwrap();
    let mut rpc = RpcChild::start(&env, &server);
    rpc.send(1, "live_start", json!({"instructions":"Answer briefly."}));
    rpc.result(1);
    rpc.send(2, "live_mute", json!({"muted":true}));
    rpc.result(2);
    let prompt = || {
        let requests = server.requests.lock();
        requests
            .iter()
            .rev()
            .find_map(|r| {
                r["messages"]
                    .as_array()?
                    .iter()
                    .rev()
                    .find(|message| {
                        message["role"] == "user"
                            && message["content"]
                                .to_string()
                                .contains("Describe the input.")
                    })
                    .map(|message| message["content"].to_string())
            })
            .expect("spoken prompt did not reach the provider")
    };
    rpc.send(3, "live_listen", json!({"images":["input.png"]}));
    assert_eq!(rpc.result(3)["transcript"], "Describe the input.");
    let content = prompt();
    assert!(
        content.contains("image_url"),
        "no image in the spoken user message: {content}"
    );
    assert!(
        content.contains("Answer briefly."),
        "live instructions were lost"
    );
    rpc.send(4, "live_listen", json!({}));
    assert_eq!(rpc.result(4)["transcript"], "Describe the input.");
    assert!(
        !prompt().contains("image_url"),
        "an explicit image leaked into the next user message"
    );

    rpc.send(
        5,
        "live_images",
        json!({"images":[{"id":"retry","path":"retry.png"}]}),
    );
    assert_eq!(rpc.result(5)["staged"], 1);
    let failed_listen = |rpc: &mut RpcChild, id| {
        rpc.send(id, "live_listen", json!({}));
        loop {
            let event = rpc.next();
            assert_ne!(
                event["event"], "live_transcript",
                "a failed listen was accepted"
            );
            if event["id"] == id {
                return event["error"]["message"].as_str().unwrap().to_owned();
            }
        }
    };
    std::fs::write(project.join("blank"), "").unwrap();
    assert!(failed_listen(&mut rpc, 6).contains("no text"));
    std::fs::remove_file(project.join("blank")).unwrap();
    assert!(failed_listen(&mut rpc, 7).contains("retry.png"));
    std::fs::copy(project.join("input.png"), project.join("retry.png")).unwrap();
    rpc.send(8, "live_listen", json!({}));
    let (result, events) = rpc.result_with_events(8);
    assert_eq!(result["transcript"], "Describe the input.");
    let accepted = events
        .iter()
        .find(|e| e["event"] == "live_transcript")
        .unwrap();
    assert_eq!(accepted["image_ids"], json!(["retry"]));
    assert!(prompt().contains("image_url"));
}

#[cfg(unix)]
#[test]
fn live_barge_in_hands_off_one_recording_and_discards_the_sentence_queue() {
    barge_in_sentence_queue("espeak", None, false);
}

#[cfg(unix)]
#[test]
fn live_barge_in_cancels_persistent_piper_playback() {
    barge_in_sentence_queue("piper", None, false);
}

#[cfg(unix)]
#[test]
fn live_barge_in_stops_progress_audio_without_aborting_the_turn() {
    barge_in_sentence_queue("espeak", None, true);
}

#[cfg(unix)]
#[test]
fn live_barge_in_monitor_releases_capture_on_mute_stop_and_abort() {
    for method in ["live_mute", "live_stop", "abort"] {
        barge_in_sentence_queue("espeak", Some(method), false);
    }
}

#[cfg(unix)]
fn barge_in_sentence_queue(backend: &str, stop: Option<&str>, progress: bool) {
    let env = Env::new();
    // Over-provision ordinary replies; an auxiliary request (e.g. a title) must not
    // make this test depend on which scripted reply the new voice turn receives.
    let mut replies = if progress {
        vec![
            call("speech", json!({"action":"speak","text":"First sentence."})),
            json!({"reply_after_release": text("Queued tail.")}),
        ]
    } else {
        vec![json!({"split_after_release":["First sentence. Queued", " tail."]})]
    };
    replies.extend([
        text("Acknowledged."),
        text("Acknowledged."),
        text("Acknowledged."),
    ]);
    let server = Server::new(replies);
    let project = env.project.path();
    let program = |name, body| {
        use std::os::unix::fs::PermissionsExt;
        let path = project.join(name);
        std::fs::write(&path, body).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        path
    };
    let tts = program("fake-espeak", "#!/bin/sh\ncat > \"$3\"\n");
    let piper = program(
        "fake-piper",
        "#!/bin/sh\ni=0\nwhile IFS= read -r text; do\n  i=$((i+1))\n  printf 'RIFF\\004\\000\\000\\000WAVE%s' \"$text\" > \"$4/$i.wav\"\n  printf '%s\\n' \"$4/$i.wav\"\ndone\n",
    );
    let player = program(
        "fake-player",
        "#!/bin/sh\ncat \"$1\" >> played.txt\nprintf '\\n' >> played.txt\nif [ ! -f playing ]; then touch playing; sleep 20; touch finished-first; fi\n",
    );
    let recorder = program(
        "fake-mic",
        "#!/bin/sh\nprintf '%s\\n' \"$$\" > capture-pid\necho started >> capture-starts\nwhile [ ! -f playing ] || [ ! -f mic-go ]; do sleep .01; done\nif [ ! -f speech-sent ]; then touch speech-sent; cat speech.pcm; fi\nexec sleep 20\n",
    );
    let recognize = program(
        "fake-whisper",
        "#!/bin/sh\ncp \"$4\" recognized.wav\nprintf 'Please pause there.\\n'\n",
    );
    let mut pcm = Vec::new();
    // Trailing silence must outlast the default end-of-speech pause (1200 ms at 16 kHz).
    for (sample, frames) in [(0x0a00_i16, 3_840), (0x2000, 7_680), (0, 24_000)] {
        for _ in 0..frames {
            pcm.extend(sample.to_le_bytes());
        }
    }
    std::fs::write(project.join("speech.pcm"), pcm).unwrap();
    if progress {
        std::fs::write(project.join("mic-go"), []).unwrap();
    }
    let config = env.home.path().join("config.toml");
    let settings = format!(
        "\n[voice.live]\nbarge_in=true\n[voice.stt]\nenabled=true\ncapture='command'\ncapture_command=[{recorder:?}]\nbackend='whisper-cpp'\nwhisper_cpp_program={recognize:?}\nwhisper_cpp_model={model:?}\n[voice.tts]\nbackend={backend:?}\nespeak_program={tts:?}\nplayer=[{player:?}]\npiper_program={piper:?}\npiper_model={model:?}\n",
        model = project.join("speech.pcm"),
    );
    std::fs::write(
        &config,
        std::fs::read_to_string(&config).unwrap() + &settings,
    )
    .unwrap();
    let mut rpc = RpcChild::start_with_companion_kind(&env, &server, "rpc", "conversation");
    assert_eq!(rpc.next()["event"], "ready");
    rpc.send(2, "live_start", json!({"barge_in_events":true}));
    assert_eq!(rpc.result(2)["live"], true);
    if stop.is_none() {
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        std::fs::write(
            project.join("barge.png"),
            STANDARD.decode(VOICE_TEST_PNG).unwrap(),
        )
        .unwrap();
        rpc.send(
            20,
            "live_images",
            json!({"images":[{"id":"barge-image","path":"barge.png"}]}),
        );
        assert_eq!(rpc.result(20)["staged"], 1);
    }
    if let Some(method) = stop {
        rpc.send(3, "live_speak", json!({"text":"First sentence."}));
        assert_eq!(rpc.result(3)["speaking"], true);
        let until = std::time::Instant::now() + Duration::from_secs(5);
        let pid_file = project.join("capture-pid");
        let pid = loop {
            if let Ok(pid) = std::fs::read_to_string(&pid_file)
                && !pid.trim().is_empty()
            {
                break pid;
            }
            assert!(std::time::Instant::now() < until, "monitor didn't begin");
            thread::sleep(Duration::from_millis(10));
        };
        rpc.send(4, method, json!({"muted":true}));
        let (_, mut events) = rpc.result_with_events(4);
        while !events
            .iter()
            .any(|event| event["event"] == "live_speech" && event["speaking"] == false)
        {
            events.push(rpc.next());
        }
        assert!(events.iter().all(|event| event["barge_in_id"].is_null()));
        assert!(
            !Command::new("/bin/kill")
                .args(["-0", pid.trim()])
                .output()
                .unwrap()
                .status
                .success(),
            "{method} left the capture running"
        );
        return;
    }
    rpc.send(3, "send", json!({"text":"Say hello."}));
    let mut heard = false;
    let mut barged = false;
    let mut original_completed = false;
    let mut playback_open = false;
    loop {
        let event = rpc.next();
        assert_ne!(event["id"], "barge-in:1", "unsolicited RPC reply: {event}");
        assert_ne!(event["event"], "live_error", "{event}");
        assert!(event["error"].is_null(), "{event}");
        if !progress
            && !playback_open
            && event["event"] == "live_speech"
            && event["speaking"] == true
        {
            playback_open = true;
            server.release_stalled_response();
        }
        if event["id"] == 3 {
            assert_eq!(event["result"]["interrupted"], false);
            assert_eq!(
                event["result"]["text"],
                if progress {
                    "Queued tail."
                } else {
                    "First sentence. Queued tail."
                }
            );
            if !progress {
                std::fs::write(project.join("mic-go"), []).unwrap();
            }
            original_completed = true;
        }
        if event["event"] == "live_speech" && event["speaking"] == false && !barged {
            assert_eq!(
                event["barge_in_id"],
                1,
                "playback ended without interrupting: {event}; player={:?}, capture={}",
                std::fs::read(project.join("played.txt"))
                    .map(|bytes| String::from_utf8_lossy(&bytes).into_owned()),
                project.join("capture-pid").exists(),
            );
        }
        if event["barge_in_id"] != 1 {
            continue;
        }
        match event["event"].as_str() {
            Some("live_speech") => {
                assert!(!barged);
                assert_eq!(event["speaking"], false);
                assert_eq!(event["cancelled"], true);
                barged = true;
                if progress {
                    assert_eq!(event["phase"], "progress");
                    assert!(!original_completed);
                    server.release_stalled_response();
                }
            }
            Some("live_transcript") => {
                assert!(barged && !heard);
                assert_eq!(event["text"], "Please pause there.");
                assert_eq!(event["image_ids"], json!(["barge-image"]));
                assert_eq!(
                    std::fs::read_to_string(project.join("capture-starts")).unwrap(),
                    "started\n"
                );
                heard = true;
            }
            Some("live_barge_in_done") => {
                assert!(heard && original_completed);
                assert_eq!(event["result"]["transcript"], "Please pause there.");
                assert_eq!(event["result"]["interrupted"], false);
                break;
            }
            _ => {}
        }
    }
    rpc.send(4, "live_stop", json!({}));
    assert_eq!(rpc.result(4)["live"], false);
    assert!(!project.join("finished-first").exists());
    let played = std::fs::read_to_string(project.join("played.txt")).unwrap();
    assert!(played.contains("First sentence."), "{played:?}");
    assert!(!played.contains("Queued tail."), "{played:?}");
    let wav = std::fs::read(project.join("recognized.wav")).unwrap();
    let onset = i16::from_le_bytes(wav[44..46].try_into().unwrap());
    assert!(
        (onset - 0x0a00).abs() <= 1,
        "lost audio before confirmation: {onset}"
    );
    let requests = server.requests.lock();
    let message = requests.last().unwrap()["messages"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|message| {
            message["role"] == "user"
                && message["content"]
                    .to_string()
                    .contains("Please pause there.")
        })
        .expect("the new turn did not send the transcript to the model");
    assert!(message["content"].to_string().contains("image_url"));
}
