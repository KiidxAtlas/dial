use super::*;

const START: &str = r#"{"type":"message_start","message":{"usage":{"input_tokens":4,"cache_creation_input_tokens":10,"cache_read_input_tokens":0,"cache_creation":{"ephemeral_5m_input_tokens":3,"ephemeral_1h_input_tokens":7},"output_tokens":1}}}"#;
const START_PLAIN: &str = r#"{"type":"message_start","message":{"usage":{"input_tokens":4,"cache_creation_input_tokens":10,"cache_read_input_tokens":0,"output_tokens":1}}}"#;
const DELTA: &str =
    r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":5}}"#;
const DELTA_1H: &str = r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":5,"cache_creation":{"ephemeral_1h_input_tokens":9}}}"#;
const STOP: &str = r#"{"type":"message_stop"}"#;

fn stream(events: &[&str]) -> Reply {
    let mut acc = Accumulator::default();
    for event in events {
        acc.feed(event, &mut |_: &str| true, &mut |_: &StreamEvent| true)
            .unwrap();
    }
    acc.finish().unwrap()
}

#[test]
fn keepalives_count_as_progress_after_message_start_within_patience() {
    let ping = r#"{"type":"ping"}"#;
    let start = std::time::Instant::now();
    let at = |secs| start + std::time::Duration::from_secs(secs);
    let mut progress = ReplyProgress::default();
    assert!(
        !progress.advances_at(ping, at(0)),
        "pings before message_start are not liveness"
    );
    assert!(progress.advances_at(START, at(1)));
    assert!(
        progress.advances_at(ping, at(2)),
        "the model may be silent before its first block"
    );
    assert!(progress.advances_at(
        r#"{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}"#,
        at(3)
    ));
    assert!(progress.advances_at(ping, at(33)), "an open text block");
    assert!(progress.advances_at(r#"{"type":"content_block_stop","index":0}"#, at(4)));
    assert!(progress.advances_at(
        r#"{"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"a","name":"write","input":{}}}"#,
        at(4)
    ));
    assert!(progress.advances_at(ping, at(34)));
    assert!(progress.advances_at(ping, at(4 + PING_PATIENCE.as_secs() - 1)));
    assert!(
        !progress.advances_at(ping, at(4 + PING_PATIENCE.as_secs())),
        "keep-alives cannot hold a reply open forever"
    );
    assert!(progress.advances_at(
        r#"{"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{}"}}"#,
        at(700)
    ));
    assert!(
        progress.advances_at(ping, at(701)),
        "real progress restarts the bound"
    );
}

#[test]
fn stream_reports_both_cache_ttl_buckets_from_message_start() {
    let reply = stream(&[START, DELTA, STOP]);
    assert_eq!(reply.cache_creation_tokens, Some(10));
    assert_eq!(reply.cache_creation_5m_tokens, Some(3));
    assert_eq!(reply.cache_creation_1h_tokens, Some(7));
    assert_eq!(reply.prompt_tokens, Some(14));
    assert_eq!(reply.completion_tokens, Some(5));
}

#[test]
fn message_delta_with_one_bucket_keeps_the_other() {
    let reply = stream(&[START, DELTA_1H, STOP]);
    assert_eq!(reply.cache_creation_5m_tokens, Some(3));
    assert_eq!(reply.cache_creation_1h_tokens, Some(9));
    assert_eq!(reply.cache_creation_tokens, Some(10));
}

#[test]
fn stream_without_split_reports_no_buckets() {
    let reply = stream(&[START_PLAIN, DELTA, STOP]);
    assert_eq!(reply.cache_creation_tokens, Some(10));
    assert_eq!(reply.cache_creation_5m_tokens, None);
    assert_eq!(reply.cache_creation_1h_tokens, None);
}

#[test]
fn cache_writes_total_is_sum_of_buckets_when_total_absent() {
    let usage = serde_json::json!({
        "cache_creation": {"ephemeral_5m_input_tokens": 2, "ephemeral_1h_input_tokens": 5}
    });
    assert_eq!(
        crate::llm::provider::anthropic_cache_writes(&usage),
        (Some(7), Some(2), Some(5))
    );
}

#[test]
fn cache_writes_absent_everywhere_stay_none() {
    assert_eq!(
        crate::llm::provider::anthropic_cache_writes(&serde_json::json!({})),
        (None, None, None)
    );
}

#[test]
fn tool_completion_precedes_message_end_and_honors_cancellation() {
    for cancel in [false, true] {
        let mut acc = Accumulator::default();
        let mut seen = Vec::new();
        for event in [
            START,
            r#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"c0","name":"read","input":{}}}"#,
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"path\":\"a.txt\"}"}}"#,
        ] {
            acc.feed(event, &mut |_| true, &mut |e| {
                seen.push(e.clone());
                true
            })
            .unwrap();
        }
        assert!(
            !seen
                .iter()
                .any(|e| matches!(e, StreamEvent::ToolCallComplete { .. }))
        );
        let result = acc.feed(
            r#"{"type":"content_block_stop","index":0}"#,
            &mut |_| true,
            &mut |e| {
                seen.push(e.clone());
                !cancel
            },
        );
        assert_eq!(result.is_err(), cancel);
        assert!(
            matches!(seen.iter().rev().find(|e| !matches!(e, StreamEvent::Activity)).unwrap(), StreamEvent::ToolCallComplete { index:0, name, arguments, .. }
            if name == "read" && arguments == r#"{"path":"a.txt"}"#)
        );
        assert!(
            acc.finish().is_err(),
            "call completion is not response completion"
        );
    }
}

#[test]
fn invisible_stream_activity_excludes_keepalives_and_honors_cancellation() {
    let mut acc = Accumulator::default();
    let mut seen = Vec::new();
    let activity = vec![StreamEvent::Activity];
    let generating = StreamEvent::Progress(super::super::ModelProgress::new(
        super::super::InferencePhase::Generating,
    ));
    for (event, expected) in [
        (START, activity.clone()),
        (
            r#"{"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"","signature":""}}"#,
            vec![generating, StreamEvent::Activity],
        ),
        (r#"{"type":"ping"}"#, vec![]),
        (
            r#"{"type":"message_delta","delta":{},"usage":{"output_tokens":2}}"#,
            vec![],
        ),
        (
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":""}}"#,
            vec![],
        ),
        (
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"signed"}}"#,
            activity,
        ),
    ] {
        seen.clear();
        acc.feed(
            event,
            &mut |_| panic!("signature is not visible text"),
            &mut |event| {
                seen.push(event.clone());
                true
            },
        )
        .unwrap();
        assert_eq!(seen, expected, "{event}");
    }
    let error = acc.feed(
        r#"{"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"next"}}"#,
        &mut |_| true,
        &mut |_| false,
    ).unwrap_err();
    assert!(error.downcast_ref::<Interrupted>().is_some());
}

