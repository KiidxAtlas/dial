use super::*;

#[test]
fn native_anthropic_streams_text_thinking_tools_usage_and_preserves_signed_replay() {
    let server = fake::serve(vec![Script::Sse(anthropic_sse(&thinking_tool_events()))]);
    let mut remote = backend(anthropic_endpoint(&server.url));
    let mut text = Vec::new();
    let mut events = Vec::new();
    let reply = remote
        .chat_with_control_events(
            None,
            &request(),
            crate::llm::Limits {
                timeout_secs: 5,
                interrupt: Arc::new(AtomicBool::new(false)),
            },
            Some(&mut |piece| {
                text.push(piece.to_owned());
                true
            }),
            &mut |_| {},
            &mut |event| {
                events.push(event.clone());
                true
            },
        )
        .unwrap();
    assert_eq!(text, ["Reading ", "now."]);
    assert_eq!(reply.text, "Reading now.");
    assert_eq!(reply.reasoning, "consider the file");
    assert_eq!(reply.tool_calls[0].arguments, json!({"path":"a.rs"}));
    assert_eq!(reply.finish_reason, "tool_calls");
    assert_eq!(
        (reply.prompt_tokens, reply.completion_tokens),
        (Some(31), Some(19))
    );
    assert_eq!(
        (reply.cached_prompt_tokens, reply.cache_creation_tokens),
        (Some(11), Some(13))
    );
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, llm::StreamEvent::Reasoning(_)))
            .count(),
        2
    );
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, llm::StreamEvent::ToolArguments { .. }))
            .count(),
        2
    );
    let body = fake::body(&server.requests()[0]);
    assert_eq!(body["stream"], true);
    let mut req = request();
    req.messages = vec![
        llm::assistant_message(&reply),
        llm::tool_message("call-a", "contents"),
    ];
    let replay = anthropic_request("claude-test", &req).unwrap();
    assert_eq!(
        replay["messages"][0]["content"][0]["signature"],
        "signed-block"
    );
    assert_eq!(replay["messages"][1]["content"][0]["tool_use_id"], "call-a");
}

#[test]
fn incomplete_anthropic_stream_retries_without_returning_partial_calls() {
    let events = thinking_tool_events();
    let mut missing_reason = events.clone();
    missing_reason.remove(missing_reason.len() - 2);
    let mut open_call = events[..12].to_vec();
    open_call.push(json!({"type":"message_stop"}));
    for incomplete in [
        events[..events.len() - 1].to_vec(),
        missing_reason,
        open_call,
    ] {
        let server = fake::serve(vec![
            Script::Sse(anthropic_sse(&incomplete)),
            Script::Sse(anthropic_sse(&events)),
        ]);
        let mut remote = backend(anthropic_endpoint(&server.url));
        let mut notices = Vec::new();
        let reply = remote
            .chat_with_control(
                None,
                &request(),
                5,
                Some(&mut |_| true),
                &mut |n| notices.push(n.to_owned()),
                Arc::new(AtomicBool::new(false)),
            )
            .unwrap();
        let requests = server.requests();
        assert_eq!(requests.len(), 2);
        assert_eq!(reply.tool_calls.len(), 1);
        assert_eq!(reply.tool_calls[0].arguments, json!({"path":"a.rs"}));
        assert!(
            notices
                .iter()
                .any(|n| n.contains("discarding the partial reply"))
        );
        assert_eq!(fake::body(&requests[0]), fake::body(&requests[1]));
    }
}

#[test]
fn incomplete_anthropic_stream_stops_at_existing_retry_bound() {
    let events = thinking_tool_events();
    let server = fake::serve(
        (0..10)
            .map(|_| Script::Sse(anthropic_sse(&events[..events.len() - 1])))
            .collect(),
    );
    let mut remote = backend(anthropic_endpoint(&server.url));
    let error = remote
        .chat(None, &request(), 5, Some(&mut |_| true))
        .unwrap_err();
    assert!(error.to_string().contains("after 10 attempts"), "{error:#}");
    assert_eq!(server.requests().len(), 10);
}

