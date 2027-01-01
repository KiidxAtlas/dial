use super::*;
use std::io::Cursor;
use std::time::Duration;

fn far() -> Patience {
    Patience::new(None, Duration::from_secs(60))
}

fn events(raw: &[u8]) -> Result<Vec<String>> {
    let mut seen = Vec::new();
    read_events(Cursor::new(raw.to_vec()), 1 << 20, 1 << 16, far(), |data| {
        seen.push(data.to_string());
        Ok(data == "[DONE]")
    })?;
    Ok(seen)
}

#[test]
fn connection_loss_and_timeouts_are_classified_as_incomplete_streams() {
    struct Fails(ErrorKind);
    impl Read for Fails {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::new(self.0, "Peer disconnected"))
        }
    }
    for kind in [
        ErrorKind::UnexpectedEof,
        ErrorKind::ConnectionReset,
        ErrorKind::ConnectionAborted,
        ErrorKind::BrokenPipe,
        ErrorKind::TimedOut,
        ErrorKind::InvalidData,
        ErrorKind::Other,
    ] {
        let error = read_events(Fails(kind), 1024, 1024, far(), |_| Ok(false)).unwrap_err();
        let reconnect = matches!(
            kind,
            ErrorKind::UnexpectedEof
                | ErrorKind::ConnectionReset
                | ErrorKind::ConnectionAborted
                | ErrorKind::BrokenPipe
        );
        assert_eq!(
            error.downcast_ref::<IncompleteStream>().is_some(),
            reconnect,
            "{kind:?}: {error:#}"
        );
        assert_eq!(
            error.downcast_ref::<StalledStream>().is_some(),
            kind == ErrorKind::TimedOut
        );
    }
}

#[test]
fn a_disconnect_inside_gzip_decoding_is_an_incomplete_stream() {
    struct Gzip(ErrorKind);
    impl Read for Gzip {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            let inner = std::io::Error::new(self.0, "Peer disconnected");
            Err(std::io::Error::other(ureq::Error::Decompress(
                "gzip", inner,
            )))
        }
    }
    let lost = read_events(Gzip(ErrorKind::UnexpectedEof), 1024, 1024, far(), |_| {
        Ok(false)
    })
    .unwrap_err();
    assert!(
        lost.downcast_ref::<IncompleteStream>().is_some(),
        "{lost:#}"
    );
    let corrupt = read_events(Gzip(ErrorKind::InvalidData), 1024, 1024, far(), |_| {
        Ok(false)
    })
    .unwrap_err();
    assert!(
        corrupt.downcast_ref::<IncompleteStream>().is_none(),
        "{corrupt:#}"
    );
}

#[test]
fn sse_framing_tolerates_comments_crlf_and_other_fields() {
    for ending in ["\n", "\r", "\r\n"] {
        let raw = ": keepalive\n\nevent: message\nid: 7\nretry: 10\ndata: {\"a\":1}\n\ndata:{\"b\":2}\n\n: ping\ndata: [DONE]\n\ndata: ignored-after-done\n".replace('\n', ending);
        assert_eq!(
            events(raw.as_bytes()).unwrap(),
            ["{\"a\":1}", "{\"b\":2}", "[DONE]"],
            "{ending:?}"
        );
    }
}

#[test]
fn crlf_split_across_every_read_boundary_remains_one_terminator() {
    struct ByteReader<'a>(&'a [u8]);
    impl Read for ByteReader<'_> {
        fn read(&mut self, output: &mut [u8]) -> std::io::Result<usize> {
            let count = output.len().min(self.0.len()).min(1);
            output[..count].copy_from_slice(&self.0[..count]);
            self.0 = &self.0[count..];
            Ok(count)
        }
    }
    let mut seen = Vec::new();
    read_events(
        ByteReader(b"data: first\r\ndata: second\r\n\r\ndata: [DONE]\r\n\r\n"),
        1024,
        1024,
        far(),
        |data| {
            seen.push(data.to_owned());
            Ok(data == "[DONE]")
        },
    )
    .unwrap();
    assert_eq!(seen, ["first\nsecond", "[DONE]"]);
}

#[test]
fn multiline_sse_payload_is_one_event() {
    assert_eq!(
        events(b"event: content_block_delta\ndata: {\"type\":\"ping\",\ndata: \"extra\":true}\n\n")
            .unwrap(),
        ["{\"type\":\"ping\",\n\"extra\":true}"]
    );
}

