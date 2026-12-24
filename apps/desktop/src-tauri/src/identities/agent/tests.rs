use super::*;

fn fixture() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(Some(dir.path().to_owned()));
    (dir, store)
}

fn manage(store: &Store, args: Value) -> Result<Effect, String> {
    call(store, "/workspace", "chat-a", TOOL, args)
}

#[test]
fn default_lock_blocks_all_agent_mutation_routes_but_not_users() {
    let (_dir, store) = fixture();
    store.create("Reviewer", None, None, None).unwrap();
    let before = store.get("reviewer").unwrap().def;
    let cases = [
        json!({"action":"create","name":"Other"}),
        json!({"action":"update","id":"reviewer","patch":{"name":"Other","agentsMd":"notes"}}),
        json!({"action":"duplicate","id":"reviewer"}),
        json!({"action":"add_file","id":"reviewer","name":"notes.txt","content":"notes"}),
        json!({"action":"update_file","id":"reviewer","file_id":"file","note":"note"}),
        json!({"action":"remove_file","id":"reviewer","file_id":"file"}),
        json!({"action":"add_link","id":"reviewer","url":"https://example.org"}),
        json!({"action":"update_link","id":"reviewer","link_id":"link","patch":{}}),
        json!({"action":"remove_link","id":"reviewer","link_id":"link"}),
        json!({"action":"add_doc","id":"reviewer","title":"Readme","content":"notes"}),
        json!({"action":"update_doc","id":"reviewer","doc_id":"doc","patch":{}}),
        json!({"action":"remove_doc","id":"reviewer","doc_id":"doc"}),
        json!({"action":"save_action","id":"reviewer","name":"Review","prompt":"Summarize"}),
        json!({"action":"remove_action","id":"reviewer","action_id":"missing"}),
        json!({"action":"switch","id":"reviewer"}),
        json!({"action":"use_default"}),
    ];
    for args in cases {
        assert_eq!(
            manage(&store, args.clone()).unwrap_err(),
            selection::LOCKED,
            "{args}"
        );
    }
    assert_eq!(
        call(
            &store,
            "/workspace",
            "chat-a",
            DELETE_TOOL,
            json!({"id":"reviewer"})
        )
        .unwrap_err(),
        selection::LOCKED
    );
    assert_eq!(store.get("reviewer").unwrap().def, before);
    assert!(store.preferences(None).unwrap().selections.is_empty());
    assert_eq!(
        manage(&store, json!({"action":"list"})).unwrap().output[0]["id"],
        "reviewer"
    );
    store
        .select("/workspace", "chat-a", Some("reviewer".into()), false)
        .unwrap();
    store
        .update_meta(
            "reviewer",
            MetaPatch {
                description: Some("from user".into()),
                ..Default::default()
            },
        )
        .unwrap();
    store.delete_for_user("reviewer").unwrap();
    assert_eq!(
        store.selected_identity("/workspace", "chat-a").unwrap(),
        Some(None)
    );
}