#[test]
fn native_anthropic_stalls_and_ping_only_streams_retry() {
    Patience::with_test_idle_limit(Duration::from_millis(200));
    let events = thinking_tool_events();
    let ping = anthropic_sse(&[json!({"type":"ping"})]);
    {
        // Pings before message_start are not liveness; after it they are (see the next test).
        let mut pieces = vec![String::new()];
        // Long enough to outlast the setup budget, so a ping-only stream ends by the idle limit, not EOF.
        pieces.extend(std::iter::repeat_n(ping.clone(), 250));
        let server = fake::serve(vec![
            Script::SseSlow {
                pieces,
                pause: Duration::from_millis(10),
            },
            Script::Sse(anthropic_sse(&events)),
        ]);
        let mut remote = backend(anthropic_endpoint(&server.url));
        let mut notices = Vec::new();
        let reply = remote
            .chat_with_control(
                None,
                &request(),
                1,
                Some(&mut |_| true),
                &mut |n| notices.push(n.to_owned()),
                Arc::new(AtomicBool::new(false)),
            )
            .unwrap();
        assert_eq!(reply.tool_calls.len(), 1);
        assert!(
            notices.iter().any(|n| n.contains("idle limit")),
            "{notices:?}"
        );
        assert!(
            notices
                .iter()
                .any(|n| n.contains("before message start") && n.contains("keep-alive received")),
            "{notices:?}"
        );
        assert_eq!(server.requests().len(), 2);
    }
    for script in [
        Script::Stall {
            // Silence beyond the setup budget: the client's deadline, not end-of-stream, ends this attempt.
            silence: Duration::from_millis(2000),
        },
        Script::StallAfter {
            first: anthropic_sse(&events[..12]),
            silence: Duration::from_millis(320),
        },
    ] {
        // The open tool call below may go quiet, so its bound is the reasoning patience.
        Patience::with_test_reasoning_limit(Duration::from_millis(200));
        let server = fake::serve(vec![script, Script::Sse(anthropic_sse(&events))]);
        let mut remote = backend(anthropic_endpoint(&server.url));
        let reply = remote
            .chat(None, &request(), 1, Some(&mut |_| true))
            .unwrap();
        assert_eq!(reply.tool_calls.len(), 1);
        assert_eq!(reply.tool_calls[0].arguments, json!({"path":"a.rs"}));
        assert_eq!(server.requests().len(), 2);
    }
}

