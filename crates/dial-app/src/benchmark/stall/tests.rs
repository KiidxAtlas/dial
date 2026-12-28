use super::*;
use crate::benchmark::{ToolCallRecord, ToolTrace};
use serde_json::json;

fn start(id: &str) -> serde_json::Value {
    json!({"event":"state_node","node":{"id":id,"kind":"inference","parent":"step-group","result":{"phase":"running"}}})
}
fn end(id: &str) -> serde_json::Value {
    json!({"event":"state_node","node":{"id":id,"kind":"inference","parent":"step-group","result":{"phase":"completed"}}})
}
fn reasoning(text: &str) -> serde_json::Value {
    json!({"event":"reasoning","delta":text})
}
fn text(text: &str) -> serde_json::Value {
    json!({"event":"text","delta":text})
}
fn call(name: &str) -> serde_json::Value {
    json!({"event":"tool_call","call_id":"c","name":name,"summary":""})
}
fn notice(message: &str) -> serde_json::Value {
    json!({"event":"notice","message":message})
}
fn record(ordinal: u64, tool: &str, digest: &str) -> ToolCallRecord {
    ToolCallRecord {
        ordinal,
        tool: tool.into(),
        input_sha256: digest.into(),
        input_keys: vec![],
        input_keys_omitted: 0,
        duration_ms: 1,
        outcome: "ok".into(),
        executed: true,
        cache: "miss".into(),
        error_sha256: None,
        error_class: None,
    }
}

fn feed(recorder: &mut StallRecorder, events: &[(u64, serde_json::Value)]) {
    for (at, event) in events {
        recorder.observe(*at, event);
    }
}

/// One send: think, announce without acting, get nudged, act, change a file, pass a check, finish.
fn stalled_trace() -> StallRecorder {
    let mut r = StallRecorder::default();
    r.send_started(1_000);
    feed(
        &mut r,
        &[
            (1_100, start("a")),
            (1_200, reasoning("I need to look at calc.py. ")),
            (1_700, reasoning("Maybe add is wrong.")),
            (2_000, text("I'll run the tests now.")),
            (2_100, end("a")),
            (2_200, start("b")),
            (2_300, reasoning("act")),
            (
                2_500,
                json!({"event":"tool_arguments","index":0,"id":"x","name":"edit","delta":"{}"}),
            ),
            (2_600, end("b")),
            (2_700, call("edit")),
            (
                3_000,
                json!({"event":"tool_result","name":"edit","status":"ok","changed_paths":["/w/calc.py"]}),
            ),
            (
                3_100,
                json!({"event":"check_passed","open_declared_deliverables":0}),
            ),
            (3_200, start("c")),
            (3_300, text("DONE")),
            (3_400, end("c")),
        ],
    );
    r.send_finished(4_100, Some("completed"));
    r
}

#[test]
fn execution_metrics_come_from_the_recorded_trace() {
    let m = stalled_trace()
        .finish(FinishFacts {
            case_end_ms: 4_200,
            ..FinishFacts::default()
        })
        .unwrap();
    assert!(m.complete);
    assert_eq!((m.sends, m.responses), (1, 3));
    assert_eq!(m.first_tool_call_ms, Some(1_700));
    assert_eq!(m.first_file_change_ms, Some(2_000));
    // "a" was text-only and the same send continued; "c" is the legitimate final answer.
    assert_eq!(m.text_only_unfinished, Some(1));
    assert_eq!(m.silent_unfinished, Some(0));
    assert_eq!(m.announced_not_taken, Some(1));
    assert_eq!(m.first_pass_ms, Some(2_100));
    assert_eq!(m.check_passed_events, Some(1));
    assert_eq!(m.verify_tool_calls, Some(0));
    assert_eq!(m.edit_error_results, Some(0));
    assert_eq!(m.post_first_pass_ms, Some(1_000));
    // a: 1200 -> first text at 2000; b: 2300 -> tool arguments at 2500.
    assert_eq!(m.reasoning_ms, 800 + 200);
    assert_eq!(m.model_ms, 1_000 + 400 + 200);
    assert_eq!(m.reasoning_time_share, Some(1_000.0 / 1_600.0));
    // Absent sources are unknown, not zero.
    assert_eq!(m.duplicate_tool_calls, None);
    assert_eq!(m.reasoning_token_share, None);
    assert_eq!(m.shadow_novelty, None);
}

