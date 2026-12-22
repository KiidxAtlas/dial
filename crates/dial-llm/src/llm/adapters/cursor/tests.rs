use super::*;
use crate::llm::model_config::ApiProtocol;
use std::cell::RefCell;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};

fn chat(messages: Vec<Value>) -> Chat {
    Chat {
        messages,
        tools: Vec::new(),
        temperature: 0.0,
        max_tokens: 0,
        seed: None,
    }
}

fn update(field: u32, inner: &Enc) -> Vec<u8> {
    let mut update = Enc(Vec::new());
    update.message(field, inner);
    client_message(SERVER_INTERACTION_UPDATE, &update)
}

fn text_delta(field: u32, text: &str) -> Vec<u8> {
    let mut delta = Enc(Vec::new());
    delta.string(1, text);
    update(field, &delta)
}

fn turn_ended(input: u64, output: u64) -> Vec<u8> {
    let mut ended = Enc(Vec::new());
    ended.uint(1, input);
    ended.uint(2, output);
    ended.uint(3, 4);
    ended.uint(4, 2);
    ended.uint(5, 1);
    update(14, &ended)
}

fn mcp_exec(id: u64, exec_id: &str, call_id: &str, tool: &str, args: &[(&str, &str)]) -> Vec<u8> {
    let mut mcp = Enc(Vec::new());
    mcp.string(1, tool);
    for (key, value) in args {
        let mut entry = Enc(Vec::new());
        entry.string(1, key);
        entry.bytes(2, value.as_bytes());
        mcp.message(2, &entry);
    }
    mcp.string(3, call_id);
    mcp.string(5, tool);
    let mut exec = Enc(Vec::new());
    exec.uint(1, id);
    exec.string(15, exec_id);
    exec.message(11, &mcp);
    client_message(SERVER_EXEC, &exec)
}

fn kv_server(id: u64, field: u32, key: &[u8], data: Option<&[u8]>) -> Vec<u8> {
    let mut args = Enc(Vec::new());
    args.bytes(1, key);
    if let Some(data) = data {
        args.bytes(2, data);
    }
    let mut kv = Enc(Vec::new());
    kv.uint(1, id);
    kv.message(field, &args);
    client_message(SERVER_KV, &kv)
}

#[test]
fn trailing_user_message_becomes_the_turn_action() {
    let bytes = run_request(
        &chat(vec![
            json!({"role": "system", "content": "be brief"}),
            json!({"role": "user", "content": "hi"}),
        ]),
        "model-x",
        "conv-1",
    )
    .unwrap();
    let client = Fields::parse(&bytes).unwrap();
    let run = client.message(CLIENT_RUN_REQUEST).unwrap().unwrap();
    let state = run.message(1).unwrap().unwrap();
    let roots: Vec<&[u8]> = state.bytes_all(1).collect();
    assert_eq!(
        roots.len(),
        1,
        "trailing user message is not repeated in the root"
    );
    let system: Value = serde_json::from_slice(roots[0]).unwrap();
    assert_eq!(system["role"], "system");
    let action = run.message(2).unwrap().unwrap();
    let user = action
        .message(1)
        .unwrap()
        .unwrap()
        .message(1)
        .unwrap()
        .unwrap();
    assert_eq!(user.string(1), "hi");
    assert_eq!(run.string(5), "conv-1");
}

#[test]
fn trailing_tool_result_resumes_with_every_message_in_the_root() {
    let bytes = run_request(
        &chat(vec![
            json!({"role": "user", "content": "read it"}),
            json!({"role": "assistant", "content": null, "tool_calls": []}),
            json!({"role": "tool", "tool_call_id": "c1", "content": "body"}),
        ]),
        "model-x",
        "conv-1",
    )
    .unwrap();
    let client = Fields::parse(&bytes).unwrap();
    let run = client.message(CLIENT_RUN_REQUEST).unwrap().unwrap();
    let state = run.message(1).unwrap().unwrap();
    let roots: Vec<Value> = state
        .bytes_all(1)
        .map(|bytes| serde_json::from_slice::<Value>(bytes).unwrap())
        .collect();
    assert_eq!(roots.len(), 3);
    assert_eq!(roots[2]["role"], "tool");
    let action = run.message(2).unwrap().unwrap();
    assert!(action.message(1).unwrap().is_none());
    assert!(action.message(2).unwrap().is_some());
}

