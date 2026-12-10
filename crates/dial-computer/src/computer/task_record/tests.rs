use serde_json::json;

use super::*;
use crate::computer::verified::ActionOutcome;

#[test]
fn task_record_preserves_verified_steps_across_blocker_and_resume() {
    let mut store = TaskStore::default();
    let started = store
        .start("draft-1".into(), "Draft report email".into())
        .unwrap();
    assert_eq!(started.status, TaskStatus::InProgress);

    store
        .record_step(
            "draft-1",
            RecordedStep {
                step_id: "fill_subject".into(),
                description: "Filled subject 'Q4 Report'".into(),
                outcome: ActionOutcome::Verified,
                input_sent: true,
                evidence: json!({ "value": "Q4 Report" }),
                timestamp_ms: 100,
            },
        )
        .unwrap();
    store
        .record_step(
            "draft-1",
            RecordedStep {
                step_id: "fill_body".into(),
                description: "Drafted report summary".into(),
                outcome: ActionOutcome::Verified,
                input_sent: true,
                evidence: json!({ "bytes": 120 }),
                timestamp_ms: 200,
            },
        )
        .unwrap();

    let blocked = store
        .block(TaskBlockRequest {
            task_id: "draft-1".into(),
            step_id: "select_recipient".into(),
            kind: BlockerKind::AmbiguousTarget,
            question: "The report is ready. Which of these two recipients did you mean?".into(),
            options: vec!["alex@acme.com".into(), "alex@personal.io".into()],
            resume_hint: "Fill To with chosen recipient.".into(),
        })
        .unwrap();
    assert_eq!(blocked.status, TaskStatus::Blocked);
    let handoff = blocked.blocker.as_ref().expect("blocker recorded");
    assert_eq!(handoff.completed_summary.len(), 2);
    assert!(handoff.formatted_message.contains("Completed so far:"));
    assert!(
        handoff
            .formatted_message
            .contains("Which of these two recipients did you mean?")
    );
    assert!(handoff.formatted_message.contains("alex@acme.com"));

    // Cannot complete while blocked.
    assert!(store.complete("draft-1", json!({})).is_err());

    let resumed = store.resume("draft-1", "alex@acme.com".into()).unwrap();
    assert_eq!(resumed.status, TaskStatus::InProgress);
    assert!(resumed.blocker.is_none());
    assert!(resumed.is_step_verified("fill_subject"));
    assert!(resumed.is_step_verified("fill_body"));
    assert_eq!(resumed.resolutions.len(), 1);
    assert_eq!(resumed.resolutions[0].answer, "alex@acme.com");

    let completed = store
        .complete("draft-1", json!({ "recipient": "alex@acme.com" }))
        .unwrap();
    assert_eq!(completed.status, TaskStatus::Completed);
}

#[test]
fn task_record_refuses_false_success_when_unknown_step_is_unresolved() {
    let mut store = TaskStore::default();
    store.start("export-1".into(), "Export PDF".into()).unwrap();
    store
        .record_step(
            "export-1",
            RecordedStep {
                step_id: "export_pdf".into(),
                description: "Export timed out after clicking Save".into(),
                outcome: ActionOutcome::Unknown,
                input_sent: true,
                evidence: json!({}),
                timestamp_ms: 100,
            },
        )
        .unwrap();

    let err = store
        .complete("export-1", json!({}))
        .expect_err("must refuse completion while an unknown step is unverified");
    assert!(err.contains("unverified unknown steps"), "{err}");

    // Once verified by a subsequent check, completion succeeds.
    store
        .record_step(
            "export-1",
            RecordedStep {
                step_id: "export_pdf".into(),
                description: "Verified exported PDF on disk".into(),
                outcome: ActionOutcome::Verified,
                input_sent: false,
                evidence: json!({ "path": "report.pdf" }),
                timestamp_ms: 200,
            },
        )
        .unwrap();
    let done = store
        .complete("export-1", json!({ "path": "report.pdf" }))
        .unwrap();
    assert_eq!(done.status, TaskStatus::Completed);
}
