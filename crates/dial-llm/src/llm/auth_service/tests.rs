use super::*;

#[test]
fn interactive_aliases_are_not_wire_ids() {
    for alias in ["claude", "chatgpt", "codex", "openai-codex"] {
        let target = resolve_target(alias).unwrap();
        assert_eq!(Target::canonical(alias), None, "{alias}");
        assert_eq!(Target::canonical(target.id()), Some(target));
    }
}

#[test]
fn active_logout_never_falls_back_to_forgetting_all_registrations() {
    let home = tempfile::tempdir().unwrap();
    let store = Provider {
        target: Target::OpenAi,
        dir: home.path().to_owned(),
    };
    let state = serde_json::json!({"accounts": {
        "saved": {"client_id":"old", "subject":"a", "email":"saved", "tokens":null}
    }});
    crate::platform::atomic::write_private(
        &chatgpt::credential_path(store.directory()),
        &serde_json::to_vec(&state).unwrap(),
    )
    .unwrap();
    assert!(store.logout(Logout::ActiveChatGpt).is_err());
    assert_eq!(store.accounts().unwrap()[0].key, "saved");
    store.logout(Logout::AllLocal).unwrap();
    assert!(store.accounts().unwrap().is_empty());
}
