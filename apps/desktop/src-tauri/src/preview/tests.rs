use super::*;
use dial_client::Entry;

#[test]
fn the_session_preview_exercises_every_row_kind() {
    let model = model(Preview::Session, "/work/app");
    let entries = model.conversation.entries();
    let has = |f: fn(&Entry) -> bool| entries.iter().any(f);
    assert!(has(|e| matches!(e, Entry::User(_))));
    assert!(has(
        |e| matches!(e, Entry::Assistant(a) if !a.reasoning.is_empty())
    ));
    assert!(has(|e| matches!(e, Entry::Tool(t) if t.result.is_none())));
    assert!(has(
        |e| matches!(e, Entry::Tool(t) if t.result.as_ref().is_some_and(|r| r.is_error))
    ));
    assert!(has(|e| matches!(e, Entry::Notice(_))));
    assert_eq!(model.conversation.pending_approvals().len(), 1);
    assert_eq!(model.conversation.todo().len(), 4);
    assert!(model.conversation.turn_running());
    assert_eq!(
        model
            .changed_paths()
            .into_iter()
            .map(|(path, _)| path)
            .collect::<Vec<_>>(),
        [
            "/work/app/src/server/limiter.rs",
            "/work/app/src/server/router.rs",
            "/work/app/src-tauri/icons/128x128@2x.png"
        ]
    );
    assert_eq!(model.title(), "Rate limiting for the public API");
}

#[test]
fn the_demo_preview_covers_every_activity_outcome_and_row_kind() {
    use std::collections::BTreeSet;
    let workspace = crate::view::Workspace::new("/work/app", None);
    let model = model(Preview::Demo, "/work/app");
    let snapshot =
        serde_json::to_value(crate::view::Snapshot::new(&model, Some(&workspace), 0)).unwrap();
    let entries = snapshot["entries"].as_array().unwrap();
    let values = |field: &str| -> BTreeSet<&str> {
        entries.iter().filter_map(|e| e[field].as_str()).collect()
    };
    let set = |text: &'static str| text.split_whitespace().collect::<BTreeSet<_>>();
    assert_eq!(
        values("kind"),
        set("user assistant tool received notice error")
    );
    assert_eq!(
        values("activity"),
        set(
            "read inspect search write edit run jobs verify verifyPlan web webSearch image plan workers ask other"
        )
    );
    assert_eq!(
        values("outcome"),
        set(
            "toolError blocked skipped timedOut aborted invalidInvocation unsupportedOperation providerUnavailable cancelled expectedExit commandFailed commandSucceeded checkFailed checkPassed checkReused checkIncomplete"
        )
    );
    assert_eq!(values("state"), set("running succeeded failed unknown"));
    let batches: Vec<_> = entries.iter().filter_map(|e| e["batch"].as_u64()).collect();
    assert!(batches.windows(2).any(|pair| pair[0] == pair[1]));
    assert!(batches.windows(2).any(|pair| pair[0] != pair[1]));
    assert_eq!(snapshot["turnFiles"].as_object().unwrap().len(), 2);
    assert_eq!(snapshot["approvals"].as_array().unwrap().len(), 1);
    assert!(!snapshot["question"].is_null());
    assert!(entries.iter().any(|e| e["editPreview"].is_string()));
    assert!(entries.iter().any(|e| e["output"]["caption"] == "diff"));
    assert!(entries.iter().any(|e| e["abandoned"] == true));
    // `&settled` drops the running turn; the move proposal must then end the newest answer.
    let live_turn = entries.iter().rposition(|e| e["kind"] == "user").unwrap();
    let newest = entries[..live_turn]
        .iter()
        .rfind(|e| e["kind"] == "assistant")
        .unwrap();
    assert!(
        newest["text"]
            .as_str()
            .unwrap()
            .contains("```dial-move-chat")
    );
}

#[test]
fn the_empty_preview_has_sessions_but_no_conversation() {
    let model = model(Preview::Empty, "/work/app");
    assert!(model.conversation.entries().is_empty());
    assert!(!model.sessions.is_empty());
    assert!(model.sessions.iter().all(|s| !s.current));
}

#[test]
fn the_question_preview_waits_on_an_answerable_question() {
    let model = model(Preview::Question, "/work/app");
    assert!(model.conversation.pending_approvals().is_empty());
    let request = model.conversation.question().expect("an open question");
    assert!(crate::engine::QuestionRef::of(request).is_some());
    assert!(model.conversation.turn_running());
}
