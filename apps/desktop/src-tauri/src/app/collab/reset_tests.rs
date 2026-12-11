use super::*;
use crate::app::{SelectedEngine, Source, project_tests::test_shared};
use std::{
    sync::mpsc,
    time::{Duration, Instant},
};

#[test]
#[ignore = "requires DIAL_TEST_ENGINE pointing to a built Engine"]
fn reset_replaces_the_selected_chat_and_deletes_only_the_requested_journals() {
    let program = PathBuf::from(std::env::var_os("DIAL_TEST_ENGINE").unwrap());
    let fixture = tempfile::tempdir().unwrap();
    let project = fixture.path().join("project");
    let home = fixture.path().join("dial-home");
    fs::create_dir(&project).unwrap();
    fs::create_dir(&home).unwrap();
    fs::write(home.join("config.toml"), "model = ''\nintegrations = []\n").unwrap();
    let mut shared = test_shared(Source::Engine {
        program: program.clone(),
        origin: launcher::EngineOrigin::Flag,
        args: vec![],
    });
    shared.home = Some(fixture.path().to_str().unwrap().to_owned());
    shared.dial_home = Some(home.clone());
    *shared.selected.lock().unwrap() = Some(SelectedEngine {
        program,
        browser_warning: None,
    });
    let (wake, events) = mpsc::channel();
    *shared.wake.lock().unwrap() = wake;
    shared.open(&project).unwrap();
    let root = shared.root().unwrap();
    let root = root.to_str().unwrap();
    let binding = shared.lock().collab_chats[root].binding.clone().unwrap();
    let until = |get: &dyn Fn(&Inner) -> Option<String>| {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let (result, closed) = {
                let mut inner = shared.lock();
                let (_, closed, _, _) =
                    shared.drain_sessions(&mut inner, None, None, None, &|_| {});
                (get(&inner), closed)
            };
            drop(closed);
            if let Some(result) = result {
                return result;
            }
            events
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap();
        }
    };
    let ordinary = until(&|inner| inner.sessions.tabs().active().session().map(str::to_owned));
    let wait_for_companion = || {
        until(&|inner| {
            let chat = &inner.collab_chats[root];
            chat.matches(inner.sessions.tabs().active())
                .then(|| chat.session.clone())
                .flatten()
        })
    };
    let rpc = |engine: &super::super::Engine, method, params| {
        engine
            .rpc(method, params)
            .unwrap()
            .recv_timeout(Duration::from_secs(20))
            .unwrap()
            .unwrap()
    };
    let delegated_engine = shared
        .spawn_companion(Path::new(root), "conversation")
        .unwrap();
    let delegated = rpc(&delegated_engine, "state", serde_json::json!({}))["session_id"]
        .as_str()
        .unwrap()
        .to_owned();
    drop(delegated_engine);
    route(&shared, root, Request::Open).unwrap();
    let original = wait_for_companion();
    assert_eq!(read_binding(&binding).unwrap(), Some(original.clone()));
    {
        let mut inner = shared.lock();
        let chat = inner.collab_chats.get_mut(root).unwrap();
        chat.own(&delegated);
        let mut mind = Mind::open(&binding.with_extension("mind.sqlite")).unwrap();
        mind.add_note("project", "remember this", 1).unwrap();
        chat.mind = Some(mind);
    }
    let list = || {
        let inner = shared.lock();
        let engine = inner.sessions.tabs().active().engine.as_ref().unwrap();
        rpc(
            engine,
            "list_sessions",
            serde_json::json!({"include_empty":true}),
        )["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["session_id"].as_str().unwrap().to_owned())
            .collect::<BTreeSet<_>>()
    };
    let initial_journals = list();
    for id in [&ordinary, &original, &delegated] {
        assert!(initial_journals.contains(id), "{id}");
    }

    let clear = |scope, expected: Option<&str>| {
        let reset = reset(&shared, root, scope, expected).unwrap();
        assert!(!reset.retired.is_empty());
        let replacement = wait_for_companion();
        assert!(
            lock_binding(&binding).is_err(),
            "reset still holds the binding reservation"
        );
        assert_eq!(read_binding(&binding).unwrap(), Some(replacement.clone()));
        let (deleted, failure) =
            delete_reset_journals(reset.retired, reset.ids, reset.cleanup.unwrap());
        finish_reset(&shared, root, &reset.slot, &deleted, failure).unwrap();
        let inner = shared.lock();
        assert!(
            inner
                .sessions
                .tabs()
                .active()
                .model
                .conversation
                .entries()
                .is_empty()
        );
        replacement
    };
    let replacement = clear(ResetScope::Transcript, Some(&original));
    assert_ne!(original, replacement);
    assert_eq!(
        shared
            .lock()
            .collab_chats
            .get_mut(root)
            .unwrap()
            .mind_view()
            .notes
            .len(),
        1
    );
    let mut expected = initial_journals;
    expected.remove(&original);
    expected.insert(replacement.clone());
    assert_eq!(list(), expected);

    let fresh = clear(ResetScope::All, None);
    assert_ne!(fresh, replacement);
    let reopened = Mind::open(&binding.with_extension("mind.sqlite")).unwrap();
    assert!(reopened.board().unwrap().notes.is_empty());
    assert!(read_owned(&owned_path(&binding)).is_empty());
    expected.remove(&replacement);
    expected.remove(&delegated);
    expected.insert(fresh);
    assert_eq!(list(), expected);
}

