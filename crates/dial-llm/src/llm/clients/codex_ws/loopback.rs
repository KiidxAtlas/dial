use super::*;
use crate::llm::wire;
use std::net::TcpListener;

fn text(socket: &mut WebSocket<TcpStream>) -> Value {
    loop {
        if let Message::Text(text) = socket.read().unwrap() {
            return serde_json::from_str(text.as_ref()).unwrap();
        }
    }
}
fn send(socket: &mut WebSocket<TcpStream>, event: Value) {
    socket
        .send(Message::Text(event.to_string().into()))
        .unwrap();
}
fn completed(id: &str, text: &str) -> Value {
    json!({"type":"response.completed","response":{"id":id,"status":"completed","usage":{"input_tokens":1,"output_tokens":1},
        "output":[{"type":"message","id":format!("msg_{id}"),"status":"completed","role":"assistant","content":[{"type":"output_text","text":text,"annotations":[]}]}]}})
}

fn chat() -> Chat {
    Chat {
        messages: vec![json!({"role":"user","content":"hello"})],
        tools: vec![],
        temperature: 0.0,
        max_tokens: 64,
        seed: None,
    }
}

/// Serves one stale connection (which must receive no request) and then one fresh connection
/// that answers the full replay. Returns the replayed request.
fn stale_then_fresh(listener: TcpListener) -> std::thread::JoinHandle<Value> {
    std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut stale = tungstenite::accept(stream).unwrap();
        loop {
            match stale.read() {
                Ok(Message::Text(text)) => panic!("stale socket received a request: {text}"),
                Ok(Message::Close(_)) | Err(_) => break,
                Ok(_) => {}
            }
        }
        let (stream, _) = listener.accept().unwrap();
        let mut fresh = tungstenite::accept(stream).unwrap();
        let request = text(&mut fresh);
        send(&mut fresh, completed("r1", "ok"));
        request
    })
}

fn run_exchange(endpoint: super::super::responses::Endpoint<'_>, key: &str) -> Option<Reply> {
    exchange(
        endpoint,
        &chat(),
        5,
        &mut None,
        Arc::new(AtomicBool::new(false)),
        None,
        None,
        &mut |_| true,
        key,
    )
    .unwrap()
}

#[test]
fn cached_socket_broken_pipe_replays_on_a_fresh_socket_without_pinning_sse() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let url = format!("http://{addr}/codex/responses");
    let key = format!("loopback-write-{addr}");
    let socket_key = format!("{key}\0acct\0gpt-test");
    let server = stale_then_fresh(listener);
    let endpoint = super::super::responses::Endpoint {
        url: &url,
        token: "test-token",
        account_id: Some("acct"),
        model: "gpt-test",
        headers: &[],
    };
    let socket = connect(
        endpoint,
        &identity(endpoint, &key, None),
        5,
        &Arc::new(AtomicBool::new(false)),
    )
    .unwrap();
    let MaybeTlsStream::Plain(tcp) = socket.get_ref() else {
        panic!("loopback connection should not use TLS");
    };
    tcp.shutdown(std::net::Shutdown::Write).unwrap();
    SESSIONS
        .lock()
        .insert(socket_key.clone(), Session::new(socket));
    let tracker = wire::Shared::default();
    let _scope = wire::Scope::enter(tracker.clone());
    let reply = run_exchange(endpoint, &key).expect("replayed over WebSocket, not SSE");
    let observation = tracker.lock().latest().unwrap();
    assert_eq!(observation.route, Some("websocket_new_replay"));
    assert!(!observation.chained);
    assert_eq!(reply.text, "ok");
    let request = server.join().unwrap();
    assert!(request["previous_response_id"].is_null());
    assert_eq!(request["input"][0]["role"], "user");
    assert!(!SSE_ONLY.lock().contains(&socket_key));
    assert!(SESSIONS.lock().remove(&socket_key).is_some());
}