#[test]
fn final_text_only_reply_of_an_incomplete_turn_counts_as_unfinished() {
    let mut r = StallRecorder::default();
    r.send_started(0);
    feed(
        &mut r,
        &[(1, start("a")), (2, reasoning("hmm")), (3, end("a"))],
    );
    feed(
        &mut r,
        &[
            (4, start("b")),
            (5, text("Let me check the file.")),
            (6, end("b")),
        ],
    );
    r.send_finished(7, Some("incomplete"));
    let m = r.finish(FinishFacts::default()).unwrap();
    assert_eq!(m.silent_unfinished, Some(1));
    assert_eq!(m.text_only_unfinished, Some(1));
    assert_eq!(m.announced_not_taken, Some(1));
    assert_eq!(m.first_tool_call_ms, None);
    assert_eq!(m.first_pass_ms, None);
    assert_eq!(m.check_passed_events, Some(0));
}

#[test]
fn verify_calls_edit_errors_and_pass_events_are_independent() {
    let mut r = StallRecorder::default();
    r.send_started(10);
    feed(
        &mut r,
        &[
            (11, call("edit")),
            (
                12,
                json!({"event":"tool_result","name":"edit","is_error":true}),
            ),
            (
                13,
                json!({"event":"tool_result","name":"read","is_error":true}),
            ),
            (14, call("verify")),
            (
                15,
                json!({"event":"tool_result","name":"verify","is_error":false}),
            ),
        ],
    );
    r.send_finished(16, Some("answered"));
    let m = r.finish(FinishFacts::default()).unwrap();
    assert_eq!(m.first_pass_ms, None);
    assert_eq!(m.edit_error_results, Some(1));
    assert_eq!(m.verify_tool_calls, Some(1));
    r.send_started(20);
    r.observe(22, &json!({"event":"check_passed"}));
    r.observe(25, &json!({"event":"check_passed"}));
    let m = r.finish(FinishFacts::default()).unwrap();
    assert_eq!(m.first_pass_ms, Some(12));
    assert_eq!(m.post_first_pass_ms, None);
    assert_eq!(m.check_passed_events, Some(2));
    assert_eq!(m.verify_tool_calls, Some(1));
}

#[test]
fn unsettled_runs_are_incomplete_and_unmeasured_runs_are_absent() {
    assert_eq!(
        StallRecorder::default().finish(FinishFacts::default()),
        None
    );
    let mut r = StallRecorder::default();
    r.send_started(0);
    feed(&mut r, &[(10, start("a")), (20, reasoning("thinking"))]);
    r.send_finished(500, None);
    let m = r
        .finish(FinishFacts {
            case_end_ms: 600,
            ..FinishFacts::default()
        })
        .unwrap();
    assert!(!m.complete);
    // The open request ran to the case end; its reasoning ran to the last delta.
    assert_eq!(m.model_ms, 590);
    assert_eq!(m.reasoning_ms, 0);
    // A still-running response is not classified as a text-only or silent stop.
    assert_eq!(m.silent_unfinished, Some(0));
    let mut idle = StallRecorder::default();
    idle.send_started(0);
    idle.send_finished(5, None);
    let m = idle.finish(FinishFacts::default()).unwrap();
    assert_eq!(m.text_only_unfinished, None);
    assert_eq!(m.reasoning_time_share, None);
    assert_eq!(m.repeated_shingle_share, None);
}