#[test]
#[ignore = "requires DIAL_TEST_ENGINE pointing to a built Engine"]
fn deleting_a_companion_retires_its_tab_and_cleans_only_its_storage() {
    let program = PathBuf::from(std::env::var_os("DIAL_TEST_ENGINE").unwrap());
    let fixture = tempfile::tempdir().unwrap();
    let project = fixture.path().join("project");
    let home = fixture.path().join("dial-home");
    fs::create_dir(&project).unwrap();
    fs::create_dir(&home).unwrap();
    fs::write(home.join("config.toml"), "model = ''\nintegrations = []\n").unwrap();
    let mut shared = test_shared(Source::Engine {
        program: program.clone(),
        origin: launcher::EngineOrigin::Flag,
        args: vec![],
    });
    shared.home = Some(fixture.path().to_str().unwrap().to_owned());
    shared.dial_home = Some(home);
    *shared.selected.lock().unwrap() = Some(SelectedEngine {
        program,
        browser_warning: None,
    });
    let (wake, events) = mpsc::channel();
    *shared.wake.lock().unwrap() = wake;
    shared.open(&project).unwrap();
    let root = shared.root().unwrap();
    let root = root.to_str().unwrap();
    let wait_for_session = || {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let (session, closed) = {
                let mut inner = shared.lock();
                let (_, closed, _, _) =
                    shared.drain_sessions(&mut inner, None, None, None, &|_| {});
                let active = inner.sessions.tabs().active();
                let session = (!active.protects_work())
                    .then(|| active.session().map(str::to_owned))
                    .flatten();
                (session, closed)
            };
            drop(closed);
            if let Some(session) = session {
                return session;
            }
            events
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap();
        }
    };
    let ordinary = wait_for_session();
    route(&shared, root, Request::Open).unwrap();
    let original = wait_for_session();
    assert_ne!(ordinary, original);
    let (binding, deletion) = {
        let mut inner = shared.lock();
        let Inner {
            sessions,
            collab_chats,
            ..
        } = &mut *inner;
        let tabs = sessions.tabs_mut();
        let chats = collab_chats.get_mut(root).unwrap();
        let binding = chats.binding.clone().unwrap();
        assert_eq!(
            read_binding(&binding).unwrap().as_deref(),
            Some(original.as_str())
        );
        chats.own(&original);
        assert!(owned_path(&binding).is_file());
        let mut mind = Mind::open(&binding.with_extension("mind.sqlite")).unwrap();
        mind.add_note("project", "delete this", 1).unwrap();
        chats.mind = Some(mind);
        chats.wake_handoff = Some(1);
        assert!(prepare_chat_delete(&shared, root, tabs, chats).is_err());
        chats.wake_handoff = None;
        let plan = prepare_chat_delete(&shared, root, tabs, chats).unwrap();
        assert!(
            chats
                .change(
                    home_of(&shared),
                    root,
                    "1",
                    chats::Action::Delete,
                    Some("1"),
                    Some("Companion chat")
                )
                .unwrap()
        );
        assert_ne!(chats.selected_id(), "1");
        drop(chats.take_removed("1").unwrap());
        // Exercise the retirement fallback used when the replacement cannot open.
        let deletion = plan.retire(tabs);
        assert_eq!(deletion.1.len(), 1);
        assert!(!tabs.iter().any(|tab| tab.owns(&original)));
        (binding, deletion)
    };
    let (deleted, failure) = cleanup_deleted_chat(deletion);
    assert_eq!(failure, None);
    assert_eq!(deleted, std::slice::from_ref(&original));
    finish_reset(&shared, root, "1", &deleted, None).unwrap();
    for path in [
        binding.clone(),
        owned_path(&binding),
        binding.with_extension("mind.sqlite"),
    ] {
        assert!(!path.exists());
    }
    route(&shared, root, Request::Open).unwrap();
    let replacement = wait_for_session();
    assert_ne!(replacement, original);
    let inner = shared.lock();
    let engine = inner.sessions.tabs().active().engine.as_ref().unwrap();
    let listed = engine
        .rpc("list_sessions", serde_json::json!({"include_empty": true}))
        .unwrap()
        .recv_timeout(Duration::from_secs(20))
        .unwrap()
        .unwrap();
    let list = listed["sessions"].as_array().unwrap();
    let contains = |id: &str| list.iter().any(|item| item["session_id"] == id);
    assert!(contains(&ordinary));
    assert!(contains(&replacement));
    assert!(!contains(&original));
}