#[test]
fn native_anthropic_keepalives_hold_a_started_message_past_the_idle_limit() {
    // After message_start, Anthropic may send only pings before the first block, or while it
    // buffers a large tool call's input. Advance the request's clock only after the parser
    // acknowledges the previous event: scheduler delays and TCP packet coalescing must not compete
    // with a 200 ms wall-clock idle deadline.
    let idle = Duration::from_millis(200);
    // Pings right after message_start, pings while a tool call is open, and the empty thinking
    // deltas that replace pings during long thinking.
    let ping = json!({"type":"ping"});
    let thinking = json!({"type":"content_block_delta","index":0,
        "delta":{"type":"thinking_delta","thinking":""}});
    for (prefix, keepalive) in [(1, &ping), (11, &ping), (4, &thinking)] {
        let (clock, progress) = llm::cancel::TestClock::new();
        let (send, pieces) = std::sync::mpsc::channel();
        let server = fake::serve(vec![Script::SseControlled(pieces)]);
        let url = server.url.clone();
        let (reply, notices) = std::thread::scope(move |scope| {
            let request_clock = clock.clone();
            let call = scope.spawn(move || {
                Patience::with_test_idle_limit(idle);
                request_clock.install();
                let mut remote = backend(anthropic_endpoint(&url));
                let mut notices = Vec::new();
                let reply = remote.chat_with_control(
                    None,
                    &request(),
                    1,
                    Some(&mut |_| true),
                    &mut |n| notices.push(n.to_owned()),
                    Arc::new(AtomicBool::new(false)),
                );
                (reply, notices)
            });
            let events = thinking_tool_events();
            let acknowledge = || {
                progress.recv_timeout(Duration::from_secs(10)).expect(
                    "the stream parser must acknowledge progress before the next clock step",
                );
            };
            for event in &events[..prefix] {
                send.send(anthropic_sse(std::slice::from_ref(event)))
                    .unwrap();
                acknowledge();
            }
            let step = Duration::from_millis(100);
            let pings = 12;
            assert!(
                step * pings > idle,
                "ping-only silence must cross the idle limit"
            );
            for _ in 0..pings {
                clock.advance(step);
                send.send(anthropic_sse(std::slice::from_ref(keepalive)))
                    .unwrap();
                acknowledge();
            }
            // Pings are not guaranteed to repeat: one may be followed by a long silence.
            clock.advance(idle * 10);
            std::thread::sleep(Duration::from_millis(400));
            send.send(anthropic_sse(&events[prefix..])).unwrap();
            drop(send);
            call.join().expect("provider call thread")
        });
        let reply = reply
            .unwrap_or_else(|error| panic!("prefix {prefix}: {error:#}; notices: {notices:?}"));
        assert_eq!(reply.tool_calls[0].arguments, json!({"path":"a.rs"}));
        assert!(notices.is_empty(), "prefix {prefix}: {notices:?}");
        assert_eq!(
            server.requests().len(),
            1,
            "prefix {prefix}: a live message is not retried"
        );
    }
}

#[test]
fn native_anthropic_noop_events_cannot_keep_a_failed_tool_round_waiting() {
    Patience::with_test_idle_limit(Duration::from_millis(200));
    let events = thinking_tool_events();
    // Stall after an open tool call, with valid but output-free events arriving.
    // The failed browser result is already in the request for this model round.
    for (prefix, noise) in [
        (
            12,
            json!({"type":"content_block_delta","index":2,
            "delta":{"type":"input_json_delta","partial_json":""}}),
        ),
        (
            8,
            json!({"type":"content_block_delta","index":1,
            "delta":{"type":"text_delta","text":""}}),
        ),
        (
            4,
            json!({"type":"content_block_delta","index":0,
            "delta":{"type":"signature_delta","signature":""}}),
        ),
        (
            12,
            json!({"type":"message_delta","delta":{},"usage":{"output_tokens":0}}),
        ),
    ] {
        let mut pieces = vec![anthropic_sse(&events[..prefix])];
        // An open text block (prefix 8) keeps the short idle limit; the other phases may go quiet
        // and are bounded by the reasoning patience (zero restores its default).
        Patience::with_test_reasoning_limit(Duration::from_millis(if prefix == 8 {
            0
        } else {
            200
        }));
        // The noise must outlast the 200ms idle limit. A stream that closes first is an incomplete-stream
        // retry, not the idle path this case asserts, so the two would race on a loaded machine.
        pieces.extend(std::iter::repeat_n(anthropic_sse(&[noise]), 60));
        let server = fake::serve(vec![
            Script::SseSlow {
                pieces,
                pause: Duration::from_millis(10),
            },
            Script::Sse(anthropic_sse(&events)),
        ]);
        let mut remote = backend(anthropic_endpoint(&server.url));
        let mut req = request();
        req.messages
            .push(json!({"role":"assistant","content":null,"tool_calls":[
                {"id":"browser-failed","type":"function","function":{
                    "name":"browser","arguments":"{}"}}
            ]}));
        req.messages.push(llm::tool_message(
            "browser-failed",
            "Connection refused (os error 61)",
        ));
        let mut notices = Vec::new();
        let reply = remote
            .chat_with_control(
                None,
                &req,
                1,
                Some(&mut |_| true),
                &mut |n| notices.push(n.to_owned()),
                Arc::new(AtomicBool::new(false)),
            )
            .unwrap();
        assert!(
            notices.iter().any(|n| n.contains("idle limit")),
            "{notices:?}"
        );
        assert_eq!(server.requests().len(), 2);
        assert_eq!(reply.tool_calls.len(), 1);
        assert_eq!(reply.tool_calls[0].arguments, json!({"path":"a.rs"}));
    }
}