#[test]
fn loop_hits_recoveries_and_shadow_hits_are_parsed_from_notices() {
    let mut r = StallRecorder::default();
    r.send_started(0);
    r.send_started(1);
    feed(
        &mut r,
        &[
            (
                2,
                notice(
                    "Reasoning gate: stream repeated reasoning in an exact cycle (repeated block). The generation was discarded",
                ),
            ),
            (
                3,
                notice(
                    "Reasoning gate: stream repeated reasoning (novelty collapsed: 72% repeated phrasing). The generation",
                ),
            ),
            (
                4,
                notice(
                    "Stopped: reasoning gate hit again (stream repeated reasoning (replayed paragraphs)) after its one recovery attempt.",
                ),
            ),
            (
                5,
                notice(
                    "Reasoning gate: the output token limit was spent without any answer or tool call. The generation",
                ),
            ),
            (
                6,
                notice(
                    "Novelty shadow: repeated_pct=64 hit_ms=900 after_hit_ms=1500 outcome=tool_call",
                ),
            ),
            (
                7,
                notice(
                    "Novelty shadow: repeated_pct=80 hit_ms=100 after_hit_ms=250 outcome=guard_stop",
                ),
            ),
            (8, notice("Context compacted")),
        ],
    );
    let m = r
        .finish(FinishFacts {
            shadow_enabled: true,
            ..FinishFacts::default()
        })
        .unwrap();
    assert_eq!(
        m.loop_hits,
        LoopHits {
            exact_cycle: 1,
            novelty_collapse: 1,
            paragraph_replay: 1,
            other: 1,
            ..LoopHits::default()
        }
    );
    assert_eq!(m.reasoning_recoveries, 3);
    assert_eq!(m.reasoning_recoveries_per_turn, Some(1.5));
    let shadow = m.shadow_novelty.unwrap();
    assert_eq!((shadow.hits, shadow.after_hit_ms), (2, 1_750));
    assert_eq!(shadow.outcomes["tool_call"], 1);
    assert_eq!(shadow.outcomes["guard_stop"], 1);
}

#[test]
fn typed_loop_stops_are_counted_by_kind_whatever_the_wording() {
    let mut r = StallRecorder::default();
    r.send_started(0);
    let kinds = [
        "exact_cycle",
        "code_block",
        "statements",
        "paragraphs",
        "header_run",
        "phrase",
        "hesitation",
        "added_later",
    ];
    for (at, kind) in kinds.into_iter().enumerate() {
        // The engine's own event, so a change to its shape fails here.
        let event = match serde_json::from_value(json!(kind)) {
            Ok(kind) => crate::rpc::typed_notice(
                &crate::agent::ui::ui_event::UiEvent::new(
                    crate::agent::ui::ui_event::EventKind::Recovery,
                    "any wording",
                )
                .with_detail(crate::agent::ui::ui_event::EventDetail::LoopStop {
                    kind,
                    repeated: "text".into(),
                    stop: 1,
                    retrying: true,
                    record: None,
                }),
            ),
            Err(_) => json!({"event":"notice","message":"m",
                "detail":{"type":"loop_stop","kind":kind,"retrying":false}}),
        };
        feed(&mut r, &[(at as u64 + 1, event)]);
    }
    let m = r.finish(FinishFacts::default()).unwrap();
    assert_eq!(
        m.loop_hits,
        LoopHits {
            exact_cycle: 1,
            code_block: 1,
            statements: 1,
            paragraph_replay: 1,
            header_run: 1,
            phrase: 1,
            hesitation: 1,
            other: 1,
            novelty_collapse: 0,
        }
    );
    // The final stop of a turn is a hit, not a recovery.
    assert_eq!(m.reasoning_recoveries, 7);
    // Reports saved before these kinds existed still load.
    let old: LoopHits = serde_json::from_value(json!({"exact_cycle": 2, "other": 1})).unwrap();
    assert_eq!((old.exact_cycle, old.code_block), (2, 0));
}

#[test]
fn repeated_shingle_share_matches_detector_semantics() {
    let mut r = StallRecorder::default();
    r.send_started(0);
    feed(&mut r, &[(1, start("a"))]);
    // 14 words split across deltas mid-word: the second 7-word half repeats the first.
    feed(
        &mut r,
        &[
            (2, reasoning("one two three four fi")),
            (
                3,
                reasoning("ve six seven one two three four five six seven"),
            ),
        ],
    );
    feed(&mut r, &[(4, end("a"))]);
    r.send_finished(5, Some("completed"));
    let m = r.finish(FinishFacts::default()).unwrap();
    // 8 shingles; only the last one repeats the first without overlapping it.
    assert_eq!(m.reasoning_shingles, 8);
    assert_eq!(m.repeated_shingle_share, Some(1.0 / 8.0));
}

