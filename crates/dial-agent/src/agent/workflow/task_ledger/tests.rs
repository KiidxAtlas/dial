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
    let mut packet_cache = PacketCache::default();
    TaskLedger::sync_todos(&todo, &mut control, &mut packet_cache);

    assert!(control["todo"].is_array());
    assert_eq!(
        TaskLedger::rejection_outcome(&todo, &control),
        TurnOutcome::Blocked
    );
    let blocker = TaskLedger::completion_blocker(&todo, &control)
        .expect("open step and blocked deliverable must block completion");
    assert!(blocker.contains("blocked"));
    let notice = TaskLedger::outstanding_notice(&todo, &control)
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
        TaskLedger::rejection_outcome(&todo, &control),
        TurnOutcome::Blocked
    );

    // A new instruction can add its own steps without adopting the old blocker.
    control["current_instruction_entry_id"] = json!("correction");
    assert!(TaskLedger::completion_blocker(&todo, &control).is_none());
    call(
        &mut todo,
        &control,
        json!({"op":"append","tasks":[{"content":"Inspect the corrected target"}]}),
    );
    TaskLedger::store_todos(&todo, &mut control);
    assert!(!control["todo"].to_string().contains("correction"));
    let mut restored = TodoList::default();
    TaskLedger::restore_todos(&mut restored, &control["todo"], &control).unwrap();
    let blocker = TaskLedger::completion_blocker(&restored, &control).unwrap();
    assert!(blocker.contains("Inspect the corrected target"));
    assert!(!blocker.contains("deployment key"));
    assert_eq!(
        TaskLedger::rejection_outcome(&restored, &control),
        TurnOutcome::Incomplete
    );

    call(&mut restored, &control, json!({"op":"done"}));
    assert!(TaskLedger::completion_blocker(&restored, &control).is_none());
    assert!(restored.has_open(), "past work stays in the ledger");
    call(
        &mut restored,
        &control,
        json!({"op":"block","index":1,"reason":"User still requires a deployment key"}),
    );
    assert_eq!(
        TaskLedger::rejection_outcome(&restored, &control),
        TurnOutcome::Blocked
    );
    assert!(
        TaskLedger::completion_blocker(&restored, &control)
            .unwrap()
            .contains("User still requires")
    );
}