#[test]
fn native_anthropic_meaningful_deltas_extend_idle_deadline() {
    // Leave scheduling headroom on shared runners while keeping the complete stream
    // longer than the idle budget: meaningful deltas must extend it to finish once.
    Patience::with_test_idle_limit(Duration::from_secs(1));
    let events = thinking_tool_events();
    let mut pieces = vec![anthropic_sse(&events[..12])];
    pieces.extend(std::iter::repeat_n(
        anthropic_sse(&[json!({
            "type":"content_block_delta","index":2,
            "delta":{"type":"input_json_delta","partial_json":" "}
        })]),
        40,
    ));
    pieces.push(anthropic_sse(&events[12..]));
    let server = fake::serve(vec![Script::SseSlow {
        pieces,
        pause: Duration::from_millis(50),
    }]);
    let mut remote = backend(anthropic_endpoint(&server.url));
    let mut notices = Vec::new();
    let reply = remote
        .chat_with_control(
            None,
            &request(),
            1,
            Some(&mut |_| true),
            &mut |n| notices.push(n.to_owned()),
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
    assert!(
        !notices.iter().any(|n| n.contains("idle limit")),
        "{notices:?}"
    );
    assert_eq!(server.requests().len(), 1);
    assert_eq!(reply.tool_calls[0].arguments, json!({"path":"a.rs"}));
}

#[test]
fn native_anthropic_transient_stream_errors_retry_and_remain_bounded() {
    let events = thinking_tool_events();
    for kind in ["overloaded_error", "api_error", "rate_limit_error"] {
        let mut partial = events[..12].to_vec();
        partial.push(json!({"type":"error","error":{
            "type":kind,"message":"anth-secret SECRET-PROMPT"
        }}));
        let server = fake::serve(vec![
            Script::Sse(anthropic_sse(&partial)),
            Script::Sse(anthropic_sse(&events)),
        ]);
        let mut remote = backend(anthropic_endpoint(&server.url));
        let mut notices = Vec::new();
        let reply = remote
            .chat_with_control(
                None,
                &request(),
                5,
                Some(&mut |_| true),
                &mut |n| notices.push(n.to_owned()),
                Arc::new(AtomicBool::new(false)),
            )
            .unwrap();
        assert_eq!(reply.tool_calls.len(), 1);
        assert!(
            notices
                .iter()
                .any(|n| n.contains("discarding the partial reply"))
        );
        assert!(!notices.join(" ").contains("anth-secret"));
        assert!(!notices.join(" ").contains("SECRET-PROMPT"));
        let requests = server.requests();
        assert_eq!(requests.len(), 2);
        assert_eq!(fake::body(&requests[0]), fake::body(&requests[1]));
    }
    let error_event = anthropic_sse(&[json!({"type":"error","error":{
        "type":"overloaded_error","message":"anth-secret SECRET-PROMPT"
    }})]);
    let server = fake::serve((0..10).map(|_| Script::Sse(error_event.clone())).collect());
    let mut remote = backend(anthropic_endpoint(&server.url));
    let error = remote
        .chat(None, &request(), 5, Some(&mut |_| true))
        .unwrap_err();
    assert!(error.to_string().contains("after 10 attempts"));
    assert!(!error.to_string().contains("anth-secret"));
    assert!(!error.to_string().contains("SECRET-PROMPT"));
    assert_eq!(server.requests().len(), 10);
}

#[test]
fn native_anthropic_post_response_failures_never_replay_and_cancel_is_typed() {
    let events = thinking_tool_events();
    for script in [
        Script::Sse("data: not-json\n\n".into()),
        Script::Sse("data: {\"type\":\"error\",\"error\":{\"type\":\"invalid_request_error\",\"message\":\"anth-secret SECRET-PROMPT\"}}\n\n".into()),
    ] {
        let server = fake::serve(vec![script]);
        let mut remote = backend(anthropic_endpoint(&server.url));
        let error = remote.chat(None, &request(), 5, Some(&mut |_| true)).unwrap_err();
        assert!(!llm::is_transient(&error));
        assert!(!error.to_string().contains("anth-secret") && !error.to_string().contains("SECRET-PROMPT"));
        assert_eq!(server.requests().len(), 1);
    }
    let server = fake::serve(vec![Script::Sse(anthropic_sse(&events))]);
    let mut remote = backend(anthropic_endpoint(&server.url));
    let error = remote
        .chat_with_control_events(
            None,
            &request(),
            crate::llm::Limits {
                timeout_secs: 5,
                interrupt: Arc::new(AtomicBool::new(false)),
            },
            Some(&mut |_| true),
            &mut |_| {},
            &mut |_| false,
        )
        .unwrap_err();
    assert!(error.downcast_ref::<llm::Interrupted>().is_some());
    assert_eq!(server.requests().len(), 1);
}

#[test]
fn native_anthropic_interrupt_abandons_one_live_stream() {
    let server = fake::serve(vec![Script::Drip {
        pause: Duration::from_millis(20),
        count: 100,
    }]);
    let mut remote = backend(anthropic_endpoint(&server.url));
    let interrupt = Arc::new(AtomicBool::new(false));
    let flag = interrupt.clone();
    let trigger = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(150));
        flag.store(true, Ordering::SeqCst);
    });
    let started = Instant::now();
    let error = remote
        .chat_with_control(
            None,
            &request(),
            3600,
            Some(&mut |_| true),
            &mut |_| {},
            interrupt,
        )
        .unwrap_err();
    trigger.join().unwrap();
    assert!(error.downcast_ref::<llm::Interrupted>().is_some());
    assert!(started.elapsed() < Duration::from_secs(2));
    assert_eq!(server.requests().len(), 1);
}

