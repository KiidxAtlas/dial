use super::*;
use crate::runtime::tool_output::ToolOutput;

#[test]
fn rpc_policy_observation_cannot_override_the_clients_explicit_allowlist() {
    for allowed in [false, true] {
        let mut ui = PrintUi::new(
            OutputFormat::Json,
            if allowed {
                vec!["write".into()]
            } else {
                vec![]
            },
        );
        ui.rpc_event(
            "policy_explanation",
            &serde_json::json!({
                "call_id":"print-call", "tool":"write", "explanation":{"reason":"automatic_mode"},
                "message":"automatic mode"
            }),
        );
        assert_eq!(ui.rpc_approval("write"), allowed);
    }
}

#[test]
fn out_of_order_same_tool_results_keep_their_own_timing_and_failure() {
    let mut ui = PrintUi::new(OutputFormat::Json, vec![]);
    use serde_json::json;

    ui.rpc_event(
        "tool_call",
        &json!({"call_id":"slow","name":"read","summary":"large source"}),
    );
    ui.rpc_event(
        "tool_call",
        &json!({"call_id":"fast","name":"read","summary":"missing source"}),
    );
    ui.rpc_event(
        "tool_timing",
        &json!({"call_id":"fast","name":"read","seconds":0.25}),
    );
    ui.rpc_event(
        "tool_result",
        &json!({"call_id":"fast","name":"read","text":"file not found","is_error":true}),
    );
    ui.rpc_event(
        "tool_timing",
        &json!({"call_id":"slow","name":"read","seconds":2.0}),
    );
    ui.rpc_event(
        "tool_result",
        &json!({"call_id":"slow","name":"read","text":"source contents","is_error":false}),
    );
    let results = ui
        .calls
        .iter()
        .map(|call| {
            (
                call["call_id"].as_str().unwrap(),
                call["seconds"].as_f64().unwrap(),
                call["is_error"].as_bool().unwrap(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(results, [("slow", 2.0, false), ("fast", 0.25, true)]);
}

#[test]
fn clipped_tool_preview_keeps_true_line_count_without_showing_wire_marker_or_tail() {
    for (text, expected) in [
        (
            format!(
                "one\ntwo\nthree\nfour\nfive\nsix\n{}",
                "log entry\n".repeat(3000)
            ),
            "  one\n  two\n  three\n  four\n  five\n  six\n  … 3000 more lines".into(),
        ),
        (
            format!("{}\nundisplayed detail\nlast line", "x".repeat(30_000)),
            format!("  {} [truncated]\n  … 2 more lines", "x".repeat(160)),
        ),
    ] {
        let frame = crate::rpc::tool_result_event(None, "read", &ToolOutput::ok(text));
        assert_eq!(ToolResultText::from_rpc(&frame).preview(), expected);
    }
}

#[test]
fn delivered_answer_succeeds_without_completed_work_but_not_when_rejected_or_denied() {
    for (outcome, text, interrupted, denied, error, expected) in [
        (
            crate::agent::TurnOutcome::Answered,
            "reply",
            false,
            false,
            None,
            0,
        ),
        (
            crate::agent::TurnOutcome::Answered,
            "",
            false,
            false,
            None,
            2,
        ),
        (
            crate::agent::TurnOutcome::Answered,
            "reply",
            true,
            false,
            None,
            2,
        ),
        (
            crate::agent::TurnOutcome::Answered,
            "reply",
            false,
            true,
            None,
            3,
        ),
        (
            crate::agent::TurnOutcome::Answered,
            "reply",
            false,
            false,
            Some("failed"),
            1,
        ),
        (
            crate::agent::TurnOutcome::Incomplete,
            "reply",
            false,
            false,
            None,
            2,
        ),
    ] {
        let mut ui = PrintUi::new(OutputFormat::Json, vec![]);
        if denied {
            assert!(!ui.rpc_approval("write"));
        }
        let reply = serde_json::json!({"outcome":outcome,"text":text,"interrupted":interrupted,
            "steps":1,"completed":false});
        let result = error.map_or(Ok(&reply), Err);
        assert_eq!(
            ui.rpc_finish(result, "session-test", std::time::Duration::ZERO, None)
                .unwrap(),
            expected,
            "{outcome:?} text={text:?} interrupted={interrupted} denied={denied} error={error:?}"
        );
    }
}