#[test]
fn runs_that_cannot_be_resumed_are_rejected() {
    let cases = [
        (
            "trailing assistant message",
            json!({"role": "assistant", "content": "done"}),
        ),
        (
            "blank user message",
            json!({"role": "user", "content": "   "}),
        ),
        (
            "unsupported part",
            json!({"role": "user", "content": [{"type": "input_audio", "input_audio": {"data": "x"}}]}),
        ),
    ];
    for (label, message) in cases {
        assert!(
            run_request(&chat(vec![message]), "m", "c").is_err(),
            "{label}"
        );
    }
}

type DecodedRun = (Vec<Value>, String, Vec<(String, Vec<u8>)>);

/// Roots and the user action of an encoded run request.
fn decode_run(bytes: &[u8]) -> DecodedRun {
    let client = Fields::parse(bytes).unwrap();
    let run = client.message(CLIENT_RUN_REQUEST).unwrap().unwrap();
    let roots = run
        .message(1)
        .unwrap()
        .unwrap()
        .bytes_all(1)
        .map(|bytes| serde_json::from_slice::<Value>(bytes).unwrap())
        .collect();
    let user = run
        .message(2)
        .unwrap()
        .unwrap()
        .message(1)
        .unwrap()
        .unwrap()
        .message(1)
        .unwrap()
        .unwrap();
    let images = match user.message(3).unwrap() {
        Some(context) => context
            .messages(1)
            .unwrap()
            .into_iter()
            .map(|image| (image.string(7), image.bytes(8).unwrap().to_vec()))
            .collect(),
        None => Vec::new(),
    };
    (roots, user.string(1), images)
}

#[test]
fn history_images_become_placeholders_and_current_images_are_selected() {
    let data = STANDARD.encode(b"png-bytes");
    let inline =
        json!({"type": "image_url", "image_url": {"url": format!("data:image/png;base64,{data}")}});
    let bytes = run_request(
        &chat(vec![
            json!({"role": "user", "content": [{"type": "text", "text": "look"}, inline.clone()]}),
            json!({"role": "assistant", "content": "a cat"}),
            json!({"role": "user", "content": [
                {"type": "text", "text": "and this?"},
                inline,
                {"type": "image_url", "image_url": {"url": "https://example.com/x.png"}},
            ]}),
        ]),
        "m",
        "c",
    )
    .unwrap();
    let (roots, text, images) = decode_run(&bytes);
    assert_eq!(roots.len(), 2);
    assert_eq!(
        roots[0]["content"],
        json!([{"type": "text", "text": "look"}, {"type": "text", "text": IMAGE_PLACEHOLDER}]),
        "history image is replaced by text"
    );
    assert_eq!(
        text,
        format!("and this?\n{IMAGE_PLACEHOLDER}"),
        "an image held only by URL stays a placeholder"
    );
    assert_eq!(
        images,
        vec![("image/png".to_owned(), b"png-bytes".to_vec())]
    );

    let image_only = run_request(
        &chat(vec![json!({"role": "user", "content": [
            {"type": "image_url", "image_url": {"url": format!("data:image/jpeg;base64,{data}")}},
        ]})]),
        "m",
        "c",
    )
    .unwrap();
    let (_, text, images) = decode_run(&image_only);
    assert_eq!(text, "", "an image-only turn is still a valid user action");
    assert_eq!(images.len(), 1);
}

#[test]
fn tool_definitions_carry_schema_and_dial_provider_identifier() {
    let tools = [
        json!({"type": "function", "function": {"name": "read", "description": "Read a file", "parameters": {"type": "object"}}}),
        json!({"type": "function", "function": {"name": ""}}),
    ];
    let defs = tool_definitions(&tools).unwrap();
    assert_eq!(defs.len(), 1, "unnamed tools are skipped");
    let def = Fields::parse(&defs[0]).unwrap();
    assert_eq!(def.string(1), "read");
    assert_eq!(def.string(4), "dial");
    assert_eq!(def.string(5), "read");
    let schema: Value = serde_json::from_slice(def.bytes(3).unwrap()).unwrap();
    assert_eq!(schema, json!({"type": "object"}));
}

