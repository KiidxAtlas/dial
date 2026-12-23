use super::*;
#[test]
fn coherent_runtime_work_and_worker_control_have_independent_outcomes() {
    let output = ToolOutput {
        execution: Default::default(),
        text: "partial work".into(),
        is_error: true,
        data: Some(serde_json::json!({"jobs":[{"status":"incomplete"}]})),
    };
    assert_eq!(
        result_phase("task", &serde_json::json!({"prompt":"inspect"}), &output),
        Phase::Incomplete
    );
    let observed = ToolOutput {
        is_error: false,
        ..output
    };
    assert_eq!(
        result_phase("task", &serde_json::json!({"action":"status"}), &observed),
        Phase::Completed
    );
    assert_eq!(normalize(Phase::Running, &observed), Phase::Incomplete);
    assert_eq!(
        normalize(Phase::Completed, &ToolOutput::err("failed execution")),
        Phase::Failed
    );
}

#[test]
fn model_history_keeps_controller_execution_and_integrity_facts() {
    use crate::runtime::execution::{
        Completeness, ObservationKind, OutputIntegrity, ProcessOutcome,
    };
    let output = ToolOutput::ok("observed child exit".into())
        .with_observation(ObservationKind::Wait, true)
        .with_process(ProcessOutcome {
            started: true,
            exit_code: Some(3),
            signal: None,
            timed_out: false,
            cancelled: false,
            output_complete: true,
        })
        .with_output_integrity(OutputIntegrity {
            capture: Completeness::Complete,
            retention: Completeness::Partial,
            presentation: Completeness::Partial,
            ..Default::default()
        });
    let history = message("call-1", &output);
    assert_eq!(history["dial_execution"]["observation"]["satisfied"], true);
    assert_eq!(history["dial_execution"]["process"]["exit_code"], 3);
    assert_eq!(history["dial_execution"]["output"]["capture"], "complete");
    assert_eq!(history["dial_execution"]["output"]["retention"], "partial");
    assert_eq!(history["dial_execution_status"], "ok");
}

#[test]
fn history_records_a_typed_result_origin_and_null_for_executed_calls() {
    let executed = message("c1", &ToolOutput::ok("ran".to_owned()));
    assert_eq!(executed["dial_result_origin"], serde_json::Value::Null);
    let duplicate = message(
        "c2",
        &ToolOutput::ok("[Not executed: identical to your earlier ...]".to_owned())
            .with_result_origin(ResultOrigin::Duplicate {
                call_id: "c1".into(),
            }),
    );
    assert_eq!(
        duplicate["dial_result_origin"],
        serde_json::json!({"kind":"duplicate","call_id":"c1"})
    );
    let mut refused = ToolOutput::err("Failed-operation retry barrier: x")
        .with_status(ToolStatus::Blocked)
        .with_effects(Effects::None);
    refused.execution.retry_barrier = true;
    let barrier = message("c3", &refused);
    assert_eq!(
        barrier["dial_result_origin"],
        serde_json::json!({"kind":"retry_barrier"})
    );
    assert_eq!(
        skipped("c4", "This call was not executed.")["dial_result_origin"],
        serde_json::json!({"kind":"skipped"})
    );
}

#[test]
fn edit_projection_is_named_digest_bound_and_never_applied_to_errors() {
    let model = "[a.txt#ABCD]\nupdated (+1 -1 lines)\n1:new\n";
    let raw = format!("{model}\nchange preview (+1 -1 lines)\n-old\n+new\n");
    let output = edit_projection(raw.clone(), model.into());
    assert_eq!(message_for("edit", "id", &output)["content"], model);
    assert_eq!(message("id", &output)["content"], raw);
    for name in ["bash", "extension_edit", "write"] {
        assert_eq!(message_for(name, "id", &output)["content"], raw);
    }
    for case in 0..5 {
        let mut changed = output.clone();
        match case {
            0 => changed.is_error = true,
            1 => changed.text.push_str("\nwarning: hook annotation"),
            2 => changed.execution.status = Some(ToolStatus::Blocked),
            3 => changed.data.as_mut().unwrap()[EDIT_PROJECTION]["producer"] = "extension".into(),
            4 => {
                changed.data.as_mut().unwrap()[EDIT_PROJECTION]["anchored_text"] =
                    "unobserved".into()
            }
            _ => unreachable!(),
        }
        assert_eq!(
            message_for("edit", "id", &changed)["content"],
            changed.text,
            "case {case}"
        );
    }
}

#[test]
fn appended_controller_text_keeps_a_valid_edit_projection() {
    let model = "[a.txt#ABCD]\nupdated (+1 -1 lines)\n1:new\n";
    let raw = format!("{model}\nchange preview (+1 -1 lines)\n-old\n+new\n");
    let mut output = edit_projection(raw.clone(), model.into());
    let check = "\n\n[Post-edit check; edit remains applied]\npassed: unit\n";
    append_text(&mut output, check);
    // A post-edit check no longer exposes the duplicate diff to the model.
    let content = message_for("edit", "id", &output)["content"].clone();
    assert_eq!(content, format!("{model}{check}"));
    assert_eq!(message("id", &output)["content"], format!("{raw}{check}"));
    // A projection that was already stale stays stale.
    let mut stale = edit_projection(raw, model.into());
    stale.text.push_str("\nhook annotation");
    append_text(&mut stale, check);
    assert_eq!(message_for("edit", "id", &stale)["content"], stale.text);
}

#[test]
fn recovery_annotation_is_additive_and_only_present_when_recovery_is_needed() {
    let blocked = ToolOutput::err("denied").with_status(ToolStatus::Blocked);
    let blocked_message = message("id", &blocked);
    assert_eq!(blocked_message["dial_recovery"]["retry"], "withheld");
    assert_eq!(blocked_message["dial_recovery"]["next"], "respect_boundary");
    assert_eq!(blocked_message["dial_execution_status"], "blocked");
    let plain = message("id", &ToolOutput::ok("done".into()));
    assert!(plain.get("dial_recovery").is_none());
}

#[test]
fn outcome_normalization_satisfies_shared_invariants_across_full_domain() {
    use crate::runtime::invariants::{cancellation_cannot_succeed, failed_cannot_prove};
    let statuses = [
        ToolStatus::Ok,
        ToolStatus::Error,
        ToolStatus::Blocked,
        ToolStatus::Skipped,
        ToolStatus::Timeout,
        ToolStatus::Aborted,
    ];
    let effects_domain = [Effects::None, Effects::Known, Effects::Unknown];
    for status in statuses {
        for effects in effects_domain {
            let output = ToolOutput::ok("payload".into())
                .with_status(status)
                .with_effects(effects);
            let phase = normalize(Phase::Completed, &output);
            let cancelled = status == ToolStatus::Aborted;
            cancellation_cannot_succeed(cancelled, phase).unwrap();
            let grants_proof = phase == Phase::Completed
                && !output.is_error
                && output.execution.diagnostic.is_none();
            failed_cannot_prove(status, effects, grants_proof).unwrap();
        }
    }
}

#[test]
fn typed_diagnostic_is_preserved_in_history_annotation() {
    use crate::runtime::execution::{Diagnostic, DiagnosticCode};
    let output = ToolOutput::err("arbitrary wording")
        .with_status(ToolStatus::Error)
        .with_effects(Effects::None)
        .with_diagnostic(Diagnostic::new(
            DiagnosticCode::RateLimited,
            "arbitrary wording",
        ));
    let history = message("call-diag", &output);
    assert_eq!(
        history["dial_execution"]["diagnostic"]["code"],
        "rate_limited"
    );
    assert!(output.is_error);
}