#[test]
fn idle_cached_socket_is_replaced_before_sending() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let url = format!("http://{addr}/codex/responses");
    let key = format!("loopback-idle-{addr}");
    let socket_key = format!("{key}\0acct\0gpt-test");
    let server = stale_then_fresh(listener);
    let endpoint = super::super::responses::Endpoint {
        url: &url,
        token: "test-token",
        account_id: Some("acct"),
        model: "gpt-test",
        headers: &[],
    };
    let mut idle = Session::new(
        connect(
            endpoint,
            &identity(endpoint, &key, None),
            5,
            &Arc::new(AtomicBool::new(false)),
        )
        .unwrap(),
    );
    idle.idle_since = Instant::now() - MAX_IDLE_REUSE - Duration::from_secs(1);
    SESSIONS.lock().insert(socket_key.clone(), idle);
    let tracker = wire::Shared::default();
    let _scope = wire::Scope::enter(tracker.clone());
    assert_eq!(run_exchange(endpoint, &key).unwrap().text, "ok");
    let observation = tracker.lock().latest().unwrap();
    assert_eq!(observation.route, Some("websocket_new"));
    assert!(!observation.chained);
    assert!(server.join().unwrap()["previous_response_id"].is_null());
    assert!(!SSE_ONLY.lock().contains(&socket_key));
    assert!(SESSIONS.lock().remove(&socket_key).is_some());
}

#[test]
fn a_warmed_socket_carries_the_next_request_without_the_finished_turns_state() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let url = format!("http://{addr}/codex/responses");
    let key = format!("loopback-warm-{addr}");
    let cache_key = socket_key(&key, Some("acct"), "gpt-test");
    // One accepted connection only: a request that opened its own socket would hang and time out.
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let headers = Arc::new(std::sync::Mutex::new(None));
        let recorder = HeaderRecorder {
            headers: headers.clone(),
        };
        let mut socket = tungstenite::accept_hdr(stream, recorder).unwrap();
        let request = text(&mut socket);
        send(&mut socket, completed("r1", "ok"));
        let headers = headers.lock().unwrap().take().unwrap();
        (headers, request)
    });
    super::super::responses::record_codex_turn_state(&key, "finished-turn");
    let route = || WarmRoute {
        url: url.clone(),
        account_id: Some("acct".into()),
        model: "gpt-test".into(),
        service_tier: None,
        session_key: key.clone(),
    };
    assert!(warm(route(), |_| Ok(WarmAuth {
        token: crate::llm::auth::SecretToken::new("test-token".into()),
        headers: Vec::new(),
    })));
    let deadline = Instant::now() + Duration::from_secs(5);
    while !SESSIONS.lock().contains_key(&cache_key) {
        assert!(
            Instant::now() < deadline,
            "the warm socket was never cached"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        warm(route(), |_| panic!("a usable socket must not be replaced")),
        "repeating is a no-op"
    );
    let tracker = wire::Shared::default();
    let _scope = wire::Scope::enter(tracker.clone());
    let endpoint = super::super::responses::Endpoint {
        url: &url,
        token: "test-token",
        account_id: Some("acct"),
        model: "gpt-test",
        headers: &[],
    };
    assert_eq!(run_exchange(endpoint, &key).unwrap().text, "ok");
    assert_eq!(
        tracker.lock().latest().unwrap().route,
        Some("websocket_reused")
    );
    let (headers, request) = server.join().unwrap();
    assert_eq!(headers["session_id"], key.as_str());
    assert!(!headers.contains_key(super::super::responses::TURN_STATE_HEADER));
    assert!(request["previous_response_id"].is_null());
    SESSIONS.lock().remove(&cache_key);
}

