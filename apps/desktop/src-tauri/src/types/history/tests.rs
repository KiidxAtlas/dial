use super::*;
use crate::types::Source;
use serde_json::json;

fn fixture() -> (tempfile::TempDir, Store, String) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(Some(dir.path().join("types")));
    let id = store
        .create(TypeDef {
            name: "Notebook".into(),
            html: "first".into(),
            ..Default::default()
        })
        .unwrap()
        .id;
    (dir, store, id)
}

#[test]
fn restores_content_and_can_undo_without_rebinding_a_conversation() {
    let (_dir, store, id) = fixture();
    assert!(store.history(&id).unwrap().versions.is_empty());
    store
        .claim_session(&id, "/private".into(), "original".into())
        .unwrap();
    store.set_state(&id, &json!({"tab":2})).unwrap();
    let (item, _) = store
        .add_item(
            &id,
            serde_json::from_value(json!({"title":"A"})).unwrap(),
            Some(Source {
                text: "quote".into(),
                workspace: Some("/private".into()),
                session_id: Some("original".into()),
            }),
        )
        .unwrap();
    store
        .update(
            &id,
            &json!({"html":"second", "sessions":{"/new":"current"}}),
        )
        .unwrap();
    store.remove_item(&id, &item.id).unwrap();
    store.set_state(&id, &json!(null)).unwrap();
    let history = store.history(&id).unwrap();
    assert_eq!(
        history
            .versions
            .iter()
            .map(|v| v.before.as_str())
            .collect::<Vec<_>>(),
        ["state", "items", "design", "items", "state"]
    );
    let key = &history.versions[2].key;
    let saved = fs::read_to_string(store.history_dir(&id).unwrap().join(key)).unwrap();
    assert!(!saved.contains("/private") && !saved.contains("original"));
    store.restore(&id, &history.revision, key).unwrap();
    let full = store.get(&id).unwrap();
    assert_eq!(store.app_html(&id).unwrap(), "first");
    assert_eq!(full.items[0].fields, item.fields);
    assert_eq!(full.items[0].source.as_ref().unwrap().session_id, None);
    assert_eq!(full.state, json!({"tab":2}));
    assert_eq!(full.def.sessions["/new"], "current");
    let undo = store.history(&id).unwrap();
    assert_eq!(undo.versions[0].before, "restore");
    store
        .restore(&id, &undo.revision, &undo.versions[0].key)
        .unwrap();
    assert_eq!(store.app_html(&id).unwrap(), "second");
    let full = store.get(&id).unwrap();
    assert!(full.items.is_empty() && full.state.is_null());
}

#[test]
fn rejects_stale_unlisted_and_corrupt_versions_without_overwriting() {
    let (_dir, store, id) = fixture();
    store.set_state(&id, &json!(1)).unwrap();
    let old = store.history(&id).unwrap();
    let key = &old.versions[0].key;
    store.set_state(&id, &json!(2)).unwrap();
    let current = store.history(&id).unwrap();
    assert!(store.restore(&id, &old.revision, key).is_err());
    assert!(
        store
            .restore(&id, &current.revision, "../state.json")
            .is_err()
    );
    fs::write(store.history_dir(&id).unwrap().join(key), b"{}").unwrap();
    assert!(store.restore(&id, &current.revision, key).is_err());
    assert_eq!(store.get(&id).unwrap().state, json!(2));
    assert_eq!(store.history(&id).unwrap().versions.len(), 2);
}

#[test]
fn prunes_oldest_entries_skips_unchanged_state_and_clears_on_delete() {
    let (_dir, store, id) = fixture();
    for n in 0..=KEEP {
        store.set_state(&id, &json!(n)).unwrap();
    }
    store.set_state(&id, &json!(KEEP)).unwrap();
    let history = store.history(&id).unwrap();
    assert_eq!(history.versions.len(), KEEP);
    store
        .restore(&id, &history.revision, &history.versions[KEEP - 1].key)
        .unwrap();
    assert_eq!(store.get(&id).unwrap().state, json!(0));
    let dir = store.history_dir(&id).unwrap();
    store.delete(&id).unwrap();
    assert!(!dir.exists());
}

#[test]
fn recovery_remains_available_after_a_late_write_failure() {
    let (_dir, store, id) = fixture();
    store.update(&id, &json!({"html":""})).unwrap();
    store.set_state(&id, &json!(42)).unwrap();
    let history = store.history(&id).unwrap();
    // A directory blocks both installing the old app and cleaning it up on rollback.
    let blocked = store.dir(&id).unwrap().join("app.html");
    fs::create_dir(&blocked).unwrap();
    store
        .restore(&id, &history.revision, &history.versions[1].key)
        .unwrap_err();
    fs::remove_dir(blocked).unwrap();
    let recovery = store.history(&id).unwrap();
    assert_eq!(recovery.versions[0].before, "restore");
    store
        .restore(&id, &recovery.revision, &recovery.versions[0].key)
        .unwrap();
    assert_eq!(store.get(&id).unwrap().state, json!(42));
    assert_eq!(store.app_html(&id).unwrap(), "");
}

#[test]
fn cannot_reuse_a_confirmation_across_identical_project_copies() {
    let (dir, store, id) = fixture();
    store.set_state(&id, &json!(1)).unwrap();
    let shared = store.history(&id).unwrap();
    let app = store.dir(&id).unwrap();
    let project = super::super::project_types(dir.path()).join(&id);
    fs::create_dir_all(&project).unwrap();
    for file in ["type.json", "items.json", "app.html", "state.json"] {
        fs::copy(app.join(file), project.join(file)).unwrap();
    }
    store.set_project(Some(dir.path()));
    let local = store.history(&id).unwrap();
    assert!(local.versions.is_empty());
    assert_ne!(shared.revision, local.revision);
    assert!(
        store
            .restore(&id, &shared.revision, &shared.versions[0].key)
            .is_err()
    );
}
