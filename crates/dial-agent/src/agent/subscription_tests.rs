use crate::llm::{
    self,
    provider::{Backend, ProviderKind},
};
use serde_json::json;
use std::{
    sync::{Arc, atomic::AtomicBool},
    time::{Duration, Instant},
};

#[test]
fn subscription_stall_is_bounded_retried_and_never_executes_partial_calls() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("project");
    std::fs::create_dir(&project).unwrap();
    let layout =
        crate::config::paths::Layout::with_user_dir(&project, temp.path().join("home")).unwrap();
    llm::chatgpt::test_account(&layout.user_dir, false);
    // This exercises the SSE stall path; the WebSocket handshake would consume a script.
    let overlay: toml::Table = toml::from_str("model='account-model'\nprovider='chatgpt'\napproval='auto'\nintegrations=[]\nremote_model_idle_timeout_secs=1\ncodex_websocket=false\n[retry]\nmax_attempts=2\n[sandbox]\nmode='off'\n[improve]\nenabled=false").unwrap();
    let config = crate::config::types::Config::load(&layout, Some(overlay)).unwrap();
    let item = json!({"type":"function_call","namespace":"dial","name":"write","id":"item1","call_id":"call1","status":"completed","arguments":"{\"path\":\"marker.txt\",\"content\":\"must not run\"}"});
    let first = format!(
        "data: {}\n\ndata: {}\n\n",
        json!({"type":"response.output_item.added","output_index":0,"item":item}),
        json!({"type":"response.output_item.done","output_index":0,"item":item})
    );
    let stall = || llm::fake::Script::StallAfter {
        first: first.clone(),
        silence: Duration::from_millis(320),
    };
    let server = llm::fake::serve(vec![stall(), stall()]);
    let mut backend = crate::agent::make_backend(&config)
        .unwrap()
        .with_test_idle_limit(Duration::from_millis(200));
    backend.chatgpt_url = Some(format!("{}/codex/responses", server.url));
    backend.retry_backoff = Duration::from_millis(1);
    let session = crate::storage::session::Session::create(
        &layout,
        crate::storage::session::SessionMeta {
            model: config.model.clone(),
        },
    )
    .unwrap();
    let mut agent = crate::agent::Agent::interactive(
        &config,
        backend,
        layout,
        session,
        None,
        None,
        Arc::new(AtomicBool::new(false)),
    )
    .unwrap();
    struct Ui(usize);
    impl crate::agent::Ui for Ui {
        fn heartbeat(&mut self) {
            self.0 += 1;
        }
    }
    let mut ui = Ui(0);
    let started = Instant::now();
    let error = agent
        .turn("Create marker.txt", &mut ui)
        .expect_err("stalled request must fail");
    // A stalled Responses stream made no semantic progress: it is retried as an incomplete
    // stream, within the configured attempts, and never releases the partial tool call.
    assert!(
        format!("{error:#}").contains("no semantic progress"),
        "{error:#}"
    );
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "each attempt must be bounded by the remote idle limit, not the worker allowance"
    );
    assert!(
        ui.0 > 0,
        "the UI must keep pumping while the provider stalls"
    );
    assert!(!project.join("marker.txt").exists());
    assert_eq!(
        server.requests().len(),
        2,
        "retries stop at retry.max_attempts"
    );
}