#[test]
fn a_warmed_api_key_socket_serves_only_the_key_that_opened_it() {
    for (token, reused) in [("key-one", true), ("key-two", false)] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let url = format!("http://{addr}/v1/responses");
        let key = format!("loopback-api-warm-{addr}");
        let cache_key = socket_key(&key, Some(API_ACCOUNT), "gpt-test");
        let server = std::thread::spawn(move || {
            let accept = || {
                let (stream, _) = listener.accept().unwrap();
                let headers = Arc::new(std::sync::Mutex::new(None));
                let recorder = HeaderRecorder {
                    headers: headers.clone(),
                };
                let socket = tungstenite::accept_hdr(stream, recorder).unwrap();
                (socket, headers.lock().unwrap().take().unwrap())
            };
            let (mut socket, warmed) = accept();
            let mut used = warmed.clone();
            if !reused {
                (socket, used) = accept();
            }
            let _ = text(&mut socket);
            send(&mut socket, completed("r1", "ok"));
            (warmed, used)
        });
        let route = WarmRoute {
            url: url.clone(),
            account_id: None,
            model: "gpt-test".into(),
            service_tier: None,
            session_key: key.clone(),
        };
        assert!(warm(route, |_| Ok(WarmAuth {
            token: crate::llm::auth::SecretToken::new("key-one".into()),
            headers: vec![("x-team".into(), "blue".into())],
        })));
        let deadline = Instant::now() + Duration::from_secs(5);
        while !SESSIONS.lock().contains_key(&cache_key) {
            assert!(
                Instant::now() < deadline,
                "the warm socket was never cached"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        let tracker = wire::Shared::default();
        let _scope = wire::Scope::enter(tracker.clone());
        assert_eq!(run_api(&url, token, &key, &chat()).unwrap().text, "ok");
        let expected = if reused {
            "websocket_reused"
        } else {
            "websocket_new"
        };
        assert_eq!(tracker.lock().latest().unwrap().route, Some(expected));
        let (warmed, used) = server.join().unwrap();
        assert_eq!(warmed["authorization"], "Bearer key-one");
        assert_eq!(warmed["x-team"], "blue");
        assert_eq!(used["authorization"], format!("Bearer {token}").as_str());
        forget(&key);
    }
}

#[test]
fn warming_respects_an_active_response_the_cooldown_and_an_http_pin() {
    let key = "warm-claims";
    let cache_key = socket_key(key, Some("acct"), "gpt-test");
    let (tx, _rx) = std::sync::mpsc::sync_channel(1);
    LIVE.lock().insert(key.into(), tx);
    assert!(!claim_warm(key, &cache_key), "a response is active");
    LIVE.lock().remove(key);
    assert!(claim_warm(key, &cache_key));
    assert!(!claim_warm(key, &cache_key), "one attempt per cooldown");
    SSE_ONLY.lock().insert(cache_key.clone());
    let route = WarmRoute {
        url: "http://127.0.0.1:9/codex/responses".into(),
        account_id: Some("acct".into()),
        model: "gpt-test".into(),
        service_tier: None,
        session_key: key.into(),
    };
    assert!(!warm(route, |_| panic!("a pinned route opens no socket")));
    SSE_ONLY.lock().remove(&cache_key);
}

/// Handshake callback that keeps the request headers. A named `Callback` rather than a closure,
/// because the trait fixes the large `ErrorResponse` error type.
struct HeaderRecorder {
    headers: Arc<std::sync::Mutex<Option<tungstenite::http::HeaderMap>>>,
}
impl tungstenite::handshake::server::Callback for HeaderRecorder {
    fn on_request(
        self,
        request: &tungstenite::handshake::server::Request,
        response: tungstenite::handshake::server::Response,
    ) -> std::result::Result<
        tungstenite::handshake::server::Response,
        tungstenite::handshake::server::ErrorResponse,
    > {
        *self.headers.lock().unwrap() = Some(request.headers().clone());
        Ok(response)
    }
}

#[test]
fn websocket_handshake_carries_codex_identity_and_echoes_turn_state_within_a_turn() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let url = format!("http://{addr}/codex/responses");
    let key = format!("loopback-turn-state-{addr}");
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let handshake = Arc::new(std::sync::Mutex::new(None));
        let mut socket = tungstenite::accept_hdr(
            stream,
            HeaderRecorder {
                headers: handshake.clone(),
            },
        )
        .unwrap();
        let mut requests = Vec::new();
        for id in ["r1", "r2", "r3"] {
            requests.push(text(&mut socket));
            if id == "r1" {
                send(
                    &mut socket,
                    json!({"type":"response.metadata","headers":{"x-codex-turn-state":"ws-turn"}}),
                );
            }
            send(&mut socket, completed(id, "ok"));
        }
        let headers = handshake.lock().unwrap().take().unwrap();
        (headers, requests)
    });
    let endpoint = super::super::responses::Endpoint {
        url: &url,
        token: "test-token",
        account_id: Some("acct"),
        model: "gpt-test",
        headers: &[],
    };
    let send_chat = |messages: Vec<Value>| {
        let chat = Chat { messages, ..chat() };
        exchange(
            endpoint,
            &chat,
            5,
            &mut None,
            Arc::new(AtomicBool::new(false)),
            None,
            None,
            &mut |_| true,
            &key,
        )
        .unwrap()
        .expect("served over WebSocket")
    };
    let user = json!({"role":"user","content":"hello"});
    let call = json!({"role":"assistant","content":null,"tool_calls":[{"id":"c1","type":"function","function":{"name":"write","arguments":"{}"}}]});
    let result = json!({"role":"tool","tool_call_id":"c1","content":"done"});
    send_chat(vec![user.clone()]);
    // A tool result continues the turn; a new user message starts the next one.
    let tracker = wire::Shared::default();
    let _scope = wire::Scope::enter(tracker.clone());
    send_chat(vec![user.clone(), call.clone(), result.clone()]);
    // Reusing a connection does not imply a delta: the tool call replaces the prior output.
    let observation = tracker.lock().latest().unwrap();
    assert_eq!(observation.route, Some("websocket_reused"));
    assert!(!observation.chained);
    send_chat(vec![
        user,
        call,
        result,
        json!({"role":"assistant","content":"ok"}),
        json!({"role":"user","content":"next"}),
    ]);
    let (handshake, requests) = server.join().unwrap();
    let header = |name: &str| handshake.get(name).and_then(|v| v.to_str().ok());
    assert_eq!(header("x-codex-routing-hint"), Some("model=gpt-test"));
    assert_eq!(header("chatgpt-account-id"), Some("acct"));
    assert_eq!(
        header("openai-beta"),
        Some("responses_websockets=2026-02-06")
    );
    assert_eq!(header("session_id"), Some(key.as_str()));
    assert_eq!(header("x-session-id"), Some(key.as_str()));
    let turn_state = |request: &Value| request["client_metadata"]["x-codex-turn-state"].clone();
    assert_eq!(turn_state(&requests[0]), Value::Null);
    assert_eq!(turn_state(&requests[1]), "ws-turn");
    assert_eq!(turn_state(&requests[2]), Value::Null);
    forget(&key);
}