#[test]
fn final_line_without_newline_is_delivered() {
    assert_eq!(events(b"data: {\"a\":1}").unwrap(), ["{\"a\":1}"]);
}

#[test]
fn llama_cpp_prompt_progress_and_timings_become_telemetry() {
    use crate::llm::{InferencePhase, StreamEvent};
    let mut acc = Accumulator::default();
    let mut seen = Vec::new();
    for event in [
        json!({"choices":[{"index":0,"delta":{}}],"prompt_progress":{"total":1000,"cache":600,"processed":800,"time_ms":120}}),
        json!({"choices":[{"index":0,"delta":{"content":"hi"},"finish_reason":"stop"}],
            "timings":{"cache_n":600,"prompt_per_second":250.0,"predicted_per_second":42.5}}),
    ] {
        acc.feed_with_events(&event.to_string(), &mut |_| true, &mut |e| {
            seen.push(e.clone());
            true
        })
        .unwrap();
    }
    let StreamEvent::Progress(p) = &seen[0] else {
        panic!("missing prompt progress")
    };
    assert_eq!(p.phase, InferencePhase::Processing);
    assert_eq!(
        (p.processed_tokens, p.prompt_tokens, p.cached_tokens),
        (Some(800), Some(1000), Some(600))
    );
    let reply = acc.finish().unwrap();
    assert_eq!(reply.text, "hi");
    assert_eq!(reply.prefill_tokens_per_second, Some(250.0));
    assert_eq!(reply.decode_tokens_per_second, Some(42.5));
    assert_eq!(reply.cached_prompt_tokens, Some(600));

    // A usage-reported cache count is the authority; timings only fill the gap.
    let mut acc = Accumulator::default();
    let event = json!({"choices":[{"index":0,"delta":{"content":"x"},"finish_reason":"stop"}],
        "usage":{"prompt_tokens":1000,"completion_tokens":2,"prompt_tokens_details":{"cached_tokens":5}},
        "timings":{"cache_n":600}});
    acc.feed(&event.to_string(), &mut |_| true).unwrap();
    assert_eq!(acc.finish().unwrap().cached_prompt_tokens, Some(5));
}

#[test]
fn live_progress_is_cancellable_and_never_becomes_answer_or_billed_usage() {
    use crate::llm::{InferencePhase, StreamEvent};
    let mut acc = Accumulator::default();
    let mut seen = Vec::new();
    for event in [
        json!({"dial_progress":{"phase":"processing","processed_tokens":100,"prompt_tokens":80}}),
        json!({"dial_progress":{"phase":"generating","output_tokens":12,"tokens_per_second":24,"rate_source":"observed"}}),
        json!({"choices":[{"delta":{"content":"hello"},"finish_reason":"stop"}]}),
    ] {
        acc.feed_with_events(&event.to_string(), &mut |_| true, &mut |e| {
            seen.push(e.clone());
            true
        })
        .unwrap();
    }
    let StreamEvent::Progress(p) = &seen[0] else {
        panic!("missing processing progress")
    };
    assert_eq!(p.phase, InferencePhase::Processing);
    assert_eq!(p.processed_tokens, Some(80));
    let StreamEvent::Progress(sample) = &seen[1] else {
        panic!("missing generation sample")
    };
    assert_eq!(sample.rate_source, Some(crate::llm::RateSource::Observed));
    let reply = acc.finish().unwrap();
    assert_eq!(reply.decode_tokens_per_second, None);
    assert_eq!(reply.text, "hello");
    assert_eq!(reply.completion_tokens, None);
    assert!(reply.tool_calls.is_empty());
    let mut acc = Accumulator::default();
    let err = acc
        .feed_with_events(
            &json!({"dial_progress":{"phase":"generating","output_tokens":1}}).to_string(),
            &mut |_| true,
            &mut |_| false,
        )
        .unwrap_err();
    assert!(err.downcast_ref::<Interrupted>().is_some());
}

