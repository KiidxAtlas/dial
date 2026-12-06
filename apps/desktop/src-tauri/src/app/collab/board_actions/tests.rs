use super::*;
use crate::app::{
    Model,
    collab::{DelegatedRunner, Worker},
};
use std::path::Path;

#[test]
fn ipc_action_payloads_use_explicit_kinds_and_reject_stale_rows() {
    let action = serde_json::from_value(
        serde_json::json!({"kind":"addNote", "category":"project", "text":"Keep me"}),
    )
    .unwrap();
    let mut mind = Mind::open(Path::new(":memory:")).unwrap();
    write_board(&mut mind, action, 10).unwrap();
    let id = mind.saved_notes().unwrap()[0].id;
    write_board(
        &mut mind,
        BoardAction::EditNote {
            id,
            text: "Edited".into(),
        },
        11,
    )
    .unwrap();
    assert_eq!(mind.saved_notes().unwrap()[0].note.text, "Edited");
    assert!(
        write_board(
            &mut mind,
            BoardAction::EditNote {
                id: id + 1,
                text: "Wrong row".into()
            },
            12
        )
        .is_err()
    );
    let task = mind
        .queue_research(Some("Remove this queued task"), 13)
        .unwrap();
    assert!(write_board(&mut mind, BoardAction::RemoveReport { id: task.id }, 14).is_err());
    write_board(&mut mind, BoardAction::RemoveQueuedTask { id: task.id }, 14).unwrap();
    assert!(mind.board().unwrap().tasks.is_empty());
}

#[test]
fn stopping_a_starting_worker_does_not_abort_the_companion_turn_or_another_job() {
    let dir = tempfile::tempdir().unwrap();
    let mut chat = Chat::default();
    chat.queue_test_research(dir.path().join("companion.json"));
    let id = mind(&mut chat).unwrap().start_task().unwrap().unwrap().id;
    let tab = Tab::new(Model::starting(), None);
    let tab_id = tab.id;
    let tabs = Tabs::new(tab);
    chat.worker = Some(Worker {
        task: id,
        tab: tab_id,
        prompt: "Research".into(),
        stage: Stage::Arming,
        since: std::time::Instant::now(),
    });
    assert!(stop_research(&mut chat, &tabs, id + 1).is_err());
    assert!(chat.worker.is_some());
    assert!(stop_research(&mut chat, &tabs, id).unwrap().is_none());
    assert!(chat.worker.is_none());
    assert!(mind(&mut chat).unwrap().board().unwrap().findings[0].failed);

    let plan = dial_desktop_companion::mind::Plan {
        delegate: vec![dial_desktop_companion::mind::DelegationSpec {
            goal: "Check".into(),
            prompt: "Check".into(),
        }],
        ..Default::default()
    };
    mind(&mut chat).unwrap().apply(&plan, 10).unwrap();
    let id = mind(&mut chat)
        .unwrap()
        .start_delegation()
        .unwrap()
        .unwrap()
        .id;
    chat.delegations.push(DelegatedRunner {
        delegation_id: id,
        tab: tab_id,
        goal: "Check".into(),
        prompt: "Check".into(),
        session_id: None,
        launch: Default::default(),
        retry_at: None,
        last_state: "running".into(),
        since: std::time::Instant::now(),
        last_activity: None,
        stall_check: None,
        activity_at: None,
        step: None,
        waiting: None,
        journal_seen: None,
        stalled_at: None,
    });
    assert!(stop_delegation(&mut chat, &tabs, id + 1).is_err());
    assert_eq!(chat.delegations.len(), 1);
    assert!(stop_delegation(&mut chat, &tabs, id).unwrap().is_none());
    assert_eq!(
        mind(&mut chat).unwrap().board().unwrap().delegations[0].state,
        "cancelled"
    );
}