#[test]
fn websocket_history_survives_http_fallback_and_token_refresh() {
    use std::io::{BufRead, BufReader, Read, Write};

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let url = format!("http://{addr}/codex/responses");
    let key = format!("loopback-history-{addr}");
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut socket = tungstenite::accept(stream).unwrap();
        assert_eq!(text(&mut socket)["type"], "response.create");
        send(&mut socket, completed("ws", "first"));
        drop(socket);

        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut reader = BufReader::new(&mut stream);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert!(line.starts_with("POST /codex/responses "));
        let mut length = None;
        loop {
            line.clear();
            reader.read_line(&mut line).unwrap();
            if line == "\r\n" {
                break;
            }
            if let Some((name, value)) = line.split_once(':')
                && name.eq_ignore_ascii_case("content-length")
            {
                length = Some(value.trim().parse::<usize>().unwrap());
            }
        }
        let mut body = vec![0; length.unwrap()];
        reader.read_exact(&mut body).unwrap();
        let body: Value = serde_json::from_slice(&body).unwrap();
        assert!(
            body["input"].as_array().unwrap().iter().any(|item| {
                item["role"] == "assistant" && item["content"][0]["text"] == "first"
            })
        );
        let events = format!("data: {}\n\n", completed("http", "second"));
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            events.len(),
            events
        )
        .unwrap();
    });
    let endpoint = super::super::responses::Endpoint {
        url: &url,
        token: "initial-token",
        account_id: Some("acct"),
        model: "gpt-test",
        headers: &[],
    };
    let mut chat = chat();
    let reply = exchange(
        endpoint,
        &chat,
        5,
        &mut None,
        Arc::new(AtomicBool::new(false)),
        None,
        None,
        &mut |_| true,
        &key,
    )
    .unwrap()
    .unwrap();
    assert_eq!(reply.text, "first");
    chat.messages
        .push(json!({"role":"assistant","content":reply.text,
        "dial_provider_content":reply.provider_content}));
    chat.messages
        .push(json!({"role":"user","content":"continue"}));

    // Native items never replay to another account, URL or an unverified owner. Both
    // transports validate before connecting; such history goes out in its portable form.
    let other_url = format!("{url}/other");
    let mut unverified = chat.clone();
    unverified.messages[1]["dial_provider_content"][0]
        .as_object_mut()
        .unwrap()
        .remove("scope");
    for (route, history) in [
        (
            super::super::responses::Endpoint {
                account_id: Some("other"),
                ..endpoint
            },
            &chat,
        ),
        (
            super::super::responses::Endpoint {
                url: &other_url,
                ..endpoint
            },
            &chat,
        ),
        (endpoint, &unverified),
    ] {
        let (_, portable) = super::super::responses::validate_history(route, history).unwrap();
        assert!(matches!(portable, std::borrow::Cow::Owned(_)));
        assert!(
            portable
                .messages
                .iter()
                .all(|message| message.get("dial_provider_content").is_none()),
            "foreign native items are stripped"
        );
        assert_eq!(portable.messages[1]["content"], "first");
    }
    forget(&key);
    let reply = super::super::responses::exchange_with_keys(
        super::super::responses::Endpoint {
            token: "refreshed-token",
            ..endpoint
        },
        &chat,
        crate::llm::Limits {
            timeout_secs: 5,
            interrupt: Arc::new(AtomicBool::new(false)),
        },
        &mut None,
        None,
        &mut |_| true,
        super::super::responses::CacheKeys::default(),
    )
    .unwrap();
    assert_eq!(reply.text, "second");
    assert_eq!(
        reply.provider_content[0]["scope"],
        chat.messages[1]["dial_provider_content"][0]["scope"]
    );
    server.join().unwrap();
}