#[test]
fn chat_finish_ends_reasoning_before_trailing_usage() {
    use crate::llm::StreamEvent;
    let mut acc = Accumulator::default();
    let mut seen = Vec::new();
    for frame in [
        json!({"choices":[{"delta":{"reasoning_content":"think"}}]}),
        json!({"choices":[{"delta":{},"finish_reason":"stop"}]}),
    ] {
        assert!(
            !acc.feed_with_events(&frame.to_string(), &mut |_| true, &mut |event| {
                seen.push(event.clone());
                true
            })
            .unwrap()
        );
    }
    assert_eq!(
        seen,
        [
            StreamEvent::Reasoning("think".into()),
            StreamEvent::ReasoningEnded
        ]
    );
    assert_eq!(acc.finish().unwrap().reasoning, "think");
}

#[test]
fn usage_progress_requires_output_before_generation() {
    use crate::llm::{InferencePhase, StreamEvent};
    // (reported completion_tokens, progress phase expected from the usage chunk)
    let cases = [
        (Some(0), Some(InferencePhase::Processing)),
        (Some(3), Some(InferencePhase::Generating)),
        (None, None),
    ];
    for (completion, expected) in cases {
        let mut usage = json!({"prompt_tokens": 80});
        if let Some(n) = completion {
            usage["completion_tokens"] = json!(n);
        }
        let mut acc = Accumulator::default();
        let mut seen = Vec::new();
        acc.feed_with_events(
            &json!({"choices": [], "usage": usage}).to_string(),
            &mut |_| true,
            &mut |e| {
                seen.push(e.clone());
                true
            },
        )
        .unwrap();
        let phases: Vec<InferencePhase> = seen
            .iter()
            .filter_map(|e| match e {
                StreamEvent::Progress(p) => Some(p.phase),
                _ => None,
            })
            .collect();
        assert_eq!(
            phases,
            expected.into_iter().collect::<Vec<_>>(),
            "completion_tokens={completion:?}"
        );
        acc.feed("[DONE]", &mut |_| true).unwrap();
        let reply = acc.finish().unwrap();
        assert_eq!(
            (reply.prompt_tokens, reply.completion_tokens),
            (Some(80), completion),
            "accounting must be unchanged by progress classification"
        );
    }
}

#[test]
fn line_and_total_caps() {
    let long = format!("data: {}\n", "x".repeat(100));
    let error = read_events(Cursor::new(long.into_bytes()), 1 << 20, 50, far(), |_| {
        Ok(false)
    })
    .unwrap_err();
    assert!(error.to_string().contains("line exceeds"), "{error}");
    let many = "data: 0123456789\n".repeat(100);
    let error = read_events(Cursor::new(many.into_bytes()), 500, 50, far(), |_| {
        Ok(false)
    })
    .unwrap_err();
    assert!(error.to_string().contains("stream exceeds"), "{error}");
}

#[test]
fn silence_is_bounded_but_a_long_steady_stream_is_not() {
    // Bytes that never complete an event are not progress: a keep-alive trickle cannot hold the stream open.
    struct Drip;
    impl Read for Drip {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            std::thread::sleep(Duration::from_millis(30));
            buf[0] = b':';
            Ok(1)
        }
    }
    let patience = Patience::new(Some(Duration::from_millis(200)), Duration::from_millis(200));
    let started = Instant::now();
    let error = read_events(Drip, 1 << 20, 1 << 10, patience, |_| Ok(false)).unwrap_err();
    assert!(error.to_string().contains("silent"), "{error}");
    assert!(started.elapsed() < Duration::from_secs(2));

    // A reply that takes far longer than the idle limit overall but never goes quiet for that long is fine,
    // and so is a cold start before the first event when the first-event wait is unbounded (a local server).
    struct Steady {
        delay_first: Duration,
        sent: usize,
    }
    impl Read for Steady {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            std::thread::sleep(if self.sent == 0 {
                self.delay_first
            } else {
                Duration::from_millis(40)
            });
            self.sent += 1;
            let line: &[u8] = if self.sent > 12 {
                b"data: [DONE]\n\n"
            } else {
                b"data: tick\n\n"
            };
            buf[..line.len()].copy_from_slice(line);
            Ok(line.len())
        }
    }
    let local = Patience::new(None, Duration::from_millis(150));
    let started = Instant::now();
    let mut ticks = 0;
    read_events(
        Steady {
            delay_first: Duration::from_millis(400),
            sent: 0,
        },
        1 << 20,
        1 << 10,
        local,
        |data| {
            ticks += 1;
            Ok(data == "[DONE]")
        },
    )
    .unwrap();
    assert_eq!(ticks, 13);
    assert!(
        started.elapsed() > Duration::from_millis(600),
        "the reply outlived the idle limit several times over"
    );
}