#[test]
fn mcp_argument_values_decode_json_and_nested_json_text() {
    assert_eq!(decode_arg(b"3"), json!(3));
    assert_eq!(decode_arg(br#""{\"a\":1}""#), json!({"a": 1}));
    assert_eq!(decode_arg(b"not json"), json!("not json"));
}

#[test]
fn mcp_call_becomes_a_tool_call_answered_with_a_handoff() {
    let sent = RefCell::new(Vec::new());
    let send = |bytes: Vec<u8>| {
        sent.borrow_mut().push(bytes);
        Ok(())
    };
    let mut session = Session::new(&send, Vec::new());
    let events = session
        .feed(&mcp_exec(
            7,
            "e1",
            "call-1",
            "read",
            &[("path", "\"a.txt\""), ("limit", "3")],
        ))
        .unwrap();
    assert_eq!(session.tool_calls.len(), 1);
    let call = &session.tool_calls[0];
    assert_eq!(call.id, "call-1");
    assert_eq!(call.name, "read");
    assert_eq!(call.arguments, json!({"path": "a.txt", "limit": 3}));
    assert!(!session.turn_ended);
    assert!(
        matches!(events.as_slice(), [Emit::Event(StreamEvent::ToolCallComplete {
        index: 0, id, name, arguments,
    })] if id == &call.id && name == &call.name && serde_json::from_str::<Value>(arguments).unwrap() == call.arguments)
    );
    let sent = sent.borrow();
    assert_eq!(sent.len(), 1);
    let reply = Fields::parse(&sent[0]).unwrap();
    let exec = reply.message(CLIENT_EXEC).unwrap().unwrap();
    assert_eq!(exec.uint(1), 7);
    assert_eq!(exec.string(15), "e1");
    assert!(exec.message(11).unwrap().is_some());
}

#[test]
fn unsupported_exec_is_thrown_back_and_the_stream_closed() {
    let sent = RefCell::new(Vec::new());
    let send = |bytes: Vec<u8>| {
        sent.borrow_mut().push(bytes);
        Ok(())
    };
    let mut session = Session::new(&send, Vec::new());
    let mut exec = Enc(Vec::new());
    exec.uint(1, 4);
    session.feed(&client_message(SERVER_EXEC, &exec)).unwrap();
    let sent = sent.borrow();
    assert_eq!(sent.len(), 2);
    let control = Fields::parse(&sent[0]).unwrap();
    let throw = control
        .message(CLIENT_CONTROL)
        .unwrap()
        .unwrap()
        .message(2)
        .unwrap()
        .unwrap();
    assert_eq!(throw.uint(1), 4);
    assert_eq!(throw.string(4), "exec_variant_unsupported");
    let close = Fields::parse(&sent[1]).unwrap();
    let stream_close = close
        .message(CLIENT_CONTROL)
        .unwrap()
        .unwrap()
        .message(1)
        .unwrap()
        .unwrap();
    assert_eq!(stream_close.uint(1), 4);
}

#[test]
fn kv_blobs_round_trip_within_a_turn() {
    let sent = RefCell::new(Vec::new());
    let send = |bytes: Vec<u8>| {
        sent.borrow_mut().push(bytes);
        Ok(())
    };
    let mut session = Session::new(&send, Vec::new());
    session.feed(&kv_server(2, 3, b"k", Some(b"v"))).unwrap();
    session.feed(&kv_server(3, 2, b"k", None)).unwrap();
    session.feed(&kv_server(4, 2, b"missing", None)).unwrap();
    let sent = sent.borrow();
    assert_eq!(sent.len(), 3);
    let set = Fields::parse(&sent[0])
        .unwrap()
        .message(CLIENT_KV)
        .unwrap()
        .unwrap();
    assert_eq!(set.uint(1), 2);
    assert!(set.message(3).unwrap().is_some());
    let got = Fields::parse(&sent[1])
        .unwrap()
        .message(CLIENT_KV)
        .unwrap()
        .unwrap();
    assert_eq!(got.message(2).unwrap().unwrap().bytes(1), Some(&b"v"[..]));
    let missing = Fields::parse(&sent[2])
        .unwrap()
        .message(CLIENT_KV)
        .unwrap()
        .unwrap();
    assert_eq!(missing.message(2).unwrap().unwrap().bytes(1), None);
}

#[test]
fn text_reasoning_and_turn_usage_map_to_reply_fields() {
    let send = |_: Vec<u8>| Ok(());
    let mut session = Session::new(&send, Vec::new());
    let mut thinking = Enc(Vec::new());
    thinking.string(1, "hmm");
    let first = session.feed(&text_delta(1, "Hel")).unwrap();
    assert!(matches!(first.as_slice(), [Emit::Text(text)] if text == "Hel"));
    let second = session.feed(&update(4, &thinking)).unwrap();
    assert!(
        matches!(second.as_slice(), [Emit::Event(StreamEvent::Reasoning(text))] if text == "hmm")
    );
    session.feed(&text_delta(1, "lo")).unwrap();
    session.feed(&turn_ended(10, 5)).unwrap();
    let reply = session.finish();
    assert_eq!(reply.text, "Hello");
    assert_eq!(reply.reasoning, "hmm");
    assert_eq!(reply.finish_reason, "stop");
    assert_eq!(reply.prompt_tokens, Some(10));
    assert_eq!(reply.completion_tokens, Some(5));
    assert_eq!(reply.cached_prompt_tokens, Some(4));
    assert_eq!(reply.cache_creation_tokens, Some(2));
    assert_eq!(reply.reasoning_tokens, Some(1));
}

#[test]
fn connect_error_codes_map_to_dial_error_classes() {
    let class = |code: &str| connect_failure(code, "x").map(|c| c.class);
    assert!(matches!(class("unavailable"), Some(ErrorClass::Transient)));
    assert!(matches!(
        class("deadline_exceeded"),
        Some(ErrorClass::Transient)
    ));
    assert!(matches!(
        class("resource_exhausted"),
        Some(ErrorClass::RateLimited { retry_after: None })
    ));
    assert!(matches!(class("permission_denied"), Some(ErrorClass::Auth)));
    assert!(class("invalid_argument").is_none());
}

#[test]
fn trailer_errors_are_classified_and_malformed_trailers_fail() {
    trailer_error(b"").unwrap();
    trailer_error(b"{}").unwrap();
    let error = trailer_error(br#"{"error":{"code":"aborted","message":"stop"}}"#).unwrap_err();
    assert!(matches!(
        error.downcast_ref::<Classified>().unwrap().class,
        ErrorClass::Transient
    ));
    let error =
        trailer_error(br#"{"error":{"code":"resource_exhausted","message":"quota"}}"#).unwrap_err();
    assert!(matches!(
        error.downcast_ref::<Classified>().unwrap().class,
        ErrorClass::RateLimited { .. }
    ));
    let error =
        trailer_error(br#"{"error":{"code":"invalid_argument","message":"bad"}}"#).unwrap_err();
    assert!(error.downcast_ref::<Classified>().is_none());
    assert!(error.to_string().contains("bad"));
    assert!(trailer_error(b"not json").is_err());
}

/// Reads one HTTP/1.1 request and returns its path, `Authorization` header and body.
fn read_request(stream: &mut TcpStream) -> (String, String, Vec<u8>) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let path = line.split_whitespace().nth(1).unwrap().to_owned();
    let mut length = 0usize;
    let mut auth = String::new();
    loop {
        let mut header = String::new();
        reader.read_line(&mut header).unwrap();
        let header = header.trim_end();
        if header.is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse().unwrap();
            } else if name.eq_ignore_ascii_case("authorization") {
                value.trim().clone_into(&mut auth);
            }
        }
    }
    let mut body = vec![0u8; length];
    reader.read_exact(&mut body).unwrap();
    (path, auth, body)
}

/// A JWT-shaped access token, so the transport uses it without an API-key exchange.
fn jwt(subject: &str) -> String {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let payload = URL_SAFE_NO_PAD.encode(json!({"sub": subject}).to_string());
    format!("h.{payload}.s")
}

/// What the fake server saw: every run request's conversation id, every RunSSE
/// `Authorization` header, and every API-key exchange `Authorization` header, in order.
#[derive(Default)]
struct Seen {
    conversations: Vec<String>,
    run_auth: Vec<String>,
    exchanges: Vec<String>,
}

/// Fake Cursor server. Each RunSSE waits for its run request to arrive through BidiAppend (so
/// the upload is proven) and then streams the next entry of `runs`; the last entry repeats.
/// `/auth/exchange_user_api_key` answers with `exchanged` as the access token.
fn spawn_fake_server(runs: Vec<Vec<u8>>, exchanged: String) -> (String, Arc<Mutex<Seen>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Seen::default()));
    let runs = Arc::new(Mutex::new(std::collections::VecDeque::from(runs)));
    let (ready_tx, ready_rx) = mpsc::channel::<()>();
    let ready_rx = Arc::new(Mutex::new(ready_rx));
    let server_seen = Arc::clone(&seen);
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let seen = Arc::clone(&server_seen);
            let ready_tx = ready_tx.clone();
            let ready_rx = Arc::clone(&ready_rx);
            let runs = Arc::clone(&runs);
            let exchanged = exchanged.clone();
            thread::spawn(move || {
                let (path, auth, body) = read_request(&mut stream);
                let response = if path.ends_with("BidiAppend") {
                    let envelope = Fields::parse(&body).unwrap();
                    let data = envelope.bytes(4).unwrap_or(&[]);
                    if let Some(run) = Fields::parse(data)
                        .unwrap()
                        .message(CLIENT_RUN_REQUEST)
                        .unwrap()
                    {
                        seen.lock().unwrap().conversations.push(run.string(5));
                        let _ = ready_tx.send(());
                    }
                    Vec::new()
                } else if path.ends_with(API_KEY_EXCHANGE_PATH) {
                    seen.lock().unwrap().exchanges.push(auth);
                    json!({"accessToken": exchanged}).to_string().into_bytes()
                } else {
                    seen.lock().unwrap().run_auth.push(auth);
                    let _ = ready_rx
                        .lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(5));
                    let mut runs = runs.lock().unwrap();
                    if runs.len() > 1 {
                        runs.pop_front().unwrap()
                    } else {
                        runs.front().cloned().unwrap_or_default()
                    }
                };
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: application/connect+proto\r\nConnection: close\r\n\r\n",
                    response.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&response);
            });
        }
    });
    (format!("http://{addr}"), seen)
}