#[test]
fn anthropic_output_limit_inside_a_tool_call_is_not_resent_as_a_disconnect() {
    let events = thinking_tool_events();
    // Everything up to the first piece of the call's input; the block is never closed.
    let mut cut = events[..12].to_vec();
    cut.push(json!({"type":"message_delta","delta":{"stop_reason":"max_tokens"},"usage":{"output_tokens":8192}}));
    let without_stop = cut.clone();
    cut.push(json!({"type":"message_stop"}));
    Patience::with_test_idle_limit(Duration::from_millis(200));
    Patience::with_test_reasoning_limit(Duration::from_millis(200));
    for (label, script) in [
        ("message_stop", Script::Sse(anthropic_sse(&cut))),
        ("closed early", Script::Sse(anthropic_sse(&without_stop))),
        (
            "stalled before message_stop",
            Script::StallAfter {
                first: anthropic_sse(&without_stop),
                silence: Duration::from_millis(1500),
            },
        ),
    ] {
        let server = fake::serve(vec![script]);
        let mut remote = backend(anthropic_endpoint(&server.url));
        let reply = remote
            .chat(None, &request(), 5, Some(&mut |_| true))
            .unwrap();
        assert_eq!(reply.finish_reason, "length", "{label}");
        assert_eq!(reply.completion_tokens, Some(8192), "{label}");
        assert!(reply.tool_calls[0].malformed_arguments, "{label}");
        assert_eq!(server.requests().len(), 1, "{label}");
    }
}