#[test]
fn codex_server_without_websocket_costs_one_handshake_per_session() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("project");
    std::fs::create_dir(&project).unwrap();
    let layout =
        crate::config::paths::Layout::with_user_dir(&project, temp.path().join("home")).unwrap();
    llm::chatgpt::test_account(&layout.user_dir, false);
    let overlay: toml::Table = toml::from_str("model='account-model'\nprovider='chatgpt'\napproval='auto'\nintegrations=[]\n[sandbox]\nmode='off'\n[improve]\nenabled=false").unwrap();
    let config = crate::config::types::Config::load(&layout, Some(overlay)).unwrap();
    let text = |text: &str| {
        let out = json!({"type":"message","role":"assistant","status":"completed","content":[{"type":"output_text","text":text,"annotations":[]}]});
        llm::fake::Script::Sse(format!(
            "data: {}\n\ndata: {}\n\n",
            json!({"type":"response.output_text.delta","delta":text}),
            json!({"type":"response.completed","response":{"status":"completed","output":[out],"usage":{"input_tokens":10,"output_tokens":2}}})
        ))
    };
    // The first script answers the WebSocket upgrade with plain HTTP.
    let server = llm::fake::serve(vec![text("unused"), text("one"), text("two")]);
    let mut backend = Backend::new(
        ProviderKind::ChatGpt {
            model: config.model.clone(),
            user_dir: layout.user_dir.clone(),
        },
        config.python.clone(),
        5,
    )
    .with_codex_websocket(true);
    backend.chatgpt_url = Some(format!("{}/codex/responses", server.url));
    let session = crate::storage::session::Session::create(
        &layout,
        crate::storage::session::SessionMeta {
            model: config.model.clone(),
        },
    )
    .unwrap();
    let backend = backend.with_session_id(session.id().to_owned());
    let mut agent = crate::agent::Agent::interactive(
        &config,
        backend,
        layout,
        session,
        None,
        None,
        Arc::new(AtomicBool::new(false)),
    )
    .unwrap();
    struct Ui;
    impl crate::agent::Ui for Ui {}
    for (prompt, text, route) in [
        ("first", "one", "http_fallback_setup"),
        ("second", "two", "http_fallback_pinned"),
    ] {
        assert_eq!(agent.turn(prompt, &mut Ui).unwrap().text, text);
        let wire = agent.backend.as_ref().unwrap().wire_observation().unwrap();
        assert_eq!(wire.transport, "http");
        assert_eq!(wire.route, Some(route));
        assert!(!wire.chained);
    }
    let requests = server.requests();
    assert_eq!(
        requests.len(),
        3,
        "the second request must go straight to SSE"
    );
    assert!(String::from_utf8_lossy(&requests[0]).starts_with("GET "));
    assert!(String::from_utf8_lossy(&requests[2]).starts_with("POST "));
}