fn premature_close_uses_sse_on_next_attempt(graceful: bool) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let url = format!("http://{addr}/codex/responses");
    let key = format!("loopback-close-{addr}");
    let socket_key = format!("{key}\0acct\0gpt-test");
    let (closed_tx, closed_rx) = std::sync::mpsc::channel();
    let (check_tx, check_rx) = std::sync::mpsc::channel();
    let (checked_tx, checked_rx) = std::sync::mpsc::channel();
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut socket = tungstenite::accept(stream).unwrap();
        assert_eq!(text(&mut socket)["type"], "response.create");
        send(
            &mut socket,
            json!({"type":"response.created","response":{"id":"partial"}}),
        );
        send(
            &mut socket,
            json!({"type":"response.output_text.delta","delta":"unfinished"}),
        );
        send(
            &mut socket,
            json!({"type":"response.output_item.added","output_index":0,
            "item":{"type":"function_call","id":"tool","call_id":"call","name":"read","arguments":""}}),
        );
        send(
            &mut socket,
            json!({"type":"response.function_call_arguments.delta","output_index":0,"delta":"{\"path\":"}),
        );
        if graceful {
            socket.close(None).unwrap();
        }
        drop(socket);
        closed_tx.send(()).unwrap();
        // The failed key must select SSE without opening another TCP connection.
        check_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        listener.set_nonblocking(true).unwrap();
        assert!(matches!(listener.accept(), Err(error) if error.kind() == ErrorKind::WouldBlock));
        listener.set_nonblocking(false).unwrap();
        checked_tx.send(()).unwrap();
        // Changing just the session, account, or model must still permit WebSockets.
        for _ in 0..3 {
            let (stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut socket = tungstenite::accept(stream).unwrap();
            assert_eq!(text(&mut socket)["type"], "response.create");
            send(&mut socket, completed("ok", "complete"));
        }
    });
    let endpoint = super::super::responses::Endpoint {
        url: &url,
        token: "t",
        account_id: Some("acct"),
        model: "gpt-test",
        headers: &[],
    };
    let mut seen = String::new();
    let mut on_text = |text: &str| {
        seen.push_str(text);
        true
    };
    let result = exchange(
        endpoint,
        &chat(),
        5,
        &mut Some(&mut on_text),
        Arc::new(AtomicBool::new(false)),
        None,
        None,
        &mut |_| true,
        &key,
    );
    let error = result.expect_err("partial text and tool data must not become a Reply");
    assert!(
        error
            .downcast_ref::<super::super::stream::IncompleteStream>()
            .is_some()
    );
    assert!(error.to_string().contains(if graceful {
        "closed before"
    } else {
        "dropped before"
    }));
    assert_eq!(seen, "unfinished");
    assert!(SSE_ONLY.lock().contains(&socket_key));
    assert!(!SESSIONS.lock().contains_key(&socket_key));
    assert!(!LIVE.lock().contains_key(&key));
    closed_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(
        exchange(
            endpoint,
            &chat(),
            5,
            &mut None,
            Arc::new(AtomicBool::new(false)),
            None,
            None,
            &mut |_| panic!("SSE selection must not emit callbacks"),
            &key
        )
        .unwrap()
        .is_none()
    );
    check_tx.send(()).unwrap();
    checked_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let other_session = format!("{key}-other");
    for (session, account, model) in [
        (other_session.as_str(), "acct", "gpt-test"),
        (key.as_str(), "other-acct", "gpt-test"),
        (key.as_str(), "acct", "other-model"),
    ] {
        let isolated = super::super::responses::Endpoint {
            account_id: Some(account),
            model,
            ..endpoint
        };
        assert_eq!(
            exchange(
                isolated,
                &chat(),
                5,
                &mut None,
                Arc::new(AtomicBool::new(false)),
                None,
                None,
                &mut |_| true,
                session
            )
            .unwrap()
            .unwrap()
            .text,
            "complete"
        );
        assert!(
            !SSE_ONLY
                .lock()
                .contains(&format!("{session}\0{account}\0{model}"))
        );
        forget(session);
    }
    server.join().unwrap();
    SSE_ONLY.lock().remove(&socket_key);
}