#[test]
fn unlocked_operations_attribute_changes_and_protect_other_chats() {
    let (dir, store) = fixture();
    store.set_agent_locked(false).unwrap();
    let store = Store::new(Some(dir.path().to_owned()));
    assert!(!store.preferences(None).unwrap().agent_locked);
    manage(&store, json!({"action":"create","name":"Reviewer"})).unwrap();
    store
        .select("/other", "chat-a", Some("reviewer".into()), false)
        .unwrap();
    manage(
        &store,
        json!({"action":"update","id":"reviewer","patch":{"agentsMd":"Check tests."}}),
    )
    .unwrap();
    assert_eq!(store.get("reviewer").unwrap().agents_md, "Check tests.");
    assert_eq!(
        store.selected_identity("/other", "chat-a").unwrap(),
        Some(Some("reviewer".into()))
    );
    let file = manage(
        &store,
        json!({"action":"add_file","id":"reviewer","name":"notes.txt","content":"notes"}),
    )
    .unwrap()
    .output["addedFile"]
        .clone();
    manage(
        &store,
        json!({"action":"update_file","id":"reviewer","file_id":file,"note":"reference"}),
    )
    .unwrap();
    manage(
        &store,
        json!({"action":"remove_file","id":"reviewer","file_id":file}),
    )
    .unwrap();
    let link = manage(
        &store,
        json!({"action":"add_link","id":"reviewer","url":"https://example.org"}),
    )
    .unwrap()
    .output["addedLink"]
        .clone();
    manage(
        &store,
        json!({"action":"update_link","id":"reviewer","link_id":link,"patch":{"content":"notes"}}),
    )
    .unwrap();
    manage(
        &store,
        json!({"action":"remove_link","id":"reviewer","link_id":link}),
    )
    .unwrap();
    let doc = manage(
        &store,
        json!({"action":"add_doc","id":"reviewer","title":"Readme","content":"notes"}),
    )
    .unwrap()
    .output["addedDoc"]
        .clone();
    manage(
        &store,
        json!({"action":"update_doc","id":"reviewer","doc_id":doc,"patch":{"enabled":false}}),
    )
    .unwrap();
    manage(
        &store,
        json!({"action":"remove_doc","id":"reviewer","doc_id":doc}),
    )
    .unwrap();
    assert!(
        manage(
            &store,
            json!({"action":"switch","id":"reviewer","session":"chat-b"})
        )
        .is_err()
    );
    assert!(manage(&store, json!({"action":"delete","id":"reviewer"})).is_err());
    let copy = manage(&store, json!({"action":"duplicate","id":"reviewer"}))
        .unwrap()
        .output["created"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(store.get(&copy).unwrap().def.changed_by_agent);
    assert_eq!(store.get(&copy).unwrap().agents_md, "Check tests.");
    manage(&store, json!({"action":"switch","id":copy})).unwrap();
    let prefs = store.preferences(None).unwrap();
    assert_eq!(
        prefs.selections["/workspace\0chat-a"].id.as_deref(),
        Some(copy.as_str())
    );
    assert!(prefs.selections["/workspace\0chat-a"].changed_by_agent);
    assert!(!prefs.selections["/other\0chat-a"].changed_by_agent);
    store
        .select("/other", "chat-b", Some(copy.clone()), false)
        .unwrap();
    assert!(
        call(
            &store,
            "/workspace",
            "chat-a",
            DELETE_TOOL,
            json!({"id":copy})
        )
        .unwrap()
        .deleted
    );
    assert_eq!(
        store.selected_identity("/workspace", "chat-a").unwrap(),
        Some(None)
    );
    assert!(store.get(&copy).is_err());
    let prefs = store.preferences(None).unwrap();
    assert_eq!(prefs.selections["/other\0chat-b"].id, None);
    assert!(prefs.selections["/other\0chat-b"].changed_by_agent);
    assert_eq!(
        prefs.selections["/other\0chat-a"].id.as_deref(),
        Some("reviewer")
    );
    manage(&store, json!({"action":"use_default"})).unwrap();
    store.set_agent_locked(true).unwrap();
    let reopened = Store::new(Some(dir.path().to_owned()));
    assert!(reopened.preferences(None).unwrap().agent_locked);
    assert_eq!(
        manage(&reopened, json!({"action":"use_default"})).unwrap_err(),
        selection::LOCKED
    );
}

#[test]
fn selection_migrates_once_preserves_explicit_default_and_round_trips() {
    let (dir, store) = fixture();
    store.create("Reviewer", None, None, None).unwrap();
    let legacy =
        std::collections::BTreeMap::from([("/workspace\0chat-a".into(), "reviewer".into())]);
    store.preferences(Some(legacy.clone())).unwrap();
    store.select("/workspace", "chat-b", None, false).unwrap();
    store
        .select("/workspace", "chat-b", Some("reviewer".into()), true)
        .unwrap();
    let reopened = Store::new(Some(dir.path().to_owned()));
    assert_eq!(
        reopened.selected_identity("/workspace", "chat-a").unwrap(),
        Some(Some("reviewer".into()))
    );
    assert_eq!(
        reopened.selected_identity("/workspace", "chat-b").unwrap(),
        Some(None)
    );
    assert_eq!(
        reopened.selected_identity("/other", "chat-a").unwrap(),
        None
    );
    reopened
        .select("/workspace", "chat-a", None, false)
        .unwrap();
    assert_eq!(
        reopened.preferences(Some(legacy)).unwrap().selections["/workspace\0chat-a"].id,
        None
    );
}

#[test]
fn unreadable_policy_fails_closed() {
    let (dir, store) = fixture();
    std::fs::write(dir.path().join("preferences.json"), "truncated").unwrap();
    assert!(
        manage(&store, json!({"action":"create","name":"Other"}))
            .unwrap_err()
            .contains("stays locked")
    );
    assert!(store.list().unwrap().is_empty());
}

#[test]
fn unlocked_agent_manages_manual_actions_but_not_automatic_actions() {
    let (dir, store) = fixture();
    store.create("Reviewer", None, None, None).unwrap();
    store.set_agent_locked(false).unwrap();
    let created = manage(
        &store,
        json!({"action":"save_action","id":"reviewer","name":"Review","prompt":"Summarize"}),
    )
    .unwrap();
    let id = created.output["savedAction"].as_str().unwrap();
    let reopened = Store::new(Some(dir.path().to_owned()));
    let before = reopened.get("reviewer").unwrap().def;
    assert!(before.changed_by_agent);
    assert_eq!(before.actions[0].prompt, "Summarize");
    assert!(!before.actions[0].on_load);
    assert_eq!(before.actions[0].every_minutes, None);
    assert_eq!(before.actions[0].scheduled_at, None);

    let future = super::super::now_ms() + 86_400_000;
    assert!(
        manage(
            &reopened,
            json!({"action":"save_action","id":"reviewer","name":"Review","prompt":"Summarize","scheduledAt":future})
        )
        .is_err()
    );
    for (on_load, every_minutes, scheduled_at) in
        [(true, Some(5), None), (false, None, Some(future))]
    {
        let automatic = reopened
            .save_action(
                "reviewer",
                Some(id),
                super::super::ActionDraft {
                    name: "Review".into(),
                    prompt: "Summarize again".into(),
                    on_load,
                    every_minutes,
                    scheduled_at,
                },
            )
            .unwrap();
        assert_ne!(before.actions[0].revision, automatic.revision);
        for args in [
            json!({"action":"save_action","id":"reviewer","action_id":id,"name":"Review","prompt":"Replace it"}),
            json!({"action":"remove_action","id":"reviewer","action_id":id}),
        ] {
            assert!(
                manage(&reopened, args)
                    .unwrap_err()
                    .contains("Only the user")
            );
        }
        assert_eq!(
            reopened.get("reviewer").unwrap().def.actions,
            vec![automatic]
        );
        let copy = reopened.duplicate("reviewer").unwrap();
        assert!(!copy.def.actions[0].on_load);
        assert_eq!(copy.def.actions[0].every_minutes, None);
        assert_eq!(copy.def.actions[0].scheduled_at, None);
        manage(
            &reopened,
            json!({"action":"remove_action","id":copy.def.id,"action_id":id}),
        )
        .unwrap();
        assert!(reopened.get(&copy.def.id).unwrap().def.actions.is_empty());
    }
}

#[test]
fn identity_tools_are_registered_as_load_on_demand() {
    let registration = registration();
    let tools = registration["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 2);
    for tool in tools {
        assert_eq!(tool["defer_loading"], true, "{}", tool["name"]);
    }
}