fn reply_frames(text: &str) -> Vec<u8> {
    let mut frames = frame(0, &text_delta(1, text)).unwrap();
    frames.extend(frame(0, &turn_ended(7, 3)).unwrap());
    frames.extend(frame(FLAG_END_STREAM, b"{}").unwrap());
    frames
}

fn exhausted_frames(text_first: Option<&str>) -> Vec<u8> {
    let mut frames = text_first
        .map(|text| frame(0, &text_delta(1, text)).unwrap())
        .unwrap_or_default();
    frames.extend(
        frame(
            FLAG_END_STREAM,
            br#"{"error":{"code":"resource_exhausted","message":"quota"}}"#,
        )
        .unwrap(),
    );
    frames
}

fn run_once(base: &str, auth: &str, session_id: Option<&str>) -> Result<Reply> {
    let route = Route {
        cwd: None,
        approval: None,
        protocol: ApiProtocol::Cursor,
        base_url: base,
        model: "model-x",
        auth: Some(auth),
        account_id: None,
        headers: &[],
        project_id: None,
        allow_insecure: true,
        session_id,
        request_id: None,
    };
    exchange(
        &route,
        Exchange::test(
            &chat(vec![json!({"role": "user", "content": "hi"})]),
            30,
            &mut None,
            &mut |_| true,
        ),
    )
}

