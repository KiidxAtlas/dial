use super::*;
use serde_json::json;

#[test]
fn task_ledger_unifies_todo_and_deliverable_obligations_and_syncs_control() {
    let mut todo = TodoList::default();
    assert!(
        !todo
            .call(&json!({"op": "set", "tasks": [{"content": "Verify fix"}]}))
            .is_error
    );
    let mut control = json!({
        "working_state": {
            "deliverables": [
                {"id": "d1", "description": "Ship patch", "status": "blocked"}
            ]
        }
    });
    todo.save_to_control(&mut control);
    let work = Obligations::collect(&todo, &control);

    assert!(control["todo"].is_array());
    assert_eq!(work.rejection_outcome(), TurnOutcome::Blocked);
    let blocker = work
        .completion_blocker()
        .expect("open step and blocked deliverable must block completion");
    assert!(blocker.contains("blocked"));
    let notice = work
        .outstanding_notice()
        .expect("blocked turn should surface outstanding notice");
    assert!(notice.contains("1 execution step(s)") && notice.contains("1 required deliverable(s)"));
}

#[test]
fn corrected_target_only_inherits_steps_explicitly_resumed_for_it() {
    let mut todo = TodoList::default();
    let mut control = json!({"current_instruction_entry_id":"first"});
    let call = |todo: &mut TodoList, control: &Value, args| {
        assert!(
            !todo
                .call_for_instruction(&args, control["current_instruction_entry_id"].as_str())
                .is_error
        );
    };
    call(
        &mut todo,
        &control,
        json!({"op":"set","tasks":[{"content":"Deploy old target"}]}),
    );
    call(
        &mut todo,
        &control,
        json!({"op":"block","reason":"Old target needs a deployment key"}),
    );
    assert_eq!(
        Obligations::collect(&todo, &control).rejection_outcome(),
        TurnOutcome::Blocked
    );

    // A new instruction can add its own steps without adopting the old blocker.
    control["current_instruction_entry_id"] = json!("correction");
    assert!(
        Obligations::collect(&todo, &control)
            .completion_blocker()
            .is_none()
    );
    call(
        &mut todo,
        &control,
        json!({"op":"append","tasks":[{"content":"Inspect the corrected target"}]}),
    );
    todo.save_to_control(&mut control);
    assert!(!control["todo"].to_string().contains("correction"));
    let mut restored = TodoList::default();
    restored.restore_scoped(&control["todo"], &control).unwrap();
    let work = Obligations::collect(&restored, &control);
    let blocker = work.completion_blocker().unwrap();
    assert!(blocker.contains("Inspect the corrected target"));
    assert!(!blocker.contains("deployment key"));
    assert_eq!(work.rejection_outcome(), TurnOutcome::Incomplete);

    call(&mut restored, &control, json!({"op":"done"}));
    assert!(
        Obligations::collect(&restored, &control)
            .completion_blocker()
            .is_none()
    );
    assert!(restored.has_open(), "past work stays in the ledger");
    call(
        &mut restored,
        &control,
        json!({"op":"block","index":1,"reason":"User still requires a deployment key"}),
    );
    let work = Obligations::collect(&restored, &control);
    assert_eq!(work.rejection_outcome(), TurnOutcome::Blocked);
    assert!(
        work.completion_blocker()
            .unwrap()
            .contains("User still requires")
    );
}

#[test]
fn different_snapshot_of_same_length_does_not_inherit_instruction_scope() {
    let mut original = TodoList::new();
    let mut control = json!({"current_instruction_entry_id":"old"});
    assert!(
        !original
            .call_for_instruction(
                &json!({"op":"set","tasks":[{"content":"old"}]}),
                Some("old")
            )
            .is_error
    );
    original.save_to_control(&mut control);
    let mut other = control["todo"].clone();
    other[0]["content"] = json!("replacement");
    original.restore_scoped(&other, &control).unwrap();
    assert!(!Obligations::collect(&original, &control).has_open_steps());
    assert!(Obligations::collect(&original, &json!({})).has_open_steps());
}