#[test]
fn graceful_early_close_discards_partial_reply_and_disables_only_its_key() {
    premature_close_uses_sse_on_next_attempt(true);
}

#[test]
fn abrupt_drop_discards_partial_reply_and_disables_only_its_key() {
    premature_close_uses_sse_on_next_attempt(false);
}

#[test]
fn interrupt_and_fatal_event_do_not_disable_websockets() {
    for interrupted in [true, false] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let url = format!("http://{addr}/codex/responses");
        let key = format!("loopback-nontransport-{addr}");
        let server = std::thread::spawn(move || {
            if interrupted {
                listener.set_nonblocking(true).unwrap();
                assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
                return;
            }
            let (stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut socket = tungstenite::accept(stream).unwrap();
            assert_eq!(text(&mut socket)["type"], "response.create");
            if !interrupted {
                send(
                    &mut socket,
                    json!({"type":"response.failed","response":{"error":{"code":"model_not_found"}}}),
                );
            }
        });
        let endpoint = super::super::responses::Endpoint {
            url: &url,
            token: "t",
            account_id: Some("acct"),
            model: "gpt-test",
            headers: &[],
        };
        let error = exchange(
            endpoint,
            &chat(),
            5,
            &mut None,
            Arc::new(AtomicBool::new(interrupted)),
            None,
            None,
            &mut |_| true,
            &key,
        )
        .err()
        .unwrap();
        assert_eq!(error.downcast_ref::<Interrupted>().is_some(), interrupted);
        assert!(
            error
                .downcast_ref::<super::super::stream::IncompleteStream>()
                .is_none()
        );
        assert!(!SSE_ONLY.lock().contains(&format!("{key}\0acct\0gpt-test")));
        assert!(!LIVE.lock().contains_key(&key));
        server.join().unwrap();
    }
}

#[test]
fn failed_steering_commit_replays_on_fresh_websocket_without_disabling_it() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let url = format!("http://{addr}/codex/responses");
    let key = format!("loopback-steer-failed-{addr}");
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut socket = tungstenite::accept(stream).unwrap();
        // The seeded session attaches to an accepted automatic successor, but the
        // server reports that this steering was never committed to that successor.
        send(
            &mut socket,
            json!({"type":"response.steer.failed","steer":{"id":"s1","previous_response_id":"r1"}}),
        );
        drop(socket);
        let (stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut socket = tungstenite::accept(stream).unwrap();
        let replay = text(&mut socket);
        assert_eq!(replay["type"], "response.create");
        assert!(replay["previous_response_id"].is_null());
        assert_eq!(replay["input"].as_array().unwrap().len(), 2);
        send(&mut socket, completed("replayed", "complete"));
    });
    let endpoint = super::super::responses::Endpoint {
        url: &url,
        token: "t",
        account_id: Some("acct"),
        model: "gpt-test",
        headers: &[],
    };
    let mut chat = chat();
    let mut session = Session::new(
        connect(
            endpoint,
            &identity(endpoint, &key, None),
            5,
            &Arc::new(AtomicBool::new(false)),
        )
        .unwrap(),
    );
    session.last_request =
        Some(super::super::responses::request_codex(endpoint.model, &chat, None).unwrap());
    session.last_response_id = Some("r1".into());
    session.can_append = true;
    let steering = json!({"role":"user","content":"redirect"});
    session.accepted = vec![(
        "s1".into(),
        super::super::responses::input_items(std::slice::from_ref(&steering))
            .unwrap()
            .as_array()
            .unwrap()
            .clone(),
    )];
    chat.messages.push(steering);
    let socket_key = format!("{key}\0acct\0gpt-test");
    SESSIONS.lock().insert(socket_key.clone(), session);
    let reply = exchange(
        endpoint,
        &chat,
        5,
        &mut None,
        Arc::new(AtomicBool::new(false)),
        None,
        None,
        &mut |_| true,
        &key,
    )
    .unwrap()
    .unwrap();
    assert_eq!(reply.text, "complete");
    assert!(!SSE_ONLY.lock().contains(&socket_key));
    server.join().unwrap();
    forget(&key);
}