fn run(chunks: &[Value]) -> (Result<Reply>, String) {
    let mut acc = Accumulator::default();
    let mut streamed = String::new();
    let mut sink = |s: &str| {
        streamed.push_str(s);
        true
    };
    for chunk in chunks {
        if let Err(e) = acc.feed(&chunk.to_string(), &mut sink) {
            return (Err(e), streamed);
        }
    }
    (acc.finish(), streamed)
}

fn delta(content: &str) -> Value {
    json!({"choices": [{"index": 0, "delta": {"role": "assistant", "content": content}, "finish_reason": null}]})
}

#[test]
fn a_tool_name_before_arguments_notifies_the_generation_watchdog() {
    let mut acc = Accumulator::default();
    let mut events = Vec::new();
    for call in [
        json!({"index":0,"id":"c","function":{"name":"write"}}),
        json!({"index":0,"function":{"arguments":"{}"}}),
    ] {
        let frame = json!({"choices":[{"delta":{"tool_calls":[call]}}]});
        acc.feed_with_events(&frame.to_string(), &mut |_| true, &mut |event| {
            events.push(event.clone());
            true
        })
        .unwrap();
    }
    let arguments: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            super::super::StreamEvent::ToolArguments { name, delta, .. } => {
                Some((name.as_str(), delta.as_str()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(arguments, [("write", ""), ("write", "{}")]);
}

#[test]
fn refusal_only_chat_completions_are_not_empty_replies_to_retry() {
    let message = json!({"role":"assistant","content":null,"refusal":"Cannot assist."});
    let reason = "stop";
    let (streamed, visible) = run(&[
        json!({"choices":[{"delta":message}]}),
        json!({"choices":[{"delta":{},"finish_reason":reason}]}),
    ]);
    let body = json!({"choices":[{"message":message,"finish_reason":reason}]}).to_string();
    assert_eq!(visible, "Cannot assist.");
    for reply in [streamed, super::super::parse_reply(body.as_bytes())] {
        let reply = reply.unwrap();
        assert_eq!(reply.text, visible);
        assert!(matches!(
            reply.provider_stop(),
            Some(super::super::ProviderStop::Refusal { .. })
        ));
        assert!(reply.tool_calls.is_empty());
    }
    let filtered =
        json!({"choices":[{"message":{"content":null},"finish_reason":"content_filter"}]})
            .to_string();
    assert!(
        super::super::parse_reply(filtered.as_bytes())
            .unwrap()
            .provider_stop()
            .is_some()
    );
}

#[test]
fn text_deltas_usage_and_finish() {
    let (reply, streamed) = run(&[
        delta("Hel"),
        delta(""),
        delta("lo"),
        json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]}),
        json!({"choices": [], "usage": {"prompt_tokens": 9, "completion_tokens": 2, "total_tokens": 11}}),
    ]);
    let reply = reply.unwrap();
    assert_eq!(streamed, "Hello");
    assert_eq!(reply.text, "Hello");
    assert_eq!(reply.finish_reason, "stop");
    assert_eq!(
        (reply.prompt_tokens, reply.completion_tokens),
        (Some(9), Some(2))
    );
}

#[test]
fn tool_call_split_across_deltas_by_index() {
    let part = |index: u64, id: Option<&str>, name: Option<&str>, args: &str| {
        let mut function = json!({"arguments": args});
        if let Some(name) = name {
            function["name"] = json!(name);
        }
        let mut call = json!({"index": index, "function": function});
        if let Some(id) = id {
            call["id"] = json!(id);
            call["type"] = json!("function");
        }
        json!({"choices": [{"index": 0, "delta": {"tool_calls": [call]}}]})
    };
    let (reply, streamed) = run(&[
        part(0, Some("c0"), Some("read"), ""),
        part(1, Some("c1"), Some("bash"), "{\"cm"),
        part(0, None, None, "{\"path\": \"a"),
        part(1, None, None, "d\": \"ls\"}"),
        part(0, None, None, ".txt\"}"),
        json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "tool_calls"}]}),
    ]);
    let reply = reply.unwrap();
    assert_eq!(streamed, "");
    assert_eq!(reply.finish_reason, "tool_calls");
    assert_eq!(reply.tool_calls.len(), 2);
    assert_eq!(
        (
            reply.tool_calls[0].id.as_str(),
            reply.tool_calls[0].name.as_str()
        ),
        ("c0", "read")
    );
    assert_eq!(reply.tool_calls[0].arguments, json!({"path": "a.txt"}));
    assert_eq!(reply.tool_calls[1].arguments, json!({"cmd": "ls"}));
}

