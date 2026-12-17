use super::*;
use serde_json::json;

#[test]
fn replay_respects_original_text_and_harness_boundaries() {
    let mut record = json!({"role":"user","dial_turn_draft":{"original":"typed"},
        "content":[{"type":"text","text":"sent"},{"type":"image_url"}]});
    assert_eq!(
        classify_session_message(&record),
        ReplayItem::User {
            text: "typed".into(),
            images: 1
        }
    );
    record["dial_transient"] = json!(true);
    assert!(matches!(
        classify_session_message(&record),
        ReplayItem::Harness {
            lane: HarnessLane::Hidden,
            ..
        }
    ));
}

#[test]
fn replay_selects_one_reasoning_source() {
    for (plain, expected) in [("direct", "direct"), (" ", "one two")] {
        let message = json!({"role":"assistant","reasoning_content":plain,"dial_provider_content":[
            {"type":"thinking","thinking":"one "},{"type":"redacted_thinking","thinking":"ignored"},
            {"type":"thinking","thinking":"two"}]});
        assert_eq!(
            classify_session_message(&message),
            ReplayItem::Assistant {
                text: String::new(),
                reasoning: expected.into()
            }
        );
    }
}

#[test]
fn replay_preserves_unknown_and_prefers_failure_on_conflict() {
    for (mut message, expected) in [
        (json!({"content":"error"}), None),
        (json!({"dial_execution_status":"future"}), None),
        (
            json!({"dial_execution_status":"blocked","is_error":false}),
            Some(true),
        ),
        (
            json!({"dial_execution_status":"ok","dial_evidence":{"is_error":true}}),
            Some(true),
        ),
        (
            json!({"dial_child_tool_result":{"is_error":false}}),
            Some(false),
        ),
    ] {
        message["role"] = json!("tool");
        let ReplayItem::Tool { outcome, .. } = classify_session_message(&message) else {
            panic!("{message}")
        };
        assert_eq!(outcome.is_error, expected, "{message}");
    }
}

#[test]
fn classifies_marked_and_unmarked_harness_records() {
    let rollover = json!({"role": "user", "dial_context_rollover": true, "content": "rolled"});
    assert_eq!(
        classify_user_record(&rollover, "rolled"),
        UserRecordClass::Harness(HarnessLane::ContextReset)
    );

    let transient = json!({"role": "user", "dial_transient": true, "content": "hidden"});
    assert_eq!(
        classify_user_record(&transient, "hidden"),
        UserRecordClass::Harness(HarnessLane::Hidden)
    );
    assert!(is_harness_user_message(&transient, "hidden"));

    let notice = json!({"role": "user", "content": "<dial-notice kind=\"x\">hi</dial-notice>"});
    assert_eq!(
        classify_user_record(&notice, "<dial-notice kind=\"x\">hi</dial-notice>"),
        UserRecordClass::Harness(HarnessLane::Recovery)
    );
    assert_eq!(
        strip_notice_tags("<dial-notice kind=\"x\">hi</dial-notice>"),
        "hi"
    );

    let human =
        json!({"role": "user", "dial_structured_text": true, "content": "<dial-notice>quoted"});
    assert_eq!(
        classify_user_record(&human, "<dial-notice>quoted"),
        UserRecordClass::User
    );
    assert!(!is_harness_user_message(&human, "<dial-notice>quoted"));
}