/// Accepted steering governs the next request: the client reads the server's automatic
/// successor without sending, then chains the following turn on the same socket.
#[test]
fn accepted_steering_attaches_to_successor_then_chains() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/codex/responses", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut socket = tungstenite::accept(stream).unwrap();
        let first = text(&mut socket);
        assert_eq!(first["type"], "response.create");
        assert!(first["previous_response_id"].is_null());
        send(
            &mut socket,
            json!({"type":"response.created","response":{"id":"r1"}}),
        );
        send(
            &mut socket,
            json!({"type":"response.output_text.delta","delta":"o"}),
        );
        let steer = text(&mut socket);
        assert_eq!(steer["type"], "response.steer");
        assert_eq!(steer["previous_response_id"], "r1");
        send(
            &mut socket,
            json!({"type":"response.steer.accepted","steer":{"id":"s1","previous_response_id":"r1"}}),
        );
        send(&mut socket, completed("r1", "one"));
        // Automatic successor carrying the accepted steering; the client must not send for it.
        send(
            &mut socket,
            json!({"type":"response.created","response":{"id":"r2"}}),
        );
        send(&mut socket, completed("r2", "two"));
        let third = text(&mut socket);
        assert_eq!(third["type"], "response.create");
        assert_eq!(third["previous_response_id"], "r2");
        assert_eq!(third["input"], json!([{"role":"user","content":"c"}]));
        send(
            &mut socket,
            json!({"type":"response.created","response":{"id":"r3"}}),
        );
        send(&mut socket, completed("r3", "three"));
    });
    let key = format!("loopback-{}", std::process::id());
    let endpoint = super::super::responses::Endpoint {
        url: &url,
        token: "t",
        account_id: Some("acct"),
        model: "gpt-test",
        headers: &[],
    };
    let mut on_event = |_: &StreamEvent| true;
    let run = |chat: &Chat,
               on_text: &mut Option<&mut dyn FnMut(&str) -> bool>,
               on_event: &mut dyn FnMut(&StreamEvent) -> bool| {
        exchange(
            endpoint,
            chat,
            10,
            on_text,
            Arc::new(AtomicBool::new(false)),
            None,
            None,
            on_event,
            &key,
        )
    };
    let user = |text: &str| json!({"role":"user","content":text});
    let mut chat = Chat {
        messages: vec![user("a")],
        tools: vec![],
        temperature: 0.0,
        max_tokens: 64,
        seed: None,
    };
    let mut ticket = None;
    let mut steer = |_: &str| {
        if ticket.is_none() {
            ticket = submit(
                &key,
                super::super::responses::input_items(&[user("b")]).unwrap(),
            )
            .unwrap();
        }
        true
    };
    let tracker = wire::Shared::default();
    let _scope = wire::Scope::enter(tracker.clone());
    let first = run(&chat, &mut Some(&mut steer), &mut on_event)
        .unwrap()
        .unwrap();
    assert_eq!(first.text, "one");
    assert_eq!(
        tracker.lock().latest().unwrap().route,
        Some("websocket_new")
    );
    assert_eq!(
        ticket.unwrap().try_outcome(),
        Some(SteerOutcome::Accepted { id: "s1".into() })
    );
    chat.messages.push(
        json!({"role":"assistant","content":"one","dial_provider_content":first.provider_content}),
    );
    chat.messages.push(user("b"));
    let second = run(&chat, &mut None, &mut on_event).unwrap().unwrap();
    assert_eq!(second.text, "two");
    chat.messages.push(
        json!({"role":"assistant","content":"two","dial_provider_content":second.provider_content}),
    );
    chat.messages.push(user("c"));
    assert_eq!(
        run(&chat, &mut None, &mut on_event).unwrap().unwrap().text,
        "three"
    );
    let observation = tracker.lock().latest().unwrap();
    assert_eq!(observation.route, Some("websocket_reused"));
    assert!(observation.chained);
    assert_eq!(observation.invalidation, "none");
    server.join().unwrap();
    assert!(!SSE_ONLY.lock().contains(&format!("{key}\0acct\0gpt-test")));
    forget(&key);
}

fn run_api(url: &str, token: &str, key: &str, chat: &Chat) -> Option<Reply> {
    let mut on_text = None;
    let mut on_event = |_: &StreamEvent| true;
    exchange_api(
        crate::llm::Endpoint {
            headers: &[("x-team", "blue")],
            url,
            auth: Some(token),
            model: "gpt-test",
        },
        &mut crate::llm::transports::Exchange {
            req: chat,
            limits: crate::llm::Limits {
                timeout_secs: 5,
                interrupt: Arc::new(AtomicBool::new(false)),
            },
            profile: None,
            framing: None,
            on_text: &mut on_text,
            on_event: &mut on_event,
        },
        None,
        key,
    )
    .unwrap()
}