#[test]
fn whole_call_in_one_delta_like_mlx_lm() {
    // Shape emitted by mlx_lm.server 0.32: complete call, string arguments, index set.
    let call = json!({"function": {"name": "read_file", "arguments": "{\"path\": \"notes.txt\"}"},
                      "type": "function", "id": "uuid-1", "index": 0});
    let (reply, _) = run(&[
        json!({"choices": [{"index": 0, "delta": {"role": "assistant", "tool_calls": [call]}, "finish_reason": null}]}),
        json!({"choices": [{"index": 0, "delta": {"role": "assistant"}, "finish_reason": "tool_calls"}]}),
    ]);
    let reply = reply.unwrap();
    assert_eq!(reply.tool_calls[0].name, "read_file");
    assert_eq!(reply.tool_calls[0].arguments, json!({"path": "notes.txt"}));
}

#[test]
fn streamed_arguments_of_a_wrong_type_stay_malformed() {
    let finish = |pieces: &[Value]| {
        let mut chunks: Vec<Value> = pieces
            .iter()
            .map(|arguments| {
                let call = json!({"index": 0, "id": "c", "function": {"name": "ls", "arguments": arguments}});
                json!({"choices": [{"index": 0, "delta": {"tool_calls": [call]}}]})
            })
            .collect();
        chunks.push(json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "tool_calls"}]}));
        run(&chunks).0.unwrap().tool_calls.remove(0)
    };
    for pieces in [
        vec![json!([1])],
        vec![json!(5)],
        vec![json!(false)],
        vec![json!("{}"), json!(["x"])],
        vec![json!({"path": "a"}), json!({"path": "b"})],
    ] {
        assert!(finish(&pieces).malformed_arguments, "{pieces:?}");
    }
    for (pieces, expected) in [
        (vec![json!(null)], json!({})),
        (
            vec![json!(null), json!({"path": "a"})],
            json!({"path": "a"}),
        ),
        (
            vec![json!({"path": "a"}), json!({"path": "a"})],
            json!({"path": "a"}),
        ),
    ] {
        let call = finish(&pieces);
        assert!(!call.malformed_arguments, "{pieces:?}");
        assert_eq!(call.arguments, expected);
    }
}

#[test]
fn deltas_without_index_continue_the_previous_call() {
    let (reply, _) = run(&[
        json!({"choices": [{"delta": {"tool_calls": [{"id": "a", "function": {"name": "x", "arguments": "{\"k\":"}}]}}]}),
        json!({"choices": [{"delta": {"tool_calls": [{"function": {"arguments": " 1}"}}]}}]}),
        json!({"choices": [{"delta": {"tool_calls": [{"id": "b", "function": {"name": "y", "arguments": "{}"}}]}}]}),
        json!({"choices": [{"finish_reason": "tool_calls"}]}),
    ]);
    let calls = reply.unwrap().tool_calls;
    assert_eq!(calls.len(), 2);
    assert_eq!(
        (calls[0].name.as_str(), calls[0].arguments.clone()),
        ("x", json!({"k": 1}))
    );
    assert_eq!(calls[1].id, "b");
}

#[test]
fn truncated_stream_discards_partial_text() {
    let (reply, streamed) = run(&[delta("par"), delta("tial")]);
    assert_eq!(streamed, "partial", "text was already shown to the user");
    let error = reply.unwrap_err().to_string();
    assert!(error.contains("ended before"), "{error}");
}

#[test]
fn done_without_finish_reason_is_accepted() {
    let mut acc = Accumulator::default();
    let mut sink = |_: &str| true;
    acc.feed(&delta("ok").to_string(), &mut sink).unwrap();
    assert!(acc.feed("[DONE]", &mut sink).unwrap());
    assert_eq!(acc.finish().unwrap().text, "ok");
}