#[test]
fn fresh_closes_the_codex_chain_and_sends_full_input_next() {
    use std::io::ErrorKind;
    use std::net::TcpListener;
    use std::thread;
    use tungstenite::Message;

    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("project");
    std::fs::create_dir(&project).unwrap();
    let layout =
        crate::config::paths::Layout::with_user_dir(&project, temp.path().join("home")).unwrap();
    llm::chatgpt::test_account(&layout.user_dir, false);
    let overlay = toml::from_str("model='account-model'\nprovider='chatgpt'\nintegrations=[]\ncodex_websocket=true\n[improve]\nenabled=false\n[assistance]\ncompact_tools=false").unwrap();
    let config = crate::config::types::Config::load(&layout, Some(overlay)).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let address = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let accept = || {
            let deadline = Instant::now() + Duration::from_secs(10);
            let stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(e) if e.kind() == ErrorKind::WouldBlock && Instant::now() < deadline => {
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(e) => panic!("waiting for scripted Codex connection: {e}"),
                }
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            stream
                .set_write_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            tungstenite::accept(stream).unwrap()
        };
        let exchange = |socket: &mut tungstenite::WebSocket<std::net::TcpStream>,
                        id: &str,
                        reply: &str| {
            let request: serde_json::Value = match socket.read().unwrap() {
                Message::Text(text) => serde_json::from_str(text.as_ref()).unwrap(),
                frame => panic!("expected a Codex request, got {frame:?}"),
            };
            assert_eq!(request["type"], "response.create");
            for event in [
                json!({"type":"response.created","response":{"id":id}}),
                json!({"type":"response.completed","response":{"id":id,"status":"completed",
                    "output":[{"type":"message","id":format!("msg_{id}"),"status":"completed",
                        "role":"assistant","content":[{"type":"output_text","text":reply,"annotations":[]}]}]}}),
            ] {
                socket
                    .send(Message::Text(event.to_string().into()))
                    .unwrap();
            }
            request
        };
        let mut cached = accept();
        let first = exchange(&mut cached, "r1", "First chain answer.");
        let second = exchange(&mut cached, "r2", "Second chain answer.");
        assert!(
            matches!(cached.read().unwrap(), Message::Close(_)),
            "fresh should close the cached socket without another inference"
        );
        let mut fresh = accept();
        let third = exchange(&mut fresh, "r3", "Unchained answer.");
        [first, second, third]
    });

    let session = crate::storage::session::Session::create(
        &layout,
        crate::storage::session::SessionMeta {
            model: config.model.clone(),
        },
    )
    .unwrap();
    struct ConnCleanup(String);
    impl Drop for ConnCleanup {
        fn drop(&mut self) {
            llm::codex_ws::forget(&self.0);
        }
    }
    let cleanup = ConnCleanup(session.id().to_owned());
    let mut backend = crate::agent::make_backend(&config)
        .unwrap()
        .with_session_id(cleanup.0.clone());
    backend.chatgpt_url = Some(format!("http://{address}/codex/responses"));
    let mut agent = crate::agent::Agent::interactive(
        &config,
        backend,
        layout,
        session,
        None,
        None,
        Arc::new(AtomicBool::new(false)),
    )
    .unwrap();
    // Keep the request policy stable across turns so this fixture establishes a real
    // chain. Agent turns may legitimately change the instructions between requests.
    let mut chat = llm::Chat {
        messages: vec![],
        tools: vec![],
        temperature: 0.0,
        max_tokens: 64,
        seed: None,
    };
    let send = |agent: &mut crate::agent::Agent<'_>, chat: &mut llm::Chat, prompt, expected| {
        chat.messages.push(json!({"role":"user","content":prompt}));
        let reply = agent
            .backend
            .as_mut()
            .unwrap()
            .chat(None, chat, 5, None)
            .unwrap();
        assert_eq!(reply.text, expected);
        chat.messages.push(llm::assistant_message(&reply));
    };
    let turns = [
        ("First chain prompt.", "First chain answer."),
        ("Second chain prompt.", "Second chain answer."),
        ("Keep the earlier conversation.", "Unchained answer."),
    ];
    for (prompt, answer) in &turns[..2] {
        send(&mut agent, &mut chat, *prompt, *answer);
    }
    assert!(agent.reset_provider_stream());
    send(&mut agent, &mut chat, turns[2].0, turns[2].1);

    let [first, second, third] = server.join().unwrap();
    assert!(first["previous_response_id"].is_null(), "{first}");
    assert_eq!(
        second["previous_response_id"], "r1",
        "fixture did not establish a chain"
    );
    assert!(third["previous_response_id"].is_null(), "{third}");
    let history = [
        ("user", turns[0].0),
        ("assistant", turns[0].1),
        ("user", turns[1].0),
        ("assistant", turns[1].1),
        ("user", turns[2].0),
    ];
    let input = third["input"].as_array().unwrap();
    let dialogue = input.iter().filter_map(|item| {
        let role = item["role"].as_str()?;
        let text = item["content"]
            .as_str()
            .or_else(|| item["content"][0]["text"].as_str())?;
        history
            .iter()
            .any(|(_, expected)| *expected == text)
            .then_some((role, text))
    });
    assert!(dialogue.eq(history), "{input:?}");
}

