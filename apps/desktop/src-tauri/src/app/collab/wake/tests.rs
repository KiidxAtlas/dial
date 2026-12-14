use super::*;
use crate::app::collab::{Prefs, prefs_path};

#[test]
fn wake_opt_in_survives_reload_without_changing_other_companion_preferences() {
    let home = tempfile::tempdir().unwrap();
    let path = prefs_path(&crate::launcher::app_dir(Some(home.path())).unwrap());
    assert!(path.starts_with(home.path()));
    let home = Some(home.path());
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    // A Desktop version without wake word wrote just these two fields.
    std::fs::write(path, br#"{"speakReplies":true,"collapsed":true}"#).unwrap();
    assert!(!load_prefs(home).wake_word);
    for enabled in [true, false] {
        set(home, enabled).unwrap();
        assert_eq!(
            load_prefs(home),
            Prefs {
                speak_replies: true,
                collapsed: true,
                wake_word: enabled,
            },
        );
    }
}

#[test]
fn handoff_requires_an_explicit_recorder_release() {
    use serde_json::json;
    assert!(confirm_release(Err("timed out".into())).is_err());
    assert!(confirm_release(Err("stop refused".into())).is_err());
    assert!(confirm_release(Ok(json!({"live":false,"stopped":true}))).is_err());
    assert!(
        confirm_release(Ok(
            json!({"live":false,"stopped":true,"capture_released":false})
        ))
        .is_err()
    );
    assert!(
        confirm_release(Ok(
            json!({"live":false,"stopped":true,"capture_released":true})
        ))
        .is_ok()
    );
}

#[cfg(unix)]
#[test]
fn project_open_arms_saved_wake_in_background() {
    use crate::app::{SelectedEngine, Source, project_tests::test_shared, session_tests::workers};
    let dir = tempfile::tempdir().unwrap();
    let program = workers::fixture_engine(dir.path());
    let mut shared = test_shared(Source::Engine {
        program: program.clone(),
        origin: crate::launcher::EngineOrigin::Flag,
        args: vec![],
    });
    shared.home = Some(dir.path().to_string_lossy().into_owned());
    *shared.selected.lock().unwrap() = Some(SelectedEngine {
        program,
        browser_warning: None,
    });
    set(home_of(&shared), true).unwrap();
    shared.open(dir.path()).unwrap();
    let mut inner = shared.lock();
    let root = inner.sessions.root().unwrap().to_owned();
    let chat = &inner.collab_chats[&root];
    assert!(chat.voice.wake_word && chat.voice.retains_tab());
    assert_ne!(chat.tab, inner.sessions.tabs().active().id);
    assert_eq!(inner.sessions.tabs().iter().count(), 2);

    // Model the recorder and foreground chat as different engine sessions.
    use crate::engine::Update;
    use dial_client::{Event, Message, Ready};
    use serde_json::json;
    let recorder = chat.tab;
    let store = Store::new(Some(dir.path().join("identities")));
    let ada = store.create("Ada", None, None, None).unwrap().def.id;
    let routes = names(chat.catalog(), Some(&store));
    assert!(routes.iter().any(|r| r.route.is_none() && r.current));
    assert!(
        routes
            .iter()
            .any(|r| r.route == Some("dial") && r.id == "dial")
    );
    let route = routes.iter().find(|r| r.route == Some("identity")).unwrap();
    assert_eq!(route.title, "Ada");
    for tab in inner.sessions.tabs_mut().iter_mut() {
        let session = if tab.id == recorder {
            "standby"
        } else {
            "selected"
        };
        tab.apply(Update::Connected(Box::new(Ready {
            session_id: session.into(),
            engine_version: None,
            model: "fixture".into(),
            supported_protocol_versions: vec![1],
            methods: vec![],
            capabilities: vec![],
            raw: json!({"event":"ready", "session_id":session, "features":{
                "live_wake_routes":true, "live_wake_chats":true, "identity_context":true
            }}),
        })));
        if tab.id == recorder {
            tab.model.voice.wake_word = true;
            tab.model.voice.listening = true;
            tab.model.voice.wake_changed(true);
            tab.model.voice.preview_wake(1, "check the build");
            tab.model.voice.level = 47;
        }
    }
    let voice = crate::app::snapshot_of(&mut inner).voice;
    assert_eq!(voice.companion_wake, Some("active"));
    assert!(voice.wake_enabled);
    assert_eq!(voice.wake_preview.as_deref(), Some("check the build"));
    assert_eq!(voice.level, 47);
    assert!(!voice.listening && !voice.wake_word && !voice.wake_active);
    assert!(voice.heard.is_none() && voice.queued.is_empty());
    let source = inner
        .sessions
        .tabs()
        .iter()
        .find(|t| t.id == recorder)
        .unwrap();
    let update = Update::Message(Message::Event(Event {
        kind: "live_wake".into(),
        body: json!({"event":"live_wake", "session_id":"standby", "active":false,
            "chat_id":route.id, "chat_title":route.title, "text":"hello"}),
    }));
    let chats = &inner.collab_chats[&root];
    assert!(destination(chats, inner.sessions.tabs().active(), &update).is_none());
    let wake = destination(chats, source, &update).unwrap();
    let prompt = |id, title| {
        selected_prompt(&store, &root, &inner, id, title, "hello".into())
            .map(|command| command.request().2)
    };
    assert_eq!(prompt("dial", "Dial").unwrap(), json!({"text":"hello"}));
    let saved = store.create("Sam", None, None, None).unwrap().def.id;
    store
        .select(&root, "selected", Some(saved.clone()), false)
        .unwrap();
    assert_eq!(
        prompt(&wake.id, &wake.title).unwrap()["identity_context"]["id"],
        ada
    );
    assert_eq!(
        prompt("dial", "Dial").unwrap()["identity_context"]["id"],
        saved
    );
    assert!(prompt(&wake.id, "Sam").is_err());
    store.create("Ada", None, None, None).unwrap();
    assert!(prompt(&wake.id, "Ada").is_err());

    // Exercise the same selected-tab send as begin_handoff, through the RPC transport.
    let command = selected_prompt(
        &store,
        &root,
        &inner,
        "dial",
        "Dial",
        "what time is it".into(),
    )
    .unwrap();
    let reply = inner
        .sessions
        .tabs_mut()
        .active_mut()
        .submit_prompt(command)
        .unwrap();
    let sent = tauri::async_runtime::block_on(crate::app::rpc_reply(
        reply,
        Some(std::time::Duration::from_secs(5)),
    ))
    .unwrap();
    assert_eq!(sent["outcome"], "completed");
    let request = std::fs::read_to_string(dir.path().join("prompt-requests")).unwrap();
    let request: serde_json::Value = serde_json::from_str(&request).unwrap();
    assert_eq!(request["method"], "send");
    assert_eq!(request["params"]["text"], "what time is it");

    // Yielding clears the voice request immediately. Idle collection must still keep the
    // recorder alive, even after the model reducer has processed the stop response.
    inner.collab_chats.get_mut(&root).unwrap().creation = None;
    let tab = inner.sessions.tabs_mut().get_mut(1).unwrap();
    tab.model.voice = Default::default();
    assert!(tab.model.voice.start_with_wake_word(None, true).is_some());
    let (handoff, reply) = yield_to_chat_locked(&mut inner, &root).unwrap().unwrap();
    assert!(yield_to_chat_locked(&mut inner, &root).is_err());
    assert!(!inner.collab_chats[&root].voice.retains_tab());
    inner
        .sessions
        .tabs_mut()
        .get_mut(1)
        .unwrap()
        .model
        .voice
        .stopped();
    let voice = crate::app::snapshot_of(&mut inner).voice;
    assert_eq!(voice.companion_wake, None);
    assert!(voice.wake_enabled);
    assert_eq!(voice.wake_preview, None);
    let retained = inner.collab_chats[&root].retained_tabs();
    assert_eq!(retained, vec![recorder]);
    assert!(
        inner
            .sessions
            .tabs_mut()
            .close_idle_except(&retained)
            .is_empty()
    );
    confirm_release(tauri::async_runtime::block_on(crate::app::rpc_reply(
        reply,
        Some(std::time::Duration::from_secs(5)),
    )))
    .unwrap();
    assert!(handoff.finish(&mut inner, &root));
    assert!(inner.collab_chats[&root].retained_tabs().is_empty());
    arm_locked(&shared, &mut inner, &root).unwrap();
    assert!(inner.collab_chats[&root].voice.retains_tab());

    disarm_locked(&mut inner, &root);
    assert!(!inner.collab_chats[&root].voice.retains_tab());
}