#[test]
fn only_choice_zero_is_used_and_reasoning_is_separate_from_visible_text() {
    let (reply, streamed) = run(&[
        json!({"choices": [
            {"index": 1, "delta": {"content": "other"}},
            {"index": 0, "delta": {"content": "mine", "reasoning": "thinking..."}}]}),
        json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "length"}]}),
    ]);
    assert_eq!(streamed, "mine");
    let reply = reply.unwrap();
    assert_eq!(reply.finish_reason, "length");
    assert_eq!(reply.reasoning, "thinking...");
}

#[test]
fn in_stream_error_and_garbage_are_errors() {
    let (reply, _) = run(&[json!({"error": {"message": "overloaded", "type": "server_error"}})]);
    assert!(reply.unwrap_err().to_string().contains("overloaded"));
    let mut acc = Accumulator::default();
    assert!(acc.feed("{not json", &mut |_| true).is_err());
    assert!(
        acc.feed("{\"choices\":[{\"delta\":{\"content\":5}}]}", &mut |_| true)
            .is_err()
    );
}

#[test]
fn tool_call_count_is_bounded() {
    let mut acc = Accumulator::default();
    let mut error = None;
    for index in 0..=MAX_TOOL_CALLS as u64 {
        let chunk = json!({"choices": [{"delta": {"tool_calls": [{"index": index, "function": {"name": "n"}}]}}]});
        if let Err(e) = acc.feed(&chunk.to_string(), &mut |_| true) {
            error = Some(e);
        }
    }
    assert!(error.is_some_and(|e| e.to_string().contains("more than")));
}

#[test]
fn name_repeats_are_idempotent_and_pieces_concatenate() {
    let (reply, _) = run(&[
        json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "z", "function": {"name": "re"}}]}}]}),
        json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "function": {"name": "ad", "arguments": "{}"}}]}}]}),
        json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "function": {"name": "read", "arguments": ""}}]}}]}),
        json!({"choices": [{"finish_reason": "tool_calls"}]}),
    ]);
    assert_eq!(reply.unwrap().tool_calls[0].name, "read");
}

#[test]
fn bare_carriage_returns_end_sse_lines() {
    let raw = b"data: {\"a\":1}\r\rdata: {\"b\":2}\r\n\r\ndata: [DONE]\r\r";
    assert_eq!(events(raw).unwrap(), ["{\"a\":1}", "{\"b\":2}", "[DONE]"]);
    // A CR-only stream larger than the line limit is still split into lines, not one huge row.
    let mut many = Vec::new();
    for _ in 0..400 {
        many.extend_from_slice(b"data: {\"x\":1}\r\r");
    }
    many.extend_from_slice(b"data: [DONE]\r\r");
    let mut seen = 0;
    read_events(Cursor::new(many), 1 << 20, 64, far(), |data| {
        seen += 1;
        Ok(data == "[DONE]")
    })
    .unwrap();
    assert_eq!(seen, 401);
}

#[test]
fn chat_completion_truncation_and_abort_finish_reasons_are_normalized() {
    for reason in [
        "length",
        "max_tokens",
        "model_length",
        "model_context_window_exceeded",
    ] {
        assert_eq!(
            normalized_finish_reason(reason).unwrap(),
            "length",
            "{reason}"
        );
    }
    for reason in ["stop", "tool_calls", "content_filter", ""] {
        assert_eq!(normalized_finish_reason(reason).unwrap(), reason);
    }
    for reason in ["error", "network_error"] {
        let error = normalized_finish_reason(reason).unwrap_err();
        assert!(
            error.downcast_ref::<IncompleteStream>().is_some(),
            "{reason}"
        );
    }
}

#[test]
fn a_reused_index_with_a_new_call_id_starts_a_separate_call() {
    let mut acc = Accumulator::default();
    let mut sink = |_: &str| true;
    for delta in [
        r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"a","function":{"name":"read","arguments":"{\"path\":"}}]}}]}"#,
        r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"a.rs\"}"}}]}}]}"#,
        r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"b","function":{"name":"grep","arguments":"{\"pattern\":"}}]}}]}"#,
        r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"x\"}"}}]}}]}"#,
        r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#,
    ] {
        acc.feed(delta, &mut sink).unwrap();
    }
    let reply = acc.finish().unwrap();
    let calls: Vec<_> = reply
        .tool_calls
        .iter()
        .map(|call| (call.id.as_str(), call.name.as_str(), call.arguments.clone()))
        .collect();
    assert_eq!(
        calls,
        [
            ("a", "read", serde_json::json!({"path": "a.rs"})),
            ("b", "grep", serde_json::json!({"pattern": "x"})),
        ]
    );
}