#[test]
fn fake_server_receives_the_run_request_and_streams_the_reply() {
    let (base, seen) = spawn_fake_server(vec![reply_frames("hello")], String::new());
    let token = jwt("fake-server");
    let reply = run_once(&base, &token, Some("conv-plain")).unwrap();
    assert_eq!(reply.text, "hello");
    assert_eq!(reply.finish_reason, "stop");
    assert_eq!(reply.prompt_tokens, Some(7));
    let seen = seen.lock().unwrap();
    assert_eq!(seen.conversations, ["conv-plain"]);
    assert_eq!(seen.run_auth, [format!("Bearer {token}")]);
    assert!(seen.exchanges.is_empty(), "a JWT is used as is");
}

#[test]
fn api_keys_are_exchanged_once_and_the_access_token_reused() {
    let access = jwt("exchanged");
    let (base, seen) = spawn_fake_server(vec![reply_frames("ok")], access.clone());
    for _ in 0..2 {
        assert_eq!(
            run_once(&base, "key_opaque_api_key", None).unwrap().text,
            "ok"
        );
    }
    let seen = seen.lock().unwrap();
    assert_eq!(seen.exchanges, ["Bearer key_opaque_api_key"]);
    assert_eq!(
        seen.run_auth,
        [format!("Bearer {access}"), format!("Bearer {access}")]
    );
}

