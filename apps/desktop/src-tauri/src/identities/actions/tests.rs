use super::*;
use serde_json::json;
use std::sync::Barrier;

fn reviewer() -> (tempfile::TempDir, Store) {
    let root = tempfile::tempdir().unwrap();
    let store = Store::new(Some(root.path().to_owned()));
    store.create("Reviewer", None, None, None).unwrap();
    (root, store)
}

#[test]
fn one_time_date_is_only_consumed_by_one_matching_due_dispatch() {
    let (root, store) = reviewer();
    let draft = || {
        serde_json::from_value(json!({
            "name": "Review",
            "prompt": "Summarize",
            "onLoad": true,
            "scheduledAt": MAX_SCHEDULED_AT,
        }))
        .unwrap()
    };
    let old = store.save_action("reviewer", None, draft()).unwrap();
    let action = store
        .save_action("reviewer", Some(&old.id), draft())
        .unwrap();
    let scheduled = ActionRun {
        identity_id: "reviewer".into(),
        action_id: action.id.clone(),
        revision: action.revision.clone(),
        scheduled: true,
    };
    assert!(store.check_action_run(&scheduled, &action.prompt).is_err());
    assert_eq!(
        store.get("reviewer").unwrap().def.actions,
        vec![action.clone()]
    );

    // Simulate a persisted date that has now passed without making the test wait on a clock.
    let dir = store.identity_dir("reviewer").unwrap();
    let mut expected = store.get("reviewer").unwrap().def;
    expected.actions[0].scheduled_at = Some(0);
    Store::persist_def(&dir, &expected).unwrap();
    let stale = ActionRun {
        identity_id: scheduled.identity_id.clone(),
        action_id: scheduled.action_id.clone(),
        revision: old.revision,
        scheduled: true,
    };
    assert!(store.check_action_run(&stale, &action.prompt).is_err());
    assert!(
        store
            .check_action_run(&scheduled, "Different prompt")
            .is_err()
    );
    let manual: ActionRun = serde_json::from_value(json!({
        "identityId": "reviewer",
        "actionId": action.id,
        "revision": action.revision,
    }))
    .unwrap();
    assert!(!store.check_action_run(&manual, &action.prompt).unwrap());
    assert_eq!(store.get("reviewer").unwrap().def, expected);

    let other_window = Store::new(Some(root.path().to_owned()));
    let start = Barrier::new(2);
    let compete = |store: &Store| {
        start.wait();
        store.check_action_run(&scheduled, &action.prompt)
    };
    let winners = std::thread::scope(|scope| {
        let first = scope.spawn(move || compete(&store));
        let second = scope.spawn(move || compete(&other_window));
        [first.join().unwrap(), second.join().unwrap()]
            .into_iter()
            .filter(|result| *result == Ok(true))
            .count()
    });
    assert_eq!(winners, 1);
    let reopened = Store::new(Some(root.path().to_owned()));
    assert!(
        reopened
            .check_action_run(&scheduled, &action.prompt)
            .is_err()
    );
    assert!(!reopened.check_action_run(&manual, &action.prompt).unwrap());
    expected.actions[0].scheduled_at = None;
    assert_eq!(reopened.get("reviewer").unwrap().def, expected);
}

#[test]
fn saving_requires_a_valid_future_date_without_a_repeat_interval() {
    let (_root, store) = reviewer();
    for (scheduled_at, every_minutes, error) in [
        (0, None, "valid future date"),
        (MAX_SCHEDULED_AT + 1, None, "valid future date"),
        (MAX_SCHEDULED_AT, Some(5), "not both"),
    ] {
        let draft = ActionDraft {
            name: "Review".into(),
            prompt: "Summarize".into(),
            on_load: false,
            every_minutes,
            scheduled_at: Some(scheduled_at),
        };
        assert!(
            store
                .save_action("reviewer", None, draft)
                .unwrap_err()
                .contains(error)
        );
    }
    assert!(store.get("reviewer").unwrap().def.actions.is_empty());

    for draft in [
        json!({"name": "Review", "prompt": "Summarize"}),
        json!({"name": "Review", "prompt": "Summarize", "scheduledAt": null}),
    ] {
        let saved = store
            .save_action("reviewer", None, serde_json::from_value(draft).unwrap())
            .unwrap();
        assert_eq!(saved.scheduled_at, None);
    }
    // Unscheduled actions serialize without the new field, just like old persisted records.
    assert!(
        store
            .get("reviewer")
            .unwrap()
            .def
            .actions
            .iter()
            .all(|a| a.scheduled_at.is_none())
    );
}