#[test]
fn subscription_provider_recovers_disconnection_runs_real_tools_and_replays_results() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("project");
    std::fs::create_dir(&project).unwrap();
    let layout =
        crate::config::paths::Layout::with_user_dir(&project, temp.path().join("home")).unwrap();
    llm::chatgpt::test_account(&layout.user_dir, false);
    // This fixture isolates provider disconnection/replay, not completion policy.
    let overlay:toml::Table=toml::from_str("model='account-model'\nprovider='chatgpt'\napproval='auto'\nintegrations=[]\n[sandbox]\nmode='off'\n[improve]\nenabled=false\n[verification.review]\nenabled=false").unwrap();
    let config = crate::config::types::Config::load(&layout, Some(overlay)).unwrap();
    assert_eq!(
        config.endpoint.as_ref().unwrap().base_url,
        llm::chatgpt::BASE_URL
    );
    let output = json!({"type":"function_call","namespace":"dial","name":"write","id":"item1","call_id":"call1","status":"completed","arguments":"{\"path\":\"marker.txt\",\"content\":\"real output\"}"});
    let final_output = json!({"type":"message","role":"assistant","status":"completed","content":[{"type":"output_text","text":"Marker written.","annotations":[]}]});
    let sse = |out: serde_json::Value, text: &str| {
        format!(
            "data: {}\n\ndata: {}\n\n",
            json!({"type":"response.output_text.delta","delta":text}),
            json!({"type":"response.completed","response":{"status":"completed","output":[out],"usage":{"input_tokens":100,"output_tokens":12}}})
        )
    };
    let server = llm::fake::serve(vec![
        llm::fake::Script::SseDisconnect(format!(
            "data: {}\n\ndata: {}\n\ndata: {}\n\n",
            json!({"type":"response.output_text.delta","delta":"partial answer"}),
            json!({"type":"response.output_item.added","output_index":0,"item":{"type":"function_call","namespace":"dial","name":"write","id":"partial-item","call_id":"partial-call","status":"completed","arguments":"{\"path\":\"must-not-exist.txt\",\"content\":\"partial\"}"}}),
            json!({"type":"response.output_item.done","output_index":0,"item":{"type":"function_call","namespace":"dial","name":"write","id":"partial-item","call_id":"partial-call","status":"completed","arguments":"{\"path\":\"must-not-exist.txt\",\"content\":\"partial\"}"}}),
        )),
        llm::fake::Script::Sse(sse(output.clone(), "")),
        // The edit's completion review is attached to this request; no extra round.
        llm::fake::Script::Sse(sse(final_output, "Marker written.")),
    ]);
    let mut backend = Backend::new(
        ProviderKind::ChatGpt {
            model: config.model.clone(),
            user_dir: layout.user_dir.clone(),
        },
        config.python.clone(),
        5,
    );
    backend.chatgpt_url = Some(format!("{}/codex/responses", server.url));
    backend.retry_backoff = Duration::from_millis(1);
    let session = crate::storage::session::Session::create(
        &layout,
        crate::storage::session::SessionMeta {
            model: config.model.clone(),
        },
    )
    .unwrap();
    let mut agent = crate::agent::Agent::interactive(
        &config,
        backend,
        layout.clone(),
        session,
        None,
        None,
        Arc::new(AtomicBool::new(false)),
    )
    .unwrap();
    struct Ui;
    impl crate::agent::Ui for Ui {}
    let report = agent.turn("Create marker.txt", &mut Ui).unwrap();
    assert_eq!(report.outcome, crate::agent::TurnOutcome::Completed);
    assert_eq!(report.text, "Marker written.");
    assert!(
        !project.join("must-not-exist.txt").exists(),
        "a completed tool item without response.completed must not execute"
    );
    assert_eq!(
        std::fs::read_to_string(project.join("marker.txt")).unwrap(),
        "real output"
    );
    let requests = server.requests();
    assert_eq!(requests.len(), 3);
    assert_eq!(llm::fake::body(&requests[0]), llm::fake::body(&requests[1]));
    let expected_auth = format!("Bearer {}", llm::chatgpt::test_access("oaiapp_test"));
    assert_eq!(
        llm::fake::header(&requests[0], "authorization").as_deref(),
        Some(expected_auth.as_str())
    );
    assert_eq!(
        llm::fake::header(&requests[0], "chatgpt-account-id").as_deref(),
        Some("oaiapp_test")
    );
    assert_eq!(
        llm::fake::header(&requests[0], "originator").as_deref(),
        Some("dial")
    );
    // Version discovery can use a newer local Codex cache. The resolver's own tests
    // check exact version selection; recovery must send a stable release on every request.
    for request in &requests {
        let version = llm::fake::header(request, "version").expect("missing Codex version header");
        let parts: Vec<_> = version.split('.').collect();
        assert!(
            parts.len() == 3
                && parts.iter().all(|part| {
                    !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit())
                }),
            "expected a stable Codex release, got {version:?}"
        );
    }
    assert_eq!(
        llm::fake::request_line(&requests[0]),
        "POST /codex/responses HTTP/1.1"
    );
    let second = llm::fake::body(&requests[2]);
    let input = second["input"].as_array().unwrap();
    assert!(input.iter().any(|item| item["type"] == "function_call"
        && item["name"] == "write"
        && item.get("namespace").is_none()));
    assert!(
        input
            .iter()
            .any(|item| item["type"] == "function_call_output" && item["call_id"] == "call1")
    );
    assert!(second["tools"].as_array().unwrap().iter().any(|tool| {
        tool["name"] == "plan"
            && tool["parameters"]["properties"]["action"]["enum"]
                .as_array()
                .is_some_and(|actions| actions.iter().any(|action| action == "finish"))
    }));
}
