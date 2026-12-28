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

fn acp_plan_session(env: &Env, server: &Server, prompt: &str) -> (RpcChild, String) {
    let mut rpc = RpcChild::start_acp(env, server);
    initialize_acp(&mut rpc);
    rpc.send(2, "session/new", session_params(env, None));
    let a = rpc.result(2)["sessionId"].as_str().unwrap().to_owned();
    rpc.send(
        3,
        "session/prompt",
        json!({"sessionId":a,"prompt":[{"type":"text","text":prompt}]}),
    );
    assert_eq!(rpc.result(3)["stopReason"], "end_turn");
    rpc.send(
        4,
        "session/set_mode",
        json!({"sessionId":a,"modeId":"plan"}),
    );
    rpc.result(4);
    (rpc, a)
}

#[test]
fn acp_parked_sessions_restore_their_own_plan_mode_and_history() {
    let env = Env::new();
    let server = Server::new(vec![text("answer from A"), text("answer from B")]);
    let (mut rpc, a) = acp_plan_session(&env, &server, "prompt for A");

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
    let (mut rpc, a) = acp_plan_session(&env, &server, "original prompt");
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
fn moving_an_idle_saved_chat_does_not_wait_for_another_chat_turn() {
    let env = Env::new();
    let destination = tempfile::tempdir().unwrap();
    let target = destination.path().canonicalize().unwrap();
    let server = Server::new(vec![
        text("saved answer"),
        json!({"wait_for_interrupt":true}),
    ]);
    let mut rpc = RpcChild::start(&env, &server);
    rpc.send(1, "hello", json!({"protocol_version":2}));
    rpc.result(1);
    rpc.send(2, "send", json!({"text":"keep this conversation"}));
    rpc.result(2);
    rpc.send(3, "state", json!({}));
    let saved = rpc.result(3)["session_id"].clone();
    rpc.send(4, "new_session", json!({}));
    let active = rpc.result(4)["session_id"].clone();
    rpc.send(5, "send", json!({"text":"hold this turn"}));
    for _ in 0..2 {
        server.wait_for_request(SETTLE).unwrap();
    }
    rpc.send(
        6,
        "move_saved_session",
        json!({"session_id":active,"path":target,"confirm":true}),
    );
    let refused = error_response(&rpc, 6);
    assert_eq!(refused["error"]["code"], "busy", "{refused}");
    rpc.send(
        7,
        "move_saved_session",
        json!({"session_id":saved,"path":target,"confirm":true}),
    );
    assert_eq!(
        rpc.result(7),
        json!({"moved":true,"path":target,"session_id":saved})
    );
    rpc.send(8, "list_sessions", json!({}));
    assert_eq!(listed(&rpc.result(8)), [active.as_str().unwrap()]);
    rpc.send(9, "state", json!({}));
    let state = rpc.result(9);
    assert_eq!(state["session_id"], active);
    assert_eq!(state["busy"], true);
    rpc.send(10, "abort", json!({}));
    rpc.result(10);
    assert_eq!(rpc.result(5)["interrupted"], true);
    rpc.send(1000, "shutdown", json!({}));
    rpc.result(1000);
}

#[test]
fn transcript_operations_complete_while_the_turn_is_held() {
    let env = Env::new();
    let server = Server::new(vec![
        text("first answer"),
        json!({"wait_for_interrupt":true}),
    ]);
    let mut rpc = RpcChild::start(&env, &server);
    rpc.send(1, "hello", json!({"protocol_version":2}));
    rpc.result(1);
    rpc.send(2, "send", json!({"text":"first prompt"}));
    rpc.result(2);
    rpc.send(3, "state", json!({}));
    let session = rpc.result(3)["session_id"].clone();
    rpc.send(
        30,
        "label_session",
        json!({"action":"target","session_id":session}),
    );
    let before = rpc.result(30);
    let entry = before["entry_id"]
        .as_str()
        .expect("saved answer is bookmarkable");
    rpc.send(4, "send", json!({"text":"hold this turn"}));
    for _ in 0..2 {
        server.wait_for_request(SETTLE).unwrap();
    }
    let root = env.project.path();
    for (id, format, path) in [
        (5, "markdown", "in-progress.md"),
        (51, "html", "in-progress.html"),
    ] {
        rpc.send(
            id,
            "export",
            json!({"format":format,"path":path,"session_id":session}),
        );
        assert_eq!(rpc.result(id), json!({"format":format,"path":path}));
        let body = std::fs::read_to_string(root.join(path)).unwrap();
        assert_eq!(
            body.to_ascii_lowercase().contains("<!doctype html>"),
            format == "html"
        );
        for text in ["first prompt", "first answer", "hold this turn"] {
            assert!(body.contains(text), "{format} export is missing {text}");
        }
    }
    rpc.send(
        6,
        "pack_session",
        json!({"path":"in-progress.dialpack","session_id":session}),
    );
    assert_eq!(rpc.result(6)["session_id"], session);
    let imported = Env::new();
    let layout = dial::config::paths::Layout::with_user_dir(
        imported.project.path(),
        imported.home.path().into(),
    )
    .unwrap();
    let report =
        dial::storage::session::pack::unpack_session(&layout, &root.join("in-progress.dialpack"))
            .unwrap();
    assert_eq!(report.session_id, session);
    let archived = std::fs::read_to_string(report.session_path).unwrap();
    for text in ["first prompt", "first answer", "hold this turn"] {
        assert!(archived.contains(text), "packed journal is missing {text}");
    }
    assert!(!archived.contains("before the hold"));
    rpc.send(
        71,
        "label_session",
        json!({"session_id":"not-the-active-session","entry_id":entry,"label":"wrong chat"}),
    );
    assert_eq!(error_response(&rpc, 71)["error"]["code"], "conflict");
    rpc.send(
        7,
        "label_session",
        json!({"session_id":session,"entry_id":entry,"label":"before the hold"}),
    );
    assert_eq!(rpc.result(7)["entry_id"], entry);
    rpc.send(8, "state", json!({}));
    let current = rpc.result(8);
    assert_eq!(current["session_id"], session);
    assert_eq!(current["busy"], true);
    rpc.send(
        80,
        "label_session",
        json!({"action":"target","session_id":session}),
    );
    assert_ne!(rpc.result(80)["entry_id"], entry);
    rpc.send(9, "abort", json!({}));
    rpc.result(9);
    assert_eq!(rpc.result(4)["interrupted"], true);
    rpc.send(10, "session_tree", json!({}));
    let tree = rpc.result(10);
    let labeled = tree["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|node| node["id"] == entry)
        .unwrap();
    assert_eq!(labeled["label"], "before the hold");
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
fn live_start_can_mute_replies_before_the_session_begins() {
    let env = Env::new();
    let server = Server::new(vec![text("A text-only answer.")]);
    let mut rpc = RpcChild::start(&env, &server);
    rpc.send(1, "live_start", json!({"muted":true}));
    assert_eq!(rpc.result(1)["muted"], true);
    rpc.send(2, "send", json!({"text":"Give a short answer"}));
    let (result, events) = rpc.result_with_events(2);
    assert_eq!(result["text"], "A text-only answer.");
    assert!(!events.iter().any(|event| event["event"] == "live_speech"));
    rpc.send(3, "live_start", json!({}));
    assert_eq!(rpc.result(3)["muted"], false);
}

#[test]
fn voice_uses_settings_saved_by_another_rpc_connection() {
    let env = Env::new();
    let server = Server::new(vec![]);
    let mut collab = RpcChild::start(&env, &server);
    let mut settings = RpcChild::start(&env, &server);
    settings.send(1, "set_settings", json!({"scope":"project","values":{
        "voice.live.voice":"fixture-voice", "voice.stt.enabled":false, "voice.tts.lead_in_ms":0, "voice.tts.backend":"piper",
        "voice.tts.piper_program":std::env::current_exe().unwrap()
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
    spoken_error(5, "Piper needs a voice.");
    settings.send(6, "set_settings", json!({"scope":"project","values":{
        "voice.tts.lead_in_ms":0, "voice.tts.backend":"say", "voice.tts.say_program":env.project.path().join("missing-say")
    }}));
    assert_eq!(settings.result(6)["saved"], true);
    spoken_error(7, "macOS say is unavailable");
}

#[cfg(unix)]
impl Env {
    /// Teardown kills only the engine, so its voice children are orphaned. A script that loops must
    /// exit once its parent is gone (`kill -0 "$PPID"`), or it runs until the machine restarts.
    fn voice_program(&self, name: &str, script: &str) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = self.project.path().join(name);
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        path
    }

    fn speech_pcm(&self, segments: &[(i16, usize)]) -> std::path::PathBuf {
        self.write_speech(segments, |sample, _| sample)
    }

    /// Like [`Env::speech_pcm`], but each level is a 200 Hz square wave: the barge-in echo
    /// gate rejects a constant level as hum, as it would mains hum on a real microphone.
    fn voiced_speech_pcm(&self, segments: &[(i16, usize)]) -> std::path::PathBuf {
        self.write_speech(
            segments,
            |sample, i| {
                if (i / 40) % 2 == 0 { sample } else { -sample }
            },
        )
    }

    fn write_speech(
        &self,
        segments: &[(i16, usize)],
        shape: impl Fn(i16, usize) -> i16,
    ) -> std::path::PathBuf {
        let path = self.project.path().join("speech.pcm");
        let mut pcm = Vec::new();
        for &(sample, frames) in segments {
            for i in 0..frames {
                pcm.extend(shape(sample, i).to_le_bytes());
            }
        }
        std::fs::write(&path, pcm).unwrap();
        path
    }

    fn configure_capture(
        &self,
        mic: &std::path::Path,
        stt: &std::path::Path,
        model: &std::path::Path,
        extra: &str,
    ) {
        let config = self.home.path().join("config.toml");
        let settings = format!(
            "\n[voice.stt]\nenabled=true\ncapture='command'\ncapture_command=[{mic:?}]\nbackend='whisper-cpp'\nwhisper_cpp_program={stt:?}\nwhisper_cpp_model={model:?}\n{extra}"
        );
        std::fs::write(
            &config,
            std::fs::read_to_string(&config).unwrap() + &settings,
        )
        .unwrap();
    }
}

#[cfg(unix)]
#[test]
fn a_microphone_test_reports_levels_follows_settings_and_yields_to_voice_mode() {
    let env = Env::new();
    // Every sample is 0x2020: a constant level of about 0.25.
    let mic = env.voice_program(
        "microphone",
        "#!/bin/sh\necho $$ >> recorder-pids\nwhile :; do printf '%3200s' ''; sleep 0.05; done\n",
    );
    let recognizer = env.voice_program("whisper", "#!/bin/sh\nexit 0\n");
    env.configure_capture(&mic, &recognizer, &recognizer, "");
    let server = Server::new(vec![]);
    let mut rpc = RpcChild::start(&env, &server);
    let mut id = 1;
    let mut call = |rpc: &mut RpcChild, action: &str| {
        id += 1;
        rpc.send(id, "mic_test", json!({"action": action}));
        rpc.result(id)
    };
    assert_eq!(call(&mut rpc, "read")["listening"], false);
    assert_eq!(call(&mut rpc, "start")["listening"], true);
    let mut level_near = |rpc: &mut RpcChild, expected: f64| {
        let until = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            let status = call(rpc, "read");
            let level = status["level"].as_f64().unwrap_or_default();
            if (level - expected).abs() < 0.01 {
                assert!(status["threshold"].as_f64().unwrap() > 0.0, "{status}");
                assert!(status["source"].is_string(), "{status}");
                return;
            }
            assert!(std::time::Instant::now() < until, "{status}");
            thread::sleep(Duration::from_millis(30));
        }
    };
    level_near(&mut rpc, 0.25);
    rpc.send(
        500,
        "set_setting",
        json!({"key":"voice.stt.input_volume","value":50,"scope":"global"}),
    );
    rpc.result(500);
    level_near(&mut rpc, 0.125);

    rpc.send(501, "live_start", json!({"listen": true}));
    assert_eq!(rpc.result(501)["listening"], true);
    rpc.send(502, "mic_test", json!({"action": "read"}));
    assert_eq!(rpc.result(502)["listening"], false);
    rpc.send(503, "mic_test", json!({"action": "start"}));
    let refused = loop {
        let event = rpc.next();
        if event["id"] == 503 {
            break event;
        }
    };
    assert!(refused.to_string().contains("in use"), "{refused}");
    // Both test recorders exit; only the session's may remain.
    let pids = std::fs::read_to_string(env.project.path().join("recorder-pids")).unwrap();
    let pids: Vec<_> = pids.lines().map(str::to_owned).collect();
    let until = std::time::Instant::now() + Duration::from_secs(10);
    let alive = |pid: &String| {
        std::process::Command::new("kill")
            .args(["-0", pid])
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap()
            .success()
    };
    while pids[..2].iter().any(alive) {
        assert!(std::time::Instant::now() < until, "a test recorder leaked");
        thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(unix)]
#[test]
fn active_voice_picks_up_speaker_setup_and_reopens_with_the_saved_recognizer() {
    let env = Env::new();
    let project = env.project.path();
    let mic = env.voice_program("microphone", "#!/bin/sh\nexec sleep 60\n");
    let recognizer = env.voice_program("whisper", "#!/bin/sh\nexit 0\n");
    let tts = env.voice_program("espeak", "#!/bin/sh\ncat > \"$3\"\n");
    let player = env.voice_program("player", "#!/bin/sh\ncat \"$1\" > played.txt\n");
    let model = project.join("old-model");
    let new_model = project.join("new-model");
    std::fs::write(&model, b"old").unwrap();
    std::fs::write(&new_model, b"new").unwrap();
    let server = Server::new(vec![text("Spoken with the repaired backend.")]);
    let mut voice = RpcChild::start_with_companion_kind(&env, &server, "rpc", "conversation");
    // Complete the first RPC's database initialization before opening a second connection.
    assert_eq!(voice.next()["event"], "ready");
    let mut setup = RpcChild::start(&env, &server);
    setup.send(1, "set_settings", json!({"scope":"project","values":{
        "voice.stt.enabled":true, "voice.stt.capture":"command", "voice.stt.capture_command":[mic],
        "voice.stt.backend":"whisper-cpp", "voice.stt.whisper_cpp_program":recognizer,
        "voice.stt.whisper_cpp_model":model, "voice.tts.lead_in_ms":0, "voice.tts.backend":"piper"
    }}));
    assert_eq!(setup.result(1)["saved"], true);
    voice.send(1, "live_start", json!({"listen":true,"muted":true}));
    assert_eq!(voice.result(1)["listening"], true);
    setup.send(2, "set_settings", json!({"scope":"project","values":{
        "voice.tts.lead_in_ms":0, "voice.tts.backend":"espeak", "voice.tts.espeak_program":tts, "voice.tts.player":[player]
    }}));
    assert_eq!(setup.result(2)["saved"], true);
    voice.send(2, "live_mute", json!({"muted":false}));
    let (result, events) = voice.result_with_events(2);
    assert_eq!(result["listening"], true);
    assert!(
        !events
            .iter()
            .any(|e| e["event"] == "live_listening" && e["listening"] == false)
    );
    voice.send(3, "send", json!({"text":"Check spoken replies"}));
    let (result, mut events) = voice.result_with_events(3);
    assert_eq!(result["text"], "Spoken with the repaired backend.");
    loop {
        assert!(
            !events.iter().any(|e| e["event"] == "live_error"),
            "{events:?}"
        );
        if events
            .iter()
            .any(|e| e["event"] == "live_speech" && e["speaking"] == false)
        {
            break;
        }
        events.push(voice.next());
    }
    assert_eq!(
        std::fs::read_to_string(project.join("played.txt"))
            .unwrap()
            .trim(),
        "Spoken with the repaired backend."
    );
    voice.send(4, "live_mute", json!({"microphone":false}));
    assert_eq!(voice.result(4)["listening"], false);
    setup.send(
        3,
        "set_settings",
        json!({"scope":"project","values":{"voice.stt.whisper_cpp_model":new_model}}),
    );
    assert_eq!(setup.result(3)["saved"], true);
    std::fs::remove_file(model).unwrap();
    voice.send(5, "live_mute", json!({"microphone":true}));
    assert_eq!(voice.result(5)["listening"], true);
}

#[cfg(unix)]
#[test]
fn live_tts_queues_progress_without_blocking_tools_and_final_waits_for_it() {
    use std::time::Instant;

    let env = Env::new();
    let project = env.project.path();
    let tts = env.voice_program(
        "fake-espeak",
        "#!/bin/sh\ncat > \"$3\"\ncat \"$3\" >> synth.txt\nprintf '\\n' >> synth.txt\n",
    );
    let player = env.voice_program("fake-player", "#!/bin/sh\nif grep -q Checking \"$1\"; then\n  while [ ! -f release-player ]; do kill -0 \"$PPID\" 2>/dev/null || exit 0; sleep 0.05; done\nfi\ncat \"$1\" >> played.txt\nprintf '\\n' >> played.txt\n");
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
        "voice.tts.lead_in_ms":0, "voice.tts.backend":"espeak", "voice.tts.espeak_program":tts, "voice.tts.player":[player]
    }}));
    assert_eq!(rpc.result(1)["saved"], true);
    rpc.send(2, "live_start", json!({"muted":false}));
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
    server.release_stalled_response();
    let (result, turn_events) = rpc.result_with_events(3);
    assert_eq!(result["text"], "All done.");
    events.extend(turn_events);
    // The text reply settles independently of audio. The fake player has not completed
    // the progress line, so no clip may have finished yet.
    assert!(!project.join("played.txt").exists());
    std::fs::write(project.join("release-player"), "").unwrap();
    let queue_drained =
        |event: &Value| event["event"] == "live_speech_queue" && event["delta"] == -1;
    while !events.iter().any(queue_drained) {
        events.push(rpc.next());
    }
    let speech: Vec<_> = events
        .iter()
        .filter(|e| {
            matches!(
                e["event"].as_str(),
                Some("live_speech" | "live_speech_queue")
            )
        })
        .collect();
    assert_eq!(speech.len(), 6, "{speech:?}");
    assert_eq!(speech[0]["delta"], 1);
    assert_eq!(speech[5]["delta"], -1);
    let speech = &speech[1..5];
    assert_eq!(speech[0]["phase"], "progress");
    assert_eq!(speech[1]["phase"], "progress");
    assert_eq!(speech[1]["cancelled"], false);
    assert!(speech[2]["phase"].is_null());
    assert_eq!(speech[2]["speaking"], true);
    // The progress update is one clip, not split at its sentences.
    let spoken = "Checking the files. Found two. Reading both. I’ll report back.\nAll done.\n";
    assert_eq!(
        std::fs::read_to_string(project.join("played.txt")).unwrap(),
        spoken
    );
    assert_eq!(
        std::fs::read_to_string(project.join("synth.txt")).unwrap(),
        spoken
    );

    rpc.send(4, "live_mute", json!({"muted":true}));
    assert_eq!(rpc.result(4)["muted"], true);
    rpc.send(5, "send", json!({"text":"Check again"}));
    let (result, events) = rpc.result_with_events(5);
    assert_eq!(result["text"], "Done while muted.");
    assert!(!events.iter().any(|event| event["event"] == "live_speech"));

    rpc.send(6, "live_start", json!({}));
    let restarted = rpc.result(6);
    assert_eq!(restarted["live"], true);
    assert_eq!(restarted["muted"], true);
    rpc.send(9, "live_mute", json!({"muted":false}));
    assert_eq!(rpc.result(9)["muted"], false);
    std::fs::remove_file(project.join("release-player")).unwrap();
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
fn desktop_speech_offer_follows_speaker_not_microphone_or_worker() {
    let env = Env::new();
    let project = env.project.path();
    let tts = env.voice_program("tts", "#!/bin/sh\ncat > \"$3\"\n");
    let player = env.voice_program("player", "#!/bin/sh\nexit 0\n");
    let recorder = env.voice_program("mic", "#!/bin/sh\nexec sleep 60\n");
    std::fs::write(project.join("notes.txt"), "Notes").unwrap();
    let chat_server = Server::new(vec![
        call("read", json!({"path":"notes.txt"})),
        text("Silent."),
        json!({"reply_after_release":call("read", json!({"path":"notes.txt"}))}),
        text("Speaker only."),
        text("Both on."),
        json!({"reply_after_release":call("read", json!({"path":"notes.txt"}))}),
        text("Mic only."),
        text("Speaker still on."),
    ]);
    let worker_server = Server::new(vec![text("Worker done.")]);
    let mut chat = RpcChild::start_with_companion_kind(&env, &chat_server, "rpc", "chat");
    assert_eq!(chat.next()["event"], "ready");
    chat.send(9, "set_settings", json!({"scope":"project","values":{
        "voice.tts.lead_in_ms":0, "voice.tts.backend":"espeak", "voice.tts.espeak_program":tts, "voice.tts.player":[player],
        "voice.stt.enabled":true, "voice.stt.capture":"command", "voice.stt.capture_command":[recorder],
        "voice.stt.backend":"whisper-cpp", "voice.stt.whisper_cpp_program":player, "voice.stt.whisper_cpp_model":tts
    }}));
    assert_eq!(chat.result(9)["saved"], true);
    chat.send(1, "send", json!({"text":"Default to text"}));
    let (_, events) = chat.result_with_events(1);
    assert!(
        !events
            .iter()
            .any(|e| e["event"] == "live_speech" || e["kind"] == "companion_ack")
    );

    chat.send(2, "live_mute", json!({"muted":false}));
    assert_eq!(chat.result(2)["muted"], false);
    chat.send(3, "send", json!({"text":"Speaker on, mic off"}));
    for _ in 0..3 {
        chat_server
            .wait_for_request(Duration::from_secs(5))
            .unwrap();
    }
    chat.send(10, "live_mute", json!({"muted":true}));
    assert_eq!(chat.result(10)["muted"], true);
    chat_server.release_stalled_response();
    assert_eq!(chat.result(3)["text"], "Speaker only.");
    chat.send(11, "live_mute", json!({"muted":false}));
    assert_eq!(chat.result(11)["muted"], false);
    chat.send(4, "live_start", json!({"listen":true}));
    let started = chat.result(4);
    assert_eq!(
        (started["muted"].as_bool(), started["listening"].as_bool()),
        (Some(false), Some(true))
    );
    chat.send(5, "send", json!({"text":"Speaker and mic both on"}));
    assert_eq!(chat.result(5)["text"], "Both on.");
    chat.send(6, "live_mute", json!({"muted":true}));
    let muted = chat.result(6);
    assert_eq!(
        (muted["muted"].as_bool(), muted["listening"].as_bool()),
        (Some(true), Some(true))
    );
    chat.send(7, "send", json!({"text":"Mic on, speaker off"}));
    for _ in 0..3 {
        chat_server
            .wait_for_request(Duration::from_secs(5))
            .unwrap();
    }
    // Turn the speaker back on without changing the microphone or ending the turn.
    chat.send(8, "live_mute", json!({"muted":false}));
    assert_eq!(chat.result(8)["muted"], false);
    chat_server.release_stalled_response();
    assert_eq!(chat.result(7)["text"], "Mic only.");
    chat.send(12, "live_stop", json!({"keep_playback":true}));
    assert_eq!(chat.result(12)["stopped"], true);
    chat.send(
        13,
        "send",
        json!({"text":"Speaker stays on after stopping the mic"}),
    );
    assert_eq!(chat.result(13)["text"], "Speaker still on.");

    // Opening a voice session explicitly must not grant the model speech in a delegated engine.
    let mut worker = RpcChild::start_with_companion_kind(&env, &worker_server, "rpc", "worker");
    assert_eq!(worker.next()["event"], "ready");
    worker.send(1, "live_start", json!({"muted":false}));
    assert_eq!(worker.result(1)["live"], true);
    worker.send(2, "send", json!({"text":"Do the delegated work"}));
    let (_, events) = worker.result_with_events(2);
    assert!(
        !events
            .iter()
            .any(|e| e["event"] == "live_speech" || e["kind"] == "companion_ack")
    );

    let has_speech = |request: &Value| {
        request["tools"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|tool| matches!(tool["function"]["name"].as_str(), Some("tts" | "speech")))
    };
    let chat_requests = chat_server.requests.lock();
    assert_eq!(
        chat_requests.iter().map(has_speech).collect::<Vec<_>>(),
        [false, false, true, false, true, false, true, true]
    );
    assert!(!has_speech(&worker_server.requests.lock()[0]));
}

// Synthetic microphones exercise RPC lifecycle and routing, not model accuracy.
#[cfg(unix)]
fn install_complete_turn_fixture(env: &Env) {
    use std::os::unix::fs::PermissionsExt;

    let root = env.home.path().join("voice/turn-v3.2");
    std::fs::create_dir_all(root.join("runtime/bin")).unwrap();
    for model in ["turn.onnx", "vad.onnx", "text.onnx", "tokenizer.json"] {
        std::fs::write(root.join(model), []).unwrap();
    }
    let python = root.join("runtime/bin/python");
    std::fs::write(
        &python,
        r#"#!/bin/sh
id=0
while IFS= read -r request; do
    id=$((id+1))
    printf '{"id":%s,"result":0.99}\n' "$id"
done
"#,
    )
    .unwrap();
    std::fs::set_permissions(python, std::fs::Permissions::from_mode(0o700)).unwrap();
}

#[cfg(unix)]
#[test]
fn companion_acknowledges_typed_and_spoken_work_before_tools() {
    let env = Env::new();
    install_complete_turn_fixture(&env);
    let project = env.project.path();
    let tts = env.voice_program("espeak", "#!/bin/sh\ncat > \"$3\"\n");
    let player = env.voice_program(
        "player",
        "#!/bin/sh\ncat \"$1\" >> played.txt\nprintf '\\n' >> played.txt\n",
    );
    let mic = env.voice_program("mic", "#!/bin/sh\ncat speech.pcm\nexec sleep 5\n");
    let stt = env.voice_program("stt", "#!/bin/sh\nprintf 'Read the voice notes.\\n'\n");
    let pcm = env.speech_pcm(&[(0x2000, 12_000), (0, 30_000)]);
    std::fs::write(project.join("notes.txt"), "Notes").unwrap();
    let read = |lead: &str| {
        let mut reply = call("read", json!({"path":"notes.txt"}));
        reply["content"] = json!(lead);
        reply
    };
    let server = Server::new(vec![
        read("I’ll check the typed notes."),
        text("I’ll check the typed notes. The typed notes are ready."),
        read(""),
        text("The voice notes are ready."),
        read("I’ll check silently."),
        text("The muted notes are ready."),
        text("One spoken answer."),
        text(
            "I’ll inspect the schedule.\n```collab\n{\"action\":\"delegate\",\"research\":[\"inspect the schedule\"]}\n```",
        ),
        call(
            "speech",
            json!({"action":"speak","text":"I’ll read your summary."}),
        ),
        read("Another acknowledgment must not be spoken."),
        text("I’ll read your summary. The summary is ready."),
        read("I’ll check the silent typed notes."),
        text("Done in text."),
    ]);
    let mut rpc = RpcChild::start_with_companion_kind(&env, &server, "rpc", "conversation");
    rpc.send(1, "set_settings", json!({"scope":"project","values":{
        "voice.tts.lead_in_ms":0, "voice.tts.backend":"espeak", "voice.tts.espeak_program":tts, "voice.tts.player":[player],
        "voice.stt.enabled":true, "voice.stt.capture":"command", "voice.stt.capture_command":[mic],
        "voice.stt.backend":"whisper-cpp", "voice.stt.whisper_cpp_program":stt, "voice.stt.whisper_cpp_model":pcm
    }}));
    assert_eq!(rpc.result(1)["saved"], true);
    // Typed playback is opt-in even when no microphone session has started.
    rpc.send(14, "live_mute", json!({"muted":false}));
    assert_eq!(rpc.result(14)["muted"], false);

    for (id, method, params, spoken, fragment) in [
        (
            2,
            "send",
            json!({"text":"Read the typed notes"}),
            true,
            Some("typed notes"),
        ),
        (4, "live_listen", json!({}), true, None),
        (6, "live_listen", json!({}), false, Some("silently")),
    ] {
        if id == 4 {
            rpc.send(3, "live_start", json!({}));
            assert_eq!(rpc.result(3)["live"], true);
        }
        if id == 6 {
            rpc.send(5, "live_mute", json!({"muted":true}));
            assert_eq!(rpc.result(5)["muted"], true);
        }
        rpc.send(id, method, params);
        let (_, mut events) = rpc.result_with_events(id);
        let acks: Vec<_> = events
            .iter()
            .enumerate()
            .filter(|(_, e)| e["kind"] == "companion_ack")
            .collect();
        if let Some(fragment) = fragment {
            assert_eq!(acks.len(), 1, "{events:?}");
            let (index, ack) = acks[0];
            assert!(ack["message"].as_str().unwrap().contains(fragment), "{ack}");
            assert_eq!(ack["spoken"], spoken);
            let first_tool = events
                .iter()
                .position(|e| e["event"] == "tool_call")
                .unwrap();
            assert!(index < first_tool, "{events:?}");
        } else {
            assert!(acks.is_empty(), "{events:?}");
        }
        if spoken {
            while !events.iter().any(|e| {
                e["event"] == "live_speech" && e["phase"].is_null() && e["speaking"] == false
            }) {
                events.push(rpc.next());
            }
        } else {
            assert!(!events.iter().any(|e| e["event"] == "live_speech"));
        }
    }
    rpc.send(7, "live_stop", json!({}));
    assert_eq!(rpc.result(7)["live"], false);
    rpc.send(13, "live_mute", json!({"muted":false}));
    assert_eq!(rpc.result(13)["muted"], false);
    rpc.send(8, "send", json!({"text":"Say one thing"}));
    let (_, mut events) = rpc.result_with_events(8);
    assert!(!events.iter().any(|e| e["kind"] == "companion_ack"));
    while !events
        .iter()
        .any(|e| e["event"] == "live_speech" && e["phase"].is_null() && e["speaking"] == false)
    {
        events.push(rpc.next());
    }
    rpc.send(
        9,
        "send",
        json!({"text":"Please delegate a schedule review"}),
    );
    let (handoff, mut events) = rpc.result_with_events(9);
    assert!(
        handoff["text"].as_str().unwrap().contains("```collab"),
        "{handoff}"
    );
    assert_eq!(
        events
            .iter()
            .filter(|e| e["kind"] == "companion_ack")
            .count(),
        1
    );
    while !events
        .iter()
        .any(|e| e["event"] == "live_speech" && e["phase"] == "progress" && e["speaking"] == false)
    {
        events.push(rpc.next());
    }
    rpc.send(10, "send", json!({"text":"Read my summary"}));
    let (_, mut events) = rpc.result_with_events(10);
    let acks: Vec<_> = events
        .iter()
        .filter(|e| e["kind"] == "companion_ack")
        .collect();
    assert_eq!(acks.len(), 1, "{events:?}");
    assert_eq!(acks[0]["message"], "I’ll read your summary.");
    let ack = events
        .iter()
        .position(|e| e["kind"] == "companion_ack")
        .unwrap();
    let tool = events
        .iter()
        .position(|e| e["event"] == "tool_call")
        .unwrap();
    assert!(ack < tool, "{events:?}");
    while !events
        .iter()
        .any(|e| e["event"] == "live_speech" && e["phase"].is_null() && e["speaking"] == false)
    {
        events.push(rpc.next());
    }
    rpc.send(11, "live_mute", json!({"muted":true}));
    assert_eq!(rpc.result(11)["muted"], true);
    rpc.send(12, "send", json!({"text":"Read the silent typed notes"}));
    let (_, events) = rpc.result_with_events(12);
    let acks: Vec<_> = events
        .iter()
        .filter(|e| e["kind"] == "companion_ack")
        .collect();
    assert_eq!(acks.len(), 1, "{events:?}");
    assert_eq!(acks[0]["message"], "I’ll check the silent typed notes.");
    assert_eq!(acks[0]["spoken"], false);
    assert!(!events.iter().any(|e| e["event"] == "live_speech"));
    let requests = server.requests.lock();
    let has_speech = |index: usize| {
        requests[index]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tool| matches!(tool["function"]["name"].as_str(), Some("tts" | "speech")))
    };
    assert!(
        has_speech(0),
        "speaker-on typed Companion turn lacked speech"
    );
    assert!(
        !has_speech(11),
        "speaker-off typed Companion turn offered speech"
    );
    assert_eq!(
        std::fs::read_to_string(project.join("played.txt")).unwrap(),
        "I’ll check the typed notes.\nThe typed notes are ready.\nThe voice notes are ready.\nOne spoken answer.\nI’ll inspect the schedule.\nI’ll read your summary.\nThe summary is ready.\n"
    );
}

/// A reply is synthesized whole once it settles and plays as exactly one clip: no sentence is
/// spoken early while the model is still writing, and the reply is not split at sentences.
#[cfg(unix)]
#[test]
fn live_reply_plays_as_one_clip_once_the_whole_reply_is_ready() {
    let env = Env::new();
    let project = env.project.path();
    let tts = env.voice_program(
        "fake-espeak",
        "#!/bin/sh\nset -eu\ncat > \"$3\"\ncat \"$3\" >> synth.txt\nprintf '\\n' >> synth.txt\n",
    );
    let player = env.voice_program(
        "fake-player",
        "#!/bin/sh\nset -eu\ncat \"$1\" >> played.txt\nprintf '\\n' >> played.txt\n",
    );
    let server = Server::new(vec![json!({"split_after_release":[
        "First sentence. Second", " sentence. Third sentence. Fourth sentence."
    ]})]);
    let mut rpc = RpcChild::start_with_companion_kind(&env, &server, "rpc", "conversation");
    rpc.send(1, "set_settings", json!({"scope":"project","values":{
        "voice.tts.lead_in_ms":0, "voice.tts.backend":"espeak", "voice.tts.espeak_program":tts, "voice.tts.player":[player]
    }}));
    assert_eq!(rpc.result(1)["saved"], true);
    rpc.send(2, "live_start", json!({"muted":false}));
    assert_eq!(rpc.result(2)["live"], true);
    rpc.send(3, "send", json!({"text":"Say four sentences."}));

    // The first sentence has streamed in, but nothing is synthesized until the reply settles.
    loop {
        let event = rpc.next();
        assert_ne!(event["id"], 3, "reply settled before the stall: {event}");
        assert!(
            event["event"] != "live_speech",
            "speech started before the reply settled: {event}"
        );
        if event["event"] == "text" {
            break;
        }
    }
    thread::sleep(Duration::from_millis(300));
    assert!(
        !project.join("synth.txt").exists(),
        "an early sentence was synthesized before the reply settled"
    );
    server.release_stalled_response();
    let (result, mut events) = rpc.result_with_events(3);
    let whole = "First sentence. Second sentence. Third sentence. Fourth sentence.";
    assert_eq!(result["text"], whole);
    while !events
        .iter()
        .any(|e| e["event"] == "live_speech" && e["speaking"] == false)
    {
        events.push(rpc.next());
    }
    let playback: Vec<_> = events
        .iter()
        .filter(|e| e["event"] == "live_playback")
        .collect();
    assert_eq!(playback.len(), 1, "{playback:?}");
    assert_eq!(playback[0]["clip"], 0);
    assert_eq!(playback[0]["reason"], "clip_end");
    let speech = events
        .iter()
        .filter(|e| e["event"] == "live_speech")
        .count();
    assert_eq!(speech, 2, "{events:?}");
    let clip = format!("{whole}\n");
    assert_eq!(
        std::fs::read_to_string(project.join("synth.txt")).unwrap(),
        clip
    );
    assert_eq!(
        std::fs::read_to_string(project.join("played.txt")).unwrap(),
        clip
    );

    // Worker announcements use explicit read-aloud: also one clip and one event pair.
    for name in ["synth.txt", "played.txt"] {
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
    let ours = |name: &str| -> Vec<&Value> {
        events
            .iter()
            .filter(|e| e["speech_request_id"] == 4 && e["event"] == name)
            .collect()
    };
    let speech = ours("live_speech");
    assert_eq!(speech.len(), 2, "{speech:?}");
    assert_eq!(speech[0]["speaking"], true);
    assert_eq!(speech[1]["cancelled"], false);
    let playback = ours("live_playback");
    assert_eq!(playback.len(), 1, "{playback:?}");
    assert_eq!(playback[0]["clip"], 0);
    assert_eq!(
        std::fs::read_to_string(project.join("synth.txt")).unwrap(),
        clip
    );
    assert_eq!(
        std::fs::read_to_string(project.join("played.txt")).unwrap(),
        clip
    );
}

#[cfg(unix)]
#[test]
fn companion_uses_separate_models_and_speaks_the_settled_reply_as_one_clip() {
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
    let tts = env.voice_program(
        "fake-espeak",
        "#!/bin/sh\ncat > \"$3\"\ncat \"$3\" >> spoken.txt\nprintf '\\n' >> spoken.txt\n",
    );
    let player = env.voice_program("fake-player", "#!/bin/sh\nexit 0\n");
    let mut worker = RpcChild::start_with_companion_kind(&env, &worker_server, "rpc", "worker");
    assert_eq!(worker.next()["event"], "ready");
    worker.send(1, "send", json!({"text":"Run the task"}));
    worker_server
        .wait_for_request(Duration::from_secs(5))
        .unwrap();
    let mut chat = RpcChild::start_with_companion_kind(&env, &server, "rpc", "conversation");
    assert_eq!(chat.next()["event"], "ready");
    chat.send(1, "set_settings", json!({"scope":"project","values":{
        "voice.tts.lead_in_ms":0, "voice.tts.backend":"espeak", "voice.tts.espeak_program":tts, "voice.tts.player":[player]
    }}));
    assert_eq!(chat.result(1)["saved"], true);
    chat.send(2, "live_start", json!({"muted":false}));
    assert_eq!(chat.result(2)["live"], true);
    chat.send(
        3,
        "send",
        json!({"text":"Hello", "client_context":{"collab_mode":true}}),
    );
    // The first sentence streams in while the provider is blocked; nothing is spoken yet.
    loop {
        let event = chat.next();
        assert_ne!(
            event["id"], 3,
            "final reply settled before the stall: {event}"
        );
        assert!(
            event["event"] != "live_speech",
            "speech started before the reply settled: {event}"
        );
        if event["event"] == "text" {
            break;
        }
    }
    let spoken = env.project.path().join("spoken.txt");
    thread::sleep(Duration::from_millis(300));
    assert!(!spoken.exists(), "an early sentence was spoken");
    // Stopping audio does not abort the model's in-flight answer, and the reply stays silent.
    chat.send(4, "live_stop", json!({}));
    let (stopped, _) = chat.result_with_events(4);
    assert_eq!(stopped["live"], false);
    server.release_stalled_response();
    let (result, events) = chat.result_with_events(3);
    assert!(
        events.iter().all(|event| event["event"] != "live_playback"),
        "{events:?}"
    );
    assert_eq!(result["interrupted"], false);
    assert!(
        result["text"]
            .as_str()
            .unwrap()
            .starts_with("First sentence. Later sentence.")
    );
    assert!(!spoken.exists(), "a stopped reply was spoken");

    // A subsequent reply gets one playback pair and one clip for the whole reply, even while
    // the worker remains blocked in its own session.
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
    let playback: Vec<_> = events
        .iter()
        .filter(|event| event["event"] == "live_playback")
        .collect();
    assert_eq!(playback.len(), 1, "{playback:?}");
    assert_eq!(playback[0]["clip"], 0);
    assert_eq!(
        std::fs::read_to_string(spoken).unwrap(),
        "Another sentence. Last sentence.\n"
    );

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

#[cfg(unix)]
#[test]
fn a_prompt_rejected_by_a_hook_is_not_reported_as_recorded() {
    let env = Env::new();
    let config = env.home.path().join("config.toml");
    let mut settings = std::fs::read_to_string(&config).unwrap();
    settings.push_str(
        r#"
[[hooks]]
event = "user_prompt_submit"
command = ["sh", "-c", "printf '%s' '{\"decision\":\"block\",\"reason\":\"fixture policy\"}'"]
"#,
    );
    std::fs::write(&config, settings).unwrap();
    let server = Server::new(vec![]);
    let mut rpc = RpcChild::start(&env, &server);
    rpc.send(1, "send", json!({"text":"blocked prompt"}));
    let mut names = Vec::new();
    let reply = loop {
        let event = rpc.next();
        if event["id"] == 1 {
            break event;
        }
        names.extend(event["event"].as_str().map(str::to_owned));
    };
    assert!(
        reply["error"].to_string().contains("fixture policy"),
        "{reply}"
    );
    assert!(names.iter().any(|name| name == "run_started"), "{names:?}");
    assert!(
        !names.iter().any(|name| name == "prompt_recorded"),
        "{names:?}"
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
    let recorded: Vec<_> = events
        .iter()
        .filter(|event| event["event"] == "prompt_recorded")
        .collect();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0]["request_id"], 1);
    assert!(start["seq"].as_u64() < recorded[0]["seq"].as_u64());
    assert!(recorded[0]["seq"].as_u64() < terminal["seq"].as_u64());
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
fn memory_diagnosis_reports_status_without_a_diagnostic_backend() {
    for backend in ["off", "provenance"] {
        let env = Env::new();
        let config = env.home.path().join("config.toml");
        let mut settings = std::fs::read_to_string(&config).unwrap();
        settings.push_str(&format!("[memory]\nbackend = '{backend}'\n"));
        std::fs::write(config, settings).unwrap();
        let server = Server::new(vec![]);
        let mut rpc = RpcChild::start(&env, &server);
        rpc.send(1, "memory", json!({"command":"status"}));
        let status = rpc.result(1);
        assert_eq!(status["backend"], backend, "{status}");
        rpc.send(2, "memory", json!({"command":"diagnose"}));
        assert_eq!(rpc.result(2), status);
        rpc.send(1000, "shutdown", json!({}));
        rpc.result(1000);
    }
}

#[cfg(unix)]
#[test]
fn job_controls_reach_only_the_listed_process() {
    let env = Env::new();
    let config = env.home.path().join("config.toml");
    let settings = std::fs::read_to_string(&config).unwrap();
    std::fs::write(
        config,
        settings.replace("integrations = []", "integrations = ['bg']"),
    )
    .unwrap();
    let server = Server::new(vec![
        call("tools", json!({"action":"load","names":["bg"]})),
        call(
            "jobs",
            json!({"action":"start","name":"reader","stdin":true,
                "command":"while read -r line; do echo \"got:$line\"; done"}),
        ),
        text("started"),
    ]);
    let mut rpc = RpcChild::start(&env, &server);
    // Coded refusals need the version 2 protocol.
    rpc.send(900, "hello", json!({"protocol_version":2}));
    rpc.result(900);
    rpc.send(1, "send", json!({"text":"start the reader"}));
    rpc.result(1);
    rpc.send(2, "list_jobs", json!({}));
    let listed = rpc.result(2);
    let job = &listed["jobs"][0];
    assert_eq!(job["name"], "reader", "{listed}");
    assert_eq!(job["stdin"], true, "{listed}");
    let instance = job["instance"].as_str().unwrap().to_owned();
    let other = (instance.parse::<u64>().unwrap() + 1).to_string();

    rpc.send(
        3,
        "send_job_input",
        json!({"name":"reader","instance":other,"text":"wrong","enter":true}),
    );
    assert_eq!(error_response(&rpc, 3)["error"]["code"], "conflict");
    rpc.send(
        4,
        "send_job_input",
        json!({"name":"reader","instance":instance,"text":"hello","enter":true}),
    );
    assert_eq!(rpc.result(4)["written"], 6);

    let deadline = std::time::Instant::now() + SETTLE;
    let mut id = 5;
    let output = loop {
        rpc.send(id, "list_jobs", json!({"output":true}));
        let output = rpc.result(id)["jobs"][0]["output"].to_string();
        id += 1;
        if output.contains("got:hello") {
            break output;
        }
        assert!(std::time::Instant::now() < deadline, "{output}");
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    assert!(!output.contains("got:wrong"), "{output}");

    rpc.send(id, "stop_job", json!({"name":"reader","instance":instance}));
    assert_eq!(rpc.result(id)["name"], "reader");
    loop {
        id += 1;
        rpc.send(id, "list_jobs", json!({}));
        let jobs = rpc.result(id);
        if jobs["jobs"]
            .as_array()
            .unwrap()
            .iter()
            .all(|job| job["running"] == false)
        {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "{jobs}");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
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

    let env = Env::new();
    install_complete_turn_fixture(&env);
    let server = Server::new(vec![text("Seen"), text("Okay"), text("Okay")]);
    let project = env.project.path();
    let mic = env.voice_program("mic", "#!/bin/sh\ncat speech.pcm\nexec sleep 5\n");
    let stt = env.voice_program(
        "stt",
        "#!/bin/sh\nif [ ! -f blank ]; then printf 'Describe the input.\\n'; fi\n",
    );
    let model = env.speech_pcm(&[(0x2000, 12_000), (0, 30_000)]);
    env.configure_capture(&mic, &stt, &model, "");
    std::fs::write(
        project.join("input.png"),
        STANDARD.decode(VOICE_TEST_PNG).unwrap(),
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
        server.requests.lock()[0]["messages"]
            .to_string()
            .contains("Answer briefly."),
        "live instructions were lost"
    );
    rpc.send(4, "live_listen", json!({}));
    assert_eq!(rpc.result(4)["transcript"], "Describe the input.");
    assert!(
        !prompt().contains("image_url"),
        "an explicit image leaked into the next user message"
    );
    rpc.send(30, "state", json!({}));
    let session = rpc.result(30)["session_id"].clone();
    rpc.send(31, "session_messages", json!({"session_id":session}));
    let saved = rpc.result(31)["messages"].to_string();
    assert_eq!(saved.matches("Describe the input.").count(), 2);
    assert!(!saved.contains("Answer briefly."));
    assert!(!content.contains("Answer briefly."));
    assert!(!prompt().contains("Answer briefly."));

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
fn named_companion_wake_releases_the_source_recorder_without_sending_a_turn() {
    let env = Env::new();
    install_complete_turn_fixture(&env);
    let server = Server::new(vec![]);
    let project = env.project.path();
    let mic = env.voice_program(
        "wake-mic",
        "#!/bin/sh\necho $$ > recorder-pid\ncat speech.pcm\nexec sleep 20\n",
    );
    let stt = env.voice_program(
        "wake-stt",
        "#!/bin/sh\nprintf 'Hey Release Notes, show the log\\n'\n",
    );
    let model = env.speech_pcm(&[(0x2000, 12_000), (0, 32_000)]);
    env.configure_capture(&mic, &stt, &model, "");
    let mut rpc = RpcChild::start_transport(&env, &server, "rpc");
    let ready = rpc.next();
    assert_eq!(ready["features"]["live_wake_chats"], true);
    rpc.send(
        1,
        "live_start",
        json!({"listen":true,"wake_word":true,"wake_chats":[
            {"id":"2","title":"Release Notes"}
        ]}),
    );
    let mut woke = false;
    let mut started = false;
    loop {
        let frame = rpc.next();
        match frame["event"].as_str() {
            Some("live_wake") => {
                assert!(!woke);
                assert_eq!(frame["session_id"], ready["session_id"]);
                assert_eq!(frame["chat_id"], "2");
                assert_eq!(frame["text"], "show the log");
                woke = true;
                rpc.send(2, "live_stop", json!({"keep_playback":true}));
            }
            Some("live_utterance" | "live_transcript") => panic!("source accepted speech: {frame}"),
            _ if frame["id"] == 1 => {
                assert_eq!(frame["result"]["listening"], true, "{frame}");
                started = true;
            }
            _ if frame["id"] == 2 => {
                assert!(woke && started);
                assert_eq!(frame["result"]["capture_released"], true, "{frame}");
                break;
            }
            _ => {}
        }
    }
    let pid = std::fs::read_to_string(project.join("recorder-pid")).unwrap();
    assert!(
        !std::process::Command::new("sh")
            .args(["-c", "kill -0 \"$1\" 2>/dev/null", "pid", pid.trim()])
            .status()
            .unwrap()
            .success()
    );
    assert!(server.requests.lock().is_empty());
}

#[cfg(unix)]
#[test]
fn live_identity_switches_without_reopening_the_microphone() {
    let env = Env::new();
    install_complete_turn_fixture(&env);
    let server = Server::new(vec![text("Acknowledged."); 6]);
    let project = env.project.path();
    let mic = env.voice_program(
        "identity-mic",
        "#!/bin/sh\necho opened >> capture-starts\nfor n in 1 2 3 4 5 6; do\n  until [ -f speak-$n ]; do kill -0 \"$PPID\" 2>/dev/null || exit 0; sleep .02; done\n  cat speech.pcm\ndone\nexec sleep 20\n",
    );
    let stt = env.voice_program("identity-stt", "#!/bin/sh\nexec cat transcript.txt\n");
    let model = env.speech_pcm(&[(0x2000, 12_000), (0, 32_000)]);
    env.configure_capture(&mic, &stt, &model, "");

    let mut rpc = RpcChild::start_transport(&env, &server, "rpc");
    let ready = rpc.next();
    assert_eq!(ready["event"], "ready");
    assert!(
        ready["methods"]
            .as_array()
            .unwrap()
            .contains(&json!("live_identity"))
    );
    assert_eq!(ready["features"]["live_identity_address"], true);
    let session = ready["session_id"].as_str().unwrap();
    rpc.send(
        1,
        "live_start",
        json!({"listen":true,"muted":true,"resolve_voice_identity":true,
        "identity_context":{"id":"atlas","name":"Atlas","agents_md":"Use atlas-alignment."}}),
    );
    assert_eq!(rpc.result(1)["listening"], true);
    let speak =
        |rpc: &mut RpcChild, number: u64, heard, name, mut lookup: Option<(&str, Value)>| {
            std::fs::write(project.join("transcript.txt"), heard).unwrap();
            std::fs::write(project.join(format!("speak-{number}")), []).unwrap();
            let reply_id = 10 + number;
            let mut awaiting_reply = false;
            let mut accepted = None;
            let mut done = false;
            while !done || awaiting_reply {
                let event = rpc.next();
                match event["event"].as_str() {
                    Some("live_identity_address") => {
                        assert!(accepted.is_none(), "lookup came after transcript admission");
                        assert_eq!(event["session_id"], session);
                        let (address, identity) =
                            lookup.take().expect("unexpected Identity lookup");
                        assert_eq!(event["address"], address);
                        let call_id = event["call_id"].as_str().unwrap();
                        rpc.send(
                            reply_id,
                            "host_tool_result",
                            json!({"call_id":call_id,
                        "output":json!({"identity_context":identity}).to_string()}),
                        );
                        awaiting_reply = true;
                    }
                    Some("live_transcript") => {
                        assert!(
                            lookup.is_none(),
                            "expected an Identity lookup before admission"
                        );
                        assert_eq!(event["text"], heard);
                        assert_eq!(event["identity_name"], name);
                        let utterance = event["utterance_id"].as_u64().unwrap();
                        assert!(accepted.replace(utterance).is_none());
                    }
                    Some("live_turn_done") => {
                        assert!(event.get("result").is_some(), "{event}");
                        assert_eq!(event["utterance_id"].as_u64(), accepted);
                        assert!(accepted.is_some());
                        done = true;
                    }
                    _ if event["id"] == reply_id => {
                        assert_eq!(event["result"]["received"], true, "{event}");
                        awaiting_reply = false;
                    }
                    _ => {}
                }
            }
        };
    let unaddressed = "Identify this turn.";
    let addressed = "Hey Vega, Identify this turn.";
    let unknown = "Hey Unknown, Identify this turn.";
    speak(&mut rpc, 1, unaddressed, "Atlas", None);
    speak(
        &mut rpc,
        2,
        addressed,
        "Vega",
        Some((
            "Vega, Identify this turn.",
            json!({"id":"vega","name":"Vega","agents_md":"Use vega-alignment."}),
        )),
    );
    speak(&mut rpc, 3, unaddressed, "Atlas", None);
    rpc.send(
        2,
        "live_identity",
        json!({"identity_context":{
        "id":"orion","name":"Orion","agents_md":"Use orion-alignment."}}),
    );
    assert_eq!(rpc.result(2)["updated"], true);
    speak(&mut rpc, 4, unaddressed, "Orion", None);
    speak(
        &mut rpc,
        5,
        unknown,
        "Orion",
        Some(("Unknown, Identify this turn.", Value::Null)),
    );
    rpc.send(3, "live_identity", json!({"identity_context":null}));
    assert_eq!(rpc.result(3)["updated"], true);
    speak(&mut rpc, 6, unaddressed, "Dial", None);
    rpc.send(4, "live_stop", json!({}));
    rpc.result(4);
    rpc.send(5, "session_messages", json!({"session_id":session}));
    let saved = rpc.result(5);
    let names: Vec<_> = saved["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|message| message["dial_identity_name"].as_str())
        .collect();
    assert_eq!(names, ["Atlas", "Vega", "Atlas", "Orion", "Orion", "Dial"]);

    assert_eq!(
        std::fs::read_to_string(project.join("capture-starts")).unwrap(),
        "opened\n"
    );
    let requests = server.requests.lock();
    let prompts: Vec<_> = requests
        .iter()
        .filter_map(|request| {
            let messages = request["messages"].as_array()?;
            // The provider can receive synthetic user context after the actual utterance.
            let spoken = messages
                .iter()
                .rev()
                .filter(|m| m["role"] == "user")
                .map(|m| m["content"].to_string())
                .find(|content| content.contains(unaddressed))?;
            Some((spoken, request["messages"].to_string()))
        })
        .collect();
    let expected = [
        (unaddressed, Some("atlas-alignment")),
        (addressed, Some("vega-alignment")),
        (unaddressed, Some("atlas-alignment")),
        (unaddressed, Some("orion-alignment")),
        (unknown, Some("orion-alignment")),
        (unaddressed, None),
    ];
    assert_eq!(prompts.len(), expected.len());
    for ((spoken, messages), (heard, alignment)) in prompts.iter().zip(expected) {
        assert!(
            spoken.contains(heard),
            "provider did not receive {heard:?}: {spoken}"
        );
        for marker in ["atlas-alignment", "vega-alignment", "orion-alignment"] {
            assert_eq!(
                messages.contains(marker),
                alignment == Some(marker),
                "{heard}: {marker}"
            );
        }
    }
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

/// The session microphone closes on mute and stop; abort stops the reply but keeps listening.
#[cfg(unix)]
#[test]
fn live_session_microphone_closes_on_mute_and_stop_but_not_on_abort() {
    for method in ["live_mute", "live_stop", "abort"] {
        barge_in_sentence_queue("espeak", Some(method), false);
    }
}

#[cfg(unix)]
fn barge_in_sentence_queue(backend: &str, stop: Option<&str>, progress: bool) {
    let env = Env::new();
    install_complete_turn_fixture(&env);
    // Over-provision ordinary replies; an auxiliary request (e.g. a title) must not
    // make this test depend on which scripted reply the new voice turn receives.
    let mut replies = if progress {
        vec![
            call("speech", json!({"action":"speak","text":"First sentence."})),
            json!({"reply_after_release": text("Queued tail.")}),
        ]
    } else {
        vec![text("First sentence. Queued tail.")]
    };
    replies.extend([
        text("Acknowledged."),
        text("Acknowledged."),
        text("Acknowledged."),
    ]);
    let server = Server::new(replies);
    let project = env.project.path();
    // The player emits no sound in this test; give the live gate a real silent PCM
    // clip, with the synthesized words appended for the player's ordering assertions.
    let reference = dial::voice::wav::encode_pcm16(&[0.0; 16_000], 16_000);
    std::fs::write(project.join("reference.wav"), &reference).unwrap();
    let tts = env.voice_program(
        "fake-espeak",
        "#!/bin/sh\n{ cat reference.wav; cat; } > \"$3\"\n",
    );
    let piper = env.voice_program(
        "fake-piper",
        "#!/bin/sh\ni=0\nwhile IFS= read -r text; do\n  i=$((i+1))\n  { cat reference.wav; printf '%s' \"$text\"; } > \"$4/$i.wav\"\n  printf '%s\\n' \"$4/$i.wav\"\ndone\n",
    );
    let player_script = format!(
        "#!/bin/sh\ntail -c +{} \"$1\" >> played.txt\nprintf '\\n' >> played.txt\nif [ ! -f playing ]; then touch playing; sleep 20; touch finished-first; fi\n",
        reference.len() + 1
    );
    let player = env.voice_program("fake-player", &player_script);
    // A real microphone keeps delivering (silent) samples; the live stall detector closes a
    // capture that goes quiet for five seconds. Like a real recorder, stop once nothing reads the
    // samples: the test kills the engine with the session microphone still open.
    let recorder = env.voice_program(
        "fake-mic",
        "#!/bin/sh\nprintf '%s\\n' \"$$\" > capture-pid\necho started >> capture-starts\nsilence() { kill -0 \"$PPID\" 2>/dev/null || exit 0; head -c 320 /dev/zero || exit 0; sleep .01; }\nwhile [ ! -f playing ] || [ ! -f mic-go ]; do silence; done\nif [ ! -f speech-sent ]; then touch speech-sent; sleep .12; cat speech.pcm; fi\nwhile :; do silence; done\n",
    );
    let recognize = env.voice_program(
        "fake-whisper",
        "#!/bin/sh\ncp \"$4\" recognized.wav\nprintf 'Please pause there.\\n'\n",
    );
    let model = env.voiced_speech_pcm(&[(0x0a00_i16, 3_840), (0x2000, 7_680), (0, 32_000)]);
    if progress {
        std::fs::write(project.join("mic-go"), []).unwrap();
    }
    let settings = format!(
        "\n[voice.live]\nbarge_in=true\n[voice.tts]\nlead_in_ms=0\nbackend={backend:?}\nespeak_program={tts:?}\nplayer=[{player:?}]\npiper_program={piper:?}\npiper_model={model:?}\n",
    );
    std::fs::write(
        project.join("speech.pcm.json"),
        r#"{"audio":{"sample_rate":16000},"phoneme_id_map":{}}"#,
    )
    .unwrap();
    env.configure_capture(&recorder, &recognize, &model, &settings);
    let mut rpc = RpcChild::start_with_companion_kind(&env, &server, "rpc", "conversation");
    assert_eq!(rpc.next()["event"], "ready");
    rpc.send(2, "live_start", json!({"listen":true,"muted":false}));
    let started = rpc.result(2);
    assert_eq!(started["muted"], false);
    assert_eq!(
        (&started["live"], &started["listening"]),
        (&json!(true), &json!(true))
    );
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
            assert!(
                std::time::Instant::now() < until,
                "the session microphone did not open"
            );
            thread::sleep(Duration::from_millis(10));
        };
        rpc.send(4, method, json!({"muted":true,"microphone":false}));
        let (_, mut events) = rpc.result_with_events(4);
        while !events
            .iter()
            .any(|event| event["event"] == "live_speech" && event["speaking"] == false)
        {
            events.push(rpc.next());
        }
        assert!(
            events
                .iter()
                .all(|event| event["event"] != "live_speech" || event["talk_over"].is_null())
        );
        let running = || {
            Command::new("/bin/kill")
                .args(["-0", pid.trim()])
                .output()
                .unwrap()
                .status
                .success()
        };
        let until = std::time::Instant::now() + Duration::from_secs(5);
        if method == "abort" {
            // Abort stops work and audio, not the session microphone.
            thread::sleep(Duration::from_millis(300));
            assert!(running(), "abort closed the session microphone");
        } else {
            while running() {
                assert!(
                    std::time::Instant::now() < until,
                    "{method} left the capture running"
                );
                thread::sleep(Duration::from_millis(20));
            }
        }
        return;
    }
    rpc.send(3, "send", json!({"text":"Say hello."}));
    let mut heard = false;
    let mut barged = false;
    let mut steered = false;
    let mut original_completed = false;
    loop {
        let event = rpc.next();
        assert_ne!(event["id"], "utterance:1", "unsolicited RPC reply: {event}");
        // A side reply may fail against the scripted provider; the turn must not.
        assert!(
            event["event"] != "live_error" || event["phase"] == "side_reply",
            "{event}"
        );
        assert!(event["error"].is_null(), "{event}");
        if event["id"] == 3 {
            assert_eq!(event["result"]["interrupted"], false);
            if progress {
                // Speech over the progress update steered the turn instead of aborting it:
                // the turn read the words at its next model request and answered again.
                assert!(steered, "the turn ended before it was steered: {event}");
                assert_eq!(event["result"]["text"], "Acknowledged.");
                break;
            }
            assert_eq!(event["result"]["text"], "First sentence. Queued tail.");
            std::fs::write(project.join("mic-go"), []).unwrap();
            original_completed = true;
        }
        if event["event"] == "live_speech" && event["speaking"] == false && !barged {
            assert_eq!(
                event["talk_over"],
                true,
                "playback ended without interrupting: {event}; player={:?}, capture={}",
                std::fs::read(project.join("played.txt"))
                    .map(|bytes| String::from_utf8_lossy(&bytes).into_owned()),
                project.join("capture-pid").exists(),
            );
        }
        if event["utterance_id"] != 1 && event["talk_over"] != true {
            continue;
        }
        match event["event"].as_str() {
            Some("live_speech") if !barged => {
                assert_eq!(event["speaking"], false);
                assert_eq!(event["cancelled"], true);
                barged = true;
                if progress {
                    assert_eq!(event["phase"], "progress");
                }
            }
            Some("live_utterance") if progress => {
                // Heard while the turn still waits on the model: handed to that turn.
                assert!(!steered);
                assert_eq!(event["steered"], true, "{event}");
                assert_eq!(event["queued"], false);
                assert_eq!(event["text"], "Please pause there.");
                steered = true;
                server.release_stalled_response();
            }
            Some("live_transcript") => {
                assert!(
                    !progress,
                    "steering never becomes a turn of its own: {event}"
                );
                assert!(barged && !heard);
                assert_eq!(event["text"], "Please pause there.");
                assert_eq!(event["image_ids"], json!(["barge-image"]));
                assert_eq!(
                    std::fs::read_to_string(project.join("capture-starts")).unwrap(),
                    "started\n"
                );
                heard = true;
            }
            Some("live_turn_done") => {
                assert!(
                    !progress,
                    "steering never becomes a turn of its own: {event}"
                );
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
    if !progress {
        // The reply was final when the user talked over it: cut and never replayed.
        assert!(played.matches("Queued tail.").count() <= 1, "{played:?}");
    }
    let wav = std::fs::read(project.join("recognized.wav")).unwrap();
    // The recording may begin with the microphone's silent pre-roll; the first sound must be
    // the quiet lead-in, not the louder segment after it.
    let onset = wav[44..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&pair| i16::from_le_bytes(pair))
        .find(|&sample| sample != 0)
        .unwrap_or(0);
    assert!(
        (onset - 0x0a00).abs() <= 1,
        "lost audio before confirmation: {onset}"
    );
    let requests = server.requests.lock();
    let message = requests
        .iter()
        .rev()
        .flat_map(|request| request["messages"].as_array().into_iter().flatten().rev())
        .find(|message| {
            message["role"] == "user"
                && message["content"]
                    .to_string()
                    .contains("Please pause there.")
                && !message["content"].to_string().contains("on a voice call")
        })
        .expect("the transcript did not reach the turn's model");
    if !progress {
        assert!(message["content"].to_string().contains("image_url"));
    }
}

/// The session microphone stays open while a voice turn runs. Speech heard mid-tool shows at
/// once as a user message, gets a short spoken side reply from the model, and steers the
/// running turn: the tool finishes, the next model request carries the words, and the turn's
/// own final reply still plays after. Nothing is aborted or queued as a turn of its own.
#[cfg(unix)]
#[test]
fn speech_during_a_tool_gets_a_side_reply_and_steers_the_running_turn() {
    let env = Env::new();
    install_complete_turn_fixture(&env);
    let server = Server::new(vec![
        call(
            "bash",
            json!({"command":"n=0; while [ ! -f tool-go ]; do [ -f fake-mic ] && [ $n -lt 800 ] || exit 1; n=$((n+1)); sleep .05; done; echo built"}),
        ),
        json!({"when_request_contains":"on a voice call",
            "reply": text("Sure, I'll run the tests once the build finishes. Hang on. Extra sentence.")}),
        json!({"when_request_contains":"And check the tests too.",
            "reply": text("The build passed, and the tests pass too.")}),
        text("Acknowledged."),
        text("Acknowledged."),
    ]);
    let project = env.project.path();
    let tts = env.voice_program("fake-espeak", "#!/bin/sh\ncat > \"$3\"\n");
    let player = env.voice_program(
        "fake-player",
        "#!/bin/sh\ncat \"$1\" >> played.txt\nprintf '\\n' >> played.txt\n",
    );
    // Speech reaches the microphone only once the test allows it, and only once.
    let recorder = env.voice_program(
        "fake-mic",
        // The engine may die before opening the gate. Stop on fixture removal, and
        // bound even a stranded fixture beyond the test's 30-second deadline. Stream silence
        // throughout: Dial closes a microphone that delivers no samples for five seconds.
        "#!/bin/sh\nn=0\nsilence() { [ -f \"$0\" ] && [ $n -lt 1600 ] || exit 0; n=$((n+1)); head -c 1600 /dev/zero || exit 0; sleep .05; }\nwhile [ ! -f mic-go ]; do silence; done\nsleep .5\nif [ ! -f speech-sent ]; then touch speech-sent; cat speech.pcm; fi\nwhile :; do silence; done\n",
    );
    let recognize = env.voice_program(
        "fake-whisper",
        "#!/bin/sh\n# Only recognize audio that contains both phrases and the pause between them.\ntest \"$(wc -c < \"$4\")\" -gt 80000 || exit 1\nprintf 'And check the tests too.\\n'\n",
    );
    // A mid-sentence pause must not route half the request to the running turn.
    let model = env.speech_pcm(&[
        (0_i16, 8_000),
        (0x0600, 8_000),
        (0, 24_000),
        (0x0500, 8_000),
        (0, 32_000),
    ]);
    let settings = format!(
        "\n[voice.live]\nbarge_in=true\n[voice.tts]\nlead_in_ms=0\nbackend='espeak'\nespeak_program={tts:?}\nplayer=[{player:?}]\n",
    );
    env.configure_capture(&recorder, &recognize, &model, &settings);
    let mut rpc = RpcChild::start_with_companion_kind(&env, &server, "rpc", "conversation");
    assert_eq!(rpc.next()["event"], "ready");
    rpc.send(2, "live_start", json!({"listen":true,"muted":false}));
    assert_eq!(rpc.result(2)["live"], true);
    rpc.send(3, "send", json!({"text":"Check the build."}));
    let mut approvals = 100;
    let (mut tool_started, mut steered, mut side_reply) = (false, false, false);
    let (mut tool_done, mut answered) = (false, false);
    let mut seq = 0;
    let mut final_played = false;
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while !answered || !final_played {
        let event = deadline.checked_duration_since(std::time::Instant::now())
            .and_then(|remaining| rpc.events.recv_timeout(remaining).ok())
            .unwrap_or_else(|| panic!("voice turn did not settle; tool started={tool_started}, steered={steered}, side reply={side_reply}, tool done={tool_done}, answered={answered}, final played={final_played}"));
        assert!(event["error"].is_null(), "{event}");
        assert_ne!(event["event"], "live_error", "{event}");
        if let Some(next) = event["seq"].as_u64() {
            assert!(next > seq, "events out of order: {event}");
            seq = next;
        }
        assert!(
            event["event"] != "live_listening" || event["listening"] == true,
            "the microphone closed: {event}"
        );
        match event["event"].as_str() {
            Some("approval") => {
                approvals += 1;
                rpc.send(
                    approvals,
                    "approve",
                    json!({"approval_id":event["approval_id"],"decision":"allow"}),
                );
            }
            Some("tool_call") if event["name"] == "bash" => {
                // Mid-tool: let the user speak.
                tool_started = true;
                std::fs::write(project.join("mic-go"), []).unwrap();
            }
            Some("live_utterance") => {
                assert!(tool_started && !tool_done, "heard mid-tool: {event}");
                assert_eq!(event["utterance_id"], 1);
                assert_eq!(
                    event["steered"], true,
                    "handed to the running turn: {event}"
                );
                assert_eq!(event["queued"], false);
                assert_eq!(event["text"], "And check the tests too.");
                steered = true;
            }
            Some("live_side_reply") => {
                assert!(
                    steered && !tool_done,
                    "the side reply came while the tool ran"
                );
                assert_eq!(event["utterance_id"], 1);
                // Two sentences at most, from the model's reply.
                assert_eq!(
                    event["text"],
                    "Sure, I'll run the tests once the build finishes. Hang on."
                );
                assert_eq!(event["spoken"], true);
                side_reply = true;
                std::fs::write(project.join("tool-go"), []).unwrap();
            }
            Some("tool_result") if event["name"] == "bash" => {
                assert!(side_reply, "the tool ran on past the speech");
                tool_done = true;
            }
            Some("live_transcript" | "live_turn_done") => {
                panic!("steering never becomes a turn of its own: {event}")
            }
            Some("live_speech") if event["phase"].is_null() && event["speaking"] == false => {
                // Playback runs on a separate thread and can finish before the send response.
                assert_eq!(event["cancelled"], false, "{event}");
                final_played = true;
            }
            _ => {}
        }
        if event["id"] == 3 {
            assert!(tool_done, "{event}");
            assert_eq!(
                event["result"]["interrupted"], false,
                "speech never aborts the turn"
            );
            assert_eq!(
                event["result"]["text"],
                "The build passed, and the tests pass too."
            );
            answered = true;
        }
    }
    rpc.send(6, "live_stop", json!({}));
    assert_eq!(rpc.result(6)["live"], false);
    let played = std::fs::read_to_string(project.join("played.txt")).unwrap();
    let aside = played
        .find("Sure, I'll run the tests")
        .expect("the side reply was spoken");
    let last = played
        .find("The build passed")
        .expect("the final reply still played");
    assert!(aside < last, "{played:?}");
    let requests = server.requests.lock();
    // The request after the tool: its result, then the words as a user message.
    // The command itself also contains "built". Match the actual tool output.
    let (messages, tool) = requests
        .iter()
        .find_map(|request| {
            let messages = request["messages"].as_array()?;
            if request["messages"].to_string().contains("on a voice call") {
                return None;
            }
            let tool = messages.iter().position(|message| {
                message["role"] == "tool" && message["content"].to_string().contains("built")
            })?;
            Some((messages, tool))
        })
        .expect("the turn sent a request with the build result");
    let steer = messages
        .iter()
        .rposition(|message| {
            message["role"] == "user"
                && message["content"]
                    .to_string()
                    .contains("And check the tests too.")
        })
        .expect("the speech did not reach the turn's next request");
    assert!(tool < steer, "{messages:?}");
    assert!(
        messages[steer]["content"]
            .to_string()
            .contains("You already replied"),
        "the turn is told what was already said"
    );
}
