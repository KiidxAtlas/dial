use super::*;
use serde_json::json;

#[test]
fn blocked_step_and_blocked_deliverable_drive_rejection_outcome_and_blocker_text() {
    let mut todo = TodoList::default();
    assert!(
        !todo
            .call(&json!({"op": "set", "tasks": [{"content": "Deploy build"}]}))
            .is_error
    );
    assert!(
        !todo
            .call(&json!({"op": "block", "index": 1, "reason": "missing prod credentials"}))
            .is_error
    );
    let empty_working = json!({});
    let obligations = Obligations::collect(&todo, &empty_working);
    assert!(obligations.has_external_blocker());
    assert_eq!(obligations.rejection_outcome(), TurnOutcome::Blocked);
    let blocker = obligations
        .completion_blocker()
        .expect("blocked step refuses completion");
    assert!(blocker.contains("Deploy build: missing prod credentials"));

    let empty_todo = TodoList::default();
    let blocked_working = json!({
        "working_state": {"deliverables": [
            {"id": "d1", "description": "Signed bundle", "status": "blocked", "reason": "no key"}
        ]}
    });
    let obligations = Obligations::collect(&empty_todo, &blocked_working);
    assert!(obligations.has_external_blocker());
    assert_eq!(obligations.rejection_outcome(), TurnOutcome::Blocked);
    assert!(obligations.completion_blocker().is_some());
}

#[test]
fn open_steps_refuse_completion_while_optional_follow_ups_do_not() {
    let mut todo = TodoList::default();
    assert!(
        !todo
            .call(&json!({
                "op": "set",
                "tasks": [
                    {"content": "Write parser", "status": "completed"},
                    {"content": "Add benchmark", "kind": "follow_up"}
                ]
            }))
            .is_error
    );
    let working = json!({});
    let obligations = Obligations::collect(&todo, &working);
    assert!(!obligations.has_open_steps());
    assert!(!obligations.has_external_blocker());
    assert_eq!(obligations.rejection_outcome(), TurnOutcome::Incomplete);
    assert!(obligations.completion_blocker().is_none());
    let notice = obligations
        .outstanding_notice()
        .expect("optional follow-up stays reported");
    assert!(notice.contains("0 execution step(s)"));
    assert!(notice.contains("1 optional follow-up(s)"));
}

#[test]
fn next_action_prefers_the_first_ready_step_then_actionable_deliverables() {
    let mut todo = TodoList::default();
    let tasks = json!({"op":"set","tasks":[
        {"content":"first"}, {"content":"second","depends_on":[]}
    ]});
    assert!(!todo.call(&tasks).is_error);
    let control = json!({"working_state":{"deliverables":[
        {"id":"legacy","description":"unconfirmed","status":"cancelled"},
        {"id":"wait","description":"key","status":"blocked"},
        {"id":"ship","description":"build","status":"in_progress"}
    ]}});
    for (index, next, count) in [(1, "first", 3), (2, "second", 2)] {
        let snapshot = Obligations::collect(&todo, &control);
        assert_eq!(snapshot.next_action(), Some(next));
        assert_eq!(snapshot.unblocked_work(), count);
        assert!(!todo.call(&json!({"op":"done","index":index})).is_error);
    }
    let snapshot = Obligations::collect(&todo, &control);
    assert_eq!(snapshot.next_action(), Some("ship"));
    assert_eq!(snapshot.unblocked_work(), 1);
    assert_eq!(snapshot.remaining_work(), 3);
    assert_eq!(snapshot.rejection_outcome(), TurnOutcome::Blocked);
}