#[test]
fn resource_exhausted_before_output_retries_once_on_a_fresh_conversation() {
    let token = jwt("rotation");

    // Exhausted, then served on a fresh id; the next turn keeps the fresh id.
    let (base, seen) = spawn_fake_server(
        vec![
            exhausted_frames(None),
            reply_frames("one"),
            reply_frames("two"),
        ],
        String::new(),
    );
    assert_eq!(
        run_once(&base, &token, Some("conv-rotate-ok"))
            .unwrap()
            .text,
        "one"
    );
    assert_eq!(
        run_once(&base, &token, Some("conv-rotate-ok"))
            .unwrap()
            .text,
        "two"
    );
    let ids = seen.lock().unwrap().conversations.clone();
    assert_eq!(ids.len(), 3, "{ids:?}");
    assert_eq!(ids[0], "conv-rotate-ok");
    assert_ne!(ids[1], ids[0], "the retry uses a fresh conversation id");
    assert_eq!(ids[2], ids[1], "later turns stay on the rotated id");

    // Exhausted again on the fresh id: surfaced, and the next turn does not rotate again.
    let (base, seen) = spawn_fake_server(vec![exhausted_frames(None)], String::new());
    for _ in 0..2 {
        let error = run_once(&base, &token, Some("conv-rotate-fail")).unwrap_err();
        assert!(is_resource_exhausted(&error), "{error:#}");
    }
    let ids = seen.lock().unwrap().conversations.clone();
    assert_eq!(ids.len(), 3, "{ids:?}");
    assert_eq!(ids[0], "conv-rotate-fail");
    assert_ne!(ids[1], ids[0]);
    assert_eq!(ids[2], ids[1], "a failing rotation is not rotated again");

    // Output already reached the caller: no retry.
    let (base, seen) = spawn_fake_server(vec![exhausted_frames(Some("partial"))], String::new());
    let error = run_once(&base, &token, Some("conv-rotate-emitted")).unwrap_err();
    assert!(is_resource_exhausted(&error), "{error:#}");
    assert_eq!(seen.lock().unwrap().conversations, ["conv-rotate-emitted"]);
}

/// Appends and heartbeats in one exchange share the uplink agent, so a keep-alive server sees
/// them on a single connection instead of one connection per append.
#[test]
fn uplink_appends_reuse_one_connection() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let mut connections = 0;
        let mut requests = 0;
        listener.set_nonblocking(true).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while requests < 3 && std::time::Instant::now() < deadline {
            let mut stream = match listener.accept() {
                Ok((stream, _)) => stream,
                Err(_) => {
                    thread::sleep(Duration::from_millis(5));
                    continue;
                }
            };
            stream.set_nonblocking(false).unwrap();
            connections += 1;
            while requests < 3 {
                let (path, _, _) = read_request(&mut stream);
                assert!(path.ends_with("BidiAppend"), "{path}");
                requests += 1;
                stream
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
                    .unwrap();
            }
        }
        (connections, requests)
    });
    let url = format!("http://{addr}{BIDI_APPEND_PATH}");
    let interrupt = Arc::new(AtomicBool::new(false));
    let ctx = UplinkCtx {
        agent: crate::llm::agent_for(
            &url,
            APPEND_BASE_TIMEOUT_SECS,
            Some(Arc::clone(&interrupt)),
            None,
        ),
        url,
        token: "test-token".into(),
        headers: Vec::new(),
        request_id: "request-1".into(),
        interrupt,
        stop: Arc::new(AtomicBool::new(false)),
        failure: Arc::new(Mutex::new(None)),
    };
    for seqno in 0..3 {
        append(&ctx, seqno, &heartbeat_message()).unwrap();
    }
    assert_eq!(server.join().unwrap(), (1, 3));
}