#[test]
fn reasoning_token_share_is_unknown_without_reported_reasoning_tokens() {
    let r = stalled_trace();
    let facts = FinishFacts {
        usage_complete: true,
        output_tokens: 200,
        reasoning_tokens: 0,
        ..FinishFacts::default()
    };
    assert_eq!(r.finish(facts).unwrap().reasoning_token_share, None);
    let facts = FinishFacts {
        reasoning_tokens: 50,
        ..facts
    };
    assert_eq!(r.finish(facts).unwrap().reasoning_token_share, Some(0.25));
    let facts = FinishFacts {
        usage_complete: false,
        ..facts
    };
    assert_eq!(r.finish(facts).unwrap().reasoning_token_share, None);
}

#[test]
fn duplicate_calls_use_exact_input_digests_and_never_claim_zero_from_partial_traces() {
    let calls = vec![
        record(1, "read", "a"),
        record(2, "read", "a"),
        record(3, "read", "b"),
        record(4, "bash", "a"),
        record(5, "read", "a"),
        record(6, "bash", "a"),
    ];
    let mut trace = ToolTrace {
        complete: true,
        calls: Some(calls),
        ..ToolTrace::default()
    };
    fn facts(trace: &ToolTrace) -> FinishFacts<'_> {
        FinishFacts {
            tool_trace: Some(trace),
            ..FinishFacts::default()
        }
    }
    let r = stalled_trace();
    let m = r.finish(facts(&trace)).unwrap();
    assert_eq!(
        (m.duplicate_tool_calls, m.duplicate_tool_calls_lower_bound),
        (Some(3), false)
    );
    assert_eq!(m.duplicate_read_calls, Some(2));
    trace.complete = false;
    let m = r.finish(facts(&trace)).unwrap();
    assert_eq!(
        (m.duplicate_tool_calls, m.duplicate_tool_calls_lower_bound),
        (Some(3), true)
    );
    assert_eq!(m.duplicate_read_calls, Some(2));
    trace.calls = Some(vec![record(1, "bash", "a"), record(2, "bash", "a")]);
    let m = r.finish(facts(&trace)).unwrap();
    assert_eq!(m.duplicate_tool_calls, Some(1));
    assert_eq!(m.duplicate_read_calls, None);
    trace.calls = Some(vec![record(1, "read", "a")]);
    assert_eq!(r.finish(facts(&trace)).unwrap().duplicate_tool_calls, None);
    trace.complete = true;
    assert_eq!(
        r.finish(facts(&trace)).unwrap().duplicate_read_calls,
        Some(0)
    );
    trace.calls_omitted = 1;
    assert_eq!(r.finish(facts(&trace)).unwrap().duplicate_tool_calls, None);
    assert_eq!(r.finish(facts(&trace)).unwrap().duplicate_read_calls, None);
}

#[test]
fn announcement_detection_requires_a_concrete_action_verb() {
    for yes in [
        "I'll run the tests now.",
        "Let me check calc.py first.",
        "OK. Now I\u{2019}ll go ahead and edit the file.",
        "I'm going to read snake.py",
        "Next I'll quickly verify it.",
    ] {
        assert!(announces_action(yes), "{yes}");
    }
    for no in [
        "Let me know if you need more.",
        "I'll summarize: DONE",
        "I ran the tests and they pass.",
        "Bill'll run it", // not a first-person announcement
        "DONE",
    ] {
        assert!(!announces_action(no), "{no}");
    }
}

#[test]
fn worker_and_unknown_nodes_do_not_create_responses() {
    let mut r = StallRecorder::default();
    r.send_started(0);
    feed(
        &mut r,
        &[
            (
                1,
                json!({"event":"state_node","node":{"id":"wk","kind":"worker","parent":null,"result":{"phase":"running"}}}),
            ),
            (
                1,
                json!({"event":"state_node","node":{"id":"w","kind":"inference","parent":"wk","result":{"phase":"running"}}}),
            ),
            (
                2,
                json!({"event":"state_node","node":{"id":"t","kind":"tool","parent":null,"result":{"phase":"running"}}}),
            ),
            (3, text("orphan text")),
        ],
    );
    r.send_finished(4, Some("completed"));
    let m = r.finish(FinishFacts::default()).unwrap();
    assert_eq!(m.responses, 0);
    assert_eq!(m.announced_not_taken, None);
}