/// `chat()` answered by `reply`, with another user message.
fn follow_up(reply: &Reply) -> Chat {
    let mut chat = chat();
    chat.messages
        .push(json!({"role":"assistant","content":reply.text,
        "dial_provider_content":reply.provider_content}));
    chat.messages.push(json!({"role":"user","content":"more"}));
    chat
}

fn refused(code: &str) -> Value {
    json!({"type":"error","status":400,"error":{"type":"invalid_request_error","code":code}})
}

#[test]
fn an_api_key_socket_chains_replays_a_lost_chain_and_never_outlives_its_key() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let url = format!("http://{addr}/v1/responses");
    let key = format!("loopback-api-{addr}");
    let server = std::thread::spawn(move || {
        let accept = || {
            let (stream, _) = listener.accept().unwrap();
            let headers = Arc::new(std::sync::Mutex::new(None));
            let recorder = HeaderRecorder {
                headers: headers.clone(),
            };
            let socket = tungstenite::accept_hdr(stream, recorder).unwrap();
            (socket, headers.lock().unwrap().take().unwrap())
        };
        let (mut first, headers) = accept();
        let opening = text(&mut first);
        send(
            &mut first,
            json!({"type":"response.created","response":{"id":"r1"}}),
        );
        send(&mut first, completed("r1", "one"));
        let delta = text(&mut first);
        send(&mut first, refused("previous_response_not_found"));
        let (mut second, _) = accept();
        let replay = text(&mut second);
        send(
            &mut second,
            json!({"type":"response.created","response":{"id":"r2"}}),
        );
        send(&mut second, completed("r2", "two"));
        // A different key must arrive on its own connection.
        let (mut third, rotated) = accept();
        let _ = text(&mut third);
        send(&mut third, completed("r3", "three"));
        (headers, opening, delta, replay, rotated)
    });
    let tracker = wire::Shared::default();
    let _scope = wire::Scope::enter(tracker.clone());
    let route = || tracker.lock().latest().unwrap().route;

    let reply = run_api(&url, "key-one", &key, &chat()).unwrap();
    assert_eq!(
        (reply.text.as_str(), route()),
        ("one", Some("websocket_new"))
    );
    let reply = run_api(&url, "key-one", &key, &follow_up(&reply)).unwrap();
    assert_eq!(
        (reply.text.as_str(), route()),
        ("two", Some("websocket_new_replay"))
    );
    let reply = run_api(&url, "key-two", &key, &chat()).unwrap();
    assert_eq!(
        (reply.text.as_str(), route()),
        ("three", Some("websocket_new"))
    );

    let (headers, opening, delta, replay, rotated) = server.join().unwrap();
    assert_eq!(headers["authorization"], "Bearer key-one");
    assert_eq!(rotated["authorization"], "Bearer key-two");
    assert_eq!(headers["x-team"], "blue");
    assert!(!headers.contains_key("session_id"), "no Codex identity");
    assert_eq!(opening["type"], "response.create");
    assert_eq!(opening["store"], false);
    assert!(opening.get("stream").is_none(), "{opening}");
    assert_eq!(delta["previous_response_id"], "r1");
    assert_eq!(delta["input"].as_array().unwrap().len(), 1);
    assert!(replay["previous_response_id"].is_null());
    assert_eq!(replay["input"].as_array().unwrap().len(), 3);
    forget(&key);
}

#[test]
fn a_rejected_api_key_request_goes_to_http_and_only_a_refusal_is_remembered() {
    for (code, pinned) in [("rate_limit_exceeded", false), ("invalid_api_key", true)] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let url = format!("http://{addr}/v1/responses");
        let key = key_of(addr);
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut socket = tungstenite::accept(stream).unwrap();
            let _ = text(&mut socket);
            assert!(
                submit(&key_of(addr), json!([{"role":"user","content":"steer"}]))
                    .unwrap()
                    .is_none(),
                "an API-key response is not steered"
            );
            send(&mut socket, refused(code));
        });
        assert!(run_api(&url, "key", &key, &chat()).is_none(), "{code}");
        server.join().unwrap();
        let cache_key = socket_key(&key, Some(API_ACCOUNT), "gpt-test");
        assert_eq!(SSE_ONLY.lock().remove(&cache_key), pinned, "{code}");
        assert!(!SESSIONS.lock().contains_key(&cache_key), "{code}");
    }
}

fn key_of(addr: std::net::SocketAddr) -> String {
    format!("loopback-api-refused-{addr}")
}
