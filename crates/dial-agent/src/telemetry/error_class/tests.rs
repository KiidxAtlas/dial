use super::*;
use crate::runtime::execution::ProcessOutcome;
use serde_json::json;

fn failed(data: Option<serde_json::Value>) -> ToolOutput {
    ToolOutput {
        data,
        ..ToolOutput::err("diagnostic prose that must not be read")
    }
}

fn process(started: bool, exit_code: Option<i32>, signal: Option<i32>) -> ToolOutput {
    let mut output = failed(None);
    output.execution.process = Some(ProcessOutcome {
        started,
        exit_code,
        signal,
        timed_out: false,
        cancelled: false,
        output_complete: true,
    });
    output
}

#[test]
fn only_errored_calls_get_a_class() {
    let output = failed(None);
    for status in [
        ToolStatus::Ok,
        ToolStatus::Blocked,
        ToolStatus::Skipped,
        ToolStatus::Timeout,
        ToolStatus::Aborted,
    ] {
        assert_eq!(error_class("bash", status, &output), None, "{status:?}");
    }
    assert_eq!(
        error_class("read", ToolStatus::Error, &output),
        Some("tool_error")
    );
}

#[test]
fn error_class_uses_only_known_tool_kind_pairs() {
    for (tool, kind, expected) in [
        ("read", "read_fetch_required", "read_fetch_required"),
        ("bash", "sqlite_wal_guard", "sqlite_wal_guard"),
        ("read", "sqlite_wal_guard", "tool_error"),
        ("bash", "unexpected-secret", "tool_error"),
    ] {
        let output = failed(Some(json!({"error_kind":kind})));
        assert_eq!(
            error_class(tool, ToolStatus::Error, &output),
            Some(expected)
        );
    }
}

#[test]
fn edits_are_classed_by_their_typed_outcome() {
    let class = |data| error_class("edit", ToolStatus::Error, &failed(data));
    assert_eq!(
        class(Some(json!({"edit":{"outcome":"source_changed"}}))),
        Some("edit_source_changed")
    );
    assert_eq!(
        class(Some(json!({"edit":{"outcome":"target_not_found"}}))),
        Some("edit_target_not_found")
    );
    assert_eq!(class(None), Some("edit_refused"));
    assert_eq!(
        error_class("ast_edit", ToolStatus::Error, &failed(None)),
        Some("edit_refused")
    );
}

#[test]
fn a_failing_check_is_not_a_broken_verify() {
    let class = |data| error_class("verify", ToolStatus::Error, &failed(data));
    assert_eq!(
        class(Some(json!({"counts":{"passed":2,"failed":1}}))),
        Some("check_failed")
    );
    assert_eq!(
        class(Some(json!({"counts":{"passed":0,"failed":0}}))),
        Some("verify_refused")
    );
    assert_eq!(class(None), Some("verify_refused"));
}

#[test]
fn processes_are_classed_by_how_they_ended() {
    let class = |output: &ToolOutput| error_class("bash", ToolStatus::Error, output);
    assert_eq!(class(&process(false, None, None)), Some("not_started"));
    assert_eq!(class(&process(true, None, Some(9))), Some("signalled"));
    assert_eq!(class(&process(true, Some(2), None)), Some("nonzero_exit"));
    assert_eq!(
        class(&process(true, Some(127), None)),
        Some("command_not_found")
    );
    assert_eq!(
        class(&process(true, Some(126), None)),
        Some("not_executable")
    );
    assert_eq!(class(&process(true, Some(0), None)), Some("tool_error"));
    let mut partial = process(true, Some(1), None);
    partial.execution.process.as_mut().unwrap().output_complete = false;
    assert_eq!(class(&partial), Some("capture_incomplete"));
    assert_eq!(
        class(&failed(Some(json!({"resource_exhausted":true})))),
        Some("resource_exhausted")
    );
}

#[test]
fn unknown_effects_outrank_every_other_class() {
    let mut output = failed(Some(json!({"edit":{"outcome":"target_not_found"}})));
    output.execution.effects = Effects::Unknown;
    assert_eq!(
        error_class("edit", ToolStatus::Error, &output),
        Some("effects_unknown")
    );
}

#[test]
fn calls_refused_before_running_are_bad_arguments() {
    let class = |kind: &str| {
        error_class(
            "read",
            ToolStatus::Error,
            &failed(Some(json!({"call_form": {"kind": kind}}))),
        )
    };
    for kind in ["schema", "malformed_arguments", "invalid_arguments"] {
        assert_eq!(class(kind), Some("bad_args"), "{kind}");
    }
    assert_eq!(class("unknown_tool"), Some("unknown_tool"));
    assert_eq!(class("batch_contract"), Some("call_refused"));
    // A refused edit is a bad call, not an edit outcome.
    assert_eq!(
        error_class(
            "edit",
            ToolStatus::Error,
            &failed(Some(json!({"call_form": {"kind": "schema"}})))
        ),
        Some("bad_args")
    );
}