#[test]
fn cached_prompt_tokens_read_every_documented_usage_field() {
    // (usage, cached): OpenAI, DeepSeek and Moonshot/Kimi spellings; a positive count wins over
    // a reported zero, and a lone zero is still reported.
    for (usage, cached) in [
        (
            json!({"prompt_tokens_details": {"cached_tokens": 5}}),
            Some(5),
        ),
        (
            json!({"prompt_cache_hit_tokens": 6, "prompt_cache_miss_tokens": 2}),
            Some(6),
        ),
        (json!({"cached_tokens": 7}), Some(7)),
        (
            json!({"prompt_tokens_details": {"cached_tokens": 0}, "prompt_cache_hit_tokens": 8}),
            Some(8),
        ),
        (
            json!({"prompt_tokens_details": {"cached_tokens": 0}}),
            Some(0),
        ),
        (json!({"prompt_tokens": 10}), None),
    ] {
        assert_eq!(cached_prompt_tokens(&usage), cached, "{usage}");
        let stop = json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]});
        let (reply, _) = run(&[delta("x"), stop, json!({"choices": [], "usage": usage})]);
        assert_eq!(
            reply.unwrap().cached_prompt_tokens,
            cached,
            "streamed {usage}"
        );
    }
}

#[test]
fn streamed_reasoning_details_merge_into_whole_blocks() {
    let details =
        |chunks: Value| json!({"choices": [{"index": 0, "delta": {"reasoning_details": chunks}}]});
    let (reply, streamed) = run(&[
        details(
            json!([{"type": "reasoning.text", "index": 0, "text": "Let me ",
            "format": "anthropic-claude-v1", "signature": null}]),
        ),
        details(json!([{"type": "reasoning.text", "index": 0, "text": "think"}])),
        details(json!([
            {"type": "reasoning.text", "index": 0, "text": "", "signature": "sig"},
            {"type": "reasoning.encrypted", "index": 1, "data": "opaque"}
        ])),
        delta("answer"),
        json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]}),
    ]);
    let reply = reply.unwrap();
    assert_eq!(streamed, "answer");
    assert_eq!(
        reply.reasoning_details.details,
        vec![
            json!({"type": "reasoning.text", "index": 0, "text": "Let me think",
                "format": "anthropic-claude-v1", "signature": "sig"}),
            json!({"type": "reasoning.encrypted", "index": 1, "data": "opaque"}),
        ]
    );
    // The route is attached by the dispatcher, which knows the endpoint.
    assert!(reply.reasoning_details.route.is_empty());
}

#[test]
fn reasoning_requests_turn_the_first_chunk_into_a_bounded_reasoning_phase() {
    Patience::with_test_reasoning_limit(Duration::from_secs(5));
    let idle = Duration::from_millis(200);
    let role = json!({"choices":[{"index":0,"delta":{"role":"assistant"},"finish_reason":null}]});
    let thought =
        json!({"choices":[{"index":0,"delta":{"reasoning_content":"hm"},"finish_reason":null}]});
    let answer = delta("ok");
    // (label, request asked for reasoning, chunks, first event seen, reasoning patience applies)
    for (label, expects, chunks, seen, reasoning) in [
        (
            "role without reasoning request",
            false,
            vec![&role],
            false,
            false,
        ),
        (
            "role after reasoning request",
            true,
            vec![&role],
            true,
            true,
        ),
        ("streamed reasoning", false, vec![&thought], true, true),
        (
            "answer after silent reasoning",
            true,
            vec![&role, &answer],
            true,
            false,
        ),
        (
            "answer then a late role chunk",
            true,
            vec![&answer, &role],
            true,
            false,
        ),
    ] {
        let patience = Patience::new(Some(Duration::from_secs(1)), idle);
        let mut accumulator = Accumulator::with_patience(patience.clone());
        if expects {
            accumulator.expect_reasoning();
        }
        for chunk in chunks {
            accumulator.feed(&chunk.to_string(), &mut |_| true).unwrap();
        }
        assert_eq!(patience.first_event_seen(), seen, "{label}");
        let remaining = patience.remaining().unwrap();
        assert_eq!(
            remaining > Duration::from_secs(1),
            reasoning,
            "{label}: {remaining:?}"
        );
    }
}