#[test]
fn keepalives_count_as_progress_while_an_omitted_thinking_block_is_open() {
    let ping = r#"{"type":"ping"}"#;
    let start = std::time::Instant::now();
    let at = |secs| start + std::time::Duration::from_secs(secs);
    let mut progress = ReplyProgress::default();
    assert!(progress.advances_at(START, at(0)));
    assert!(progress.advances_at(
        r#"{"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}"#,
        at(1)
    ));
    assert!(
        progress.advances_at(ping, at(90)),
        "omitted thinking streams only pings"
    );
    let empty = r#"{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":""}}"#;
    assert!(
        progress.advances_at(empty, at(400)),
        "summarized thinking streams empty deltas instead"
    );
    assert!(
        !progress.advances_at(empty, at(1 + PING_PATIENCE.as_secs())),
        "empty deltas are not real progress"
    );
    assert!(
        !progress.advances_at(ping, at(1 + PING_PATIENCE.as_secs())),
        "the same bound as an open tool call"
    );
    assert!(progress.advances_at(
        r#"{"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"sig"}}"#,
        at(700)
    ));
    assert!(progress.advances_at(r#"{"type":"content_block_stop","index":0}"#, at(701)));
    assert!(
        progress.advances_at(ping, at(702)),
        "the started message is still alive"
    );
}

#[test]
fn streamed_refusal_keeps_its_category() {
    let reply = stream(&[
        START,
        r#"{"type":"message_delta","delta":{"stop_reason":"refusal","stop_details":{"type":"refusal","category":"bio","explanation":"x"}},"usage":{"output_tokens":0}}"#,
        STOP,
    ]);
    assert_eq!(
        reply.provider_stop(),
        Some(crate::llm::ProviderStop::Refusal {
            category: Some("bio".into())
        })
    );
}

#[test]
fn documented_context_windows_cover_current_haiku_and_fable() {
    assert_eq!(
        documented_context_window("claude-haiku-5-5"),
        Some(1_000_000)
    );
    assert_eq!(documented_context_window("claude-fable-5"), Some(1_000_000));
    assert_eq!(documented_context_window("claude-haiku-4-5"), Some(200_000));
}

#[test]
fn streamed_tool_input_keeps_unparseable_text_and_empty_input_means_no_arguments() {
    let call = |partial: &str| {
        let delta = json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":partial}}).to_string();
        let reply = stream(&[
            START,
            r#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"c0","name":"verify","input":{}}}"#,
            &delta,
            r#"{"type":"content_block_stop","index":0}"#,
            DELTA,
            STOP,
        ]);
        reply.tool_calls[0].clone()
    };
    let empty = call("");
    assert!(!empty.malformed_arguments);
    assert_eq!(empty.arguments, json!({}));
    let cut = call(r#"{"acceptance":{"command":"python3 -c "#);
    assert!(cut.malformed_arguments);
    assert_eq!(
        cut.arguments,
        json!(r#"{"acceptance":{"command":"python3 -c "#)
    );
    let replay = crate::llm::assistant_message(&Reply {
        tool_calls: vec![cut.clone()],
        provider_content: vec![
            json!({"type":"tool_use","id":"c0","name":"verify","input":cut.arguments}),
        ],
        ..Default::default()
    });
    assert_eq!(replay["dial_provider_content"][0]["input"], json!({}));
    assert_eq!(replay["tool_calls"][0]["function"]["arguments"], "{}");
}

const TOOL_OPEN: &str = r#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"c0","name":"write","input":{}}}"#;
const THINKING_OPEN: &str = r#"{"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"plan","signature":""}}"#;
const TEXT_OPEN: &str =
    r#"{"type":"content_block_start","index":0,"content_block":{"type":"text","text":"part"}}"#;

fn stopped_by(reason: &str) -> String {
    serde_json::json!({"type":"message_delta","delta":{"stop_reason":reason},"usage":{"output_tokens":8192}})
        .to_string()
}

#[test]
fn a_reply_cut_off_inside_a_block_is_a_finished_truncation() {
    let partial = r#"{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"path\":\"a"}}"#;
    let whole = r#"{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{}"}}"#;
    for (reason, finish) in [
        ("max_tokens", "length"),
        ("model_context_window_exceeded", "length"),
        ("refusal", "refusal"),
    ] {
        let delta = stopped_by(reason);
        for (label, blocks, tool, text, reasoning) in [
            (
                "tool, partial input",
                &[TOOL_OPEN, partial][..],
                true,
                "",
                "",
            ),
            ("tool, no input yet", &[TOOL_OPEN][..], true, "", ""),
            ("tool, input parses", &[TOOL_OPEN, whole][..], true, "", ""),
            ("text", &[TEXT_OPEN][..], false, "part", ""),
            ("thinking", &[THINKING_OPEN][..], false, "", "plan"),
        ] {
            // The stop reason settles the reply even when the connection drops before message_stop.
            for terminated in [true, false] {
                let case = format!("{reason}, {label}, message_stop={terminated}");
                let mut acc = Accumulator::default();
                let mut events = Vec::new();
                for event in std::iter::once(START)
                    .chain(blocks.iter().copied())
                    .chain([delta.as_str()])
                    .chain(terminated.then_some(STOP))
                {
                    acc.feed(event, &mut |_| true, &mut |e| {
                        events.push(e.clone());
                        true
                    })
                    .unwrap_or_else(|error| panic!("{case}: {error:#}"));
                }
                let reply = acc
                    .finish()
                    .unwrap_or_else(|error| panic!("{case}: {error:#}"));
                assert_eq!(reply.finish_reason, finish, "{case}");
                assert_eq!(reply.completion_tokens, Some(8192), "{case}");
                assert_eq!(reply.text, text, "{case}");
                assert_eq!(reply.reasoning, reasoning, "{case}");
                assert_eq!(reply.tool_calls.len(), usize::from(tool), "{case}");
                assert!(
                    reply.tool_calls.iter().all(|call| call.malformed_arguments),
                    "{case}: an unfinished call must never look executable"
                );
                assert!(reply.provider_content.is_empty(), "{case}");
                assert!(
                    !events
                        .iter()
                        .any(|e| matches!(e, StreamEvent::ToolCallComplete { .. })),
                    "{case}"
                );
            }
        }
    }
}

#[test]
fn an_open_block_without_a_cut_off_reason_is_still_incomplete() {
    for reason in ["tool_use", "end_turn", "stop_sequence", "pause_turn"] {
        let mut acc = Accumulator::default();
        for event in [START, TOOL_OPEN, stopped_by(reason).as_str()] {
            acc.feed(event, &mut |_| true, &mut |_| true).unwrap();
        }
        let error = acc.feed(STOP, &mut |_| true, &mut |_| true).unwrap_err();
        assert!(error.is::<IncompleteStream>(), "{reason}: {error:#}");
        assert!(acc.finish().unwrap_err().is::<IncompleteStream>());
    }
}
