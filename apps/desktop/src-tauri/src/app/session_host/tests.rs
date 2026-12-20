use super::*;
use crate::engine::{Command, Update};
use crate::tabs::Route;
use dial_client::{Event, Message, Ready};
use serde_json::json;

fn tab(session: &str) -> Tab {
    let mut tab = Tab::new(Model::starting(), None);
    tab.apply(Update::Connected(Box::new(Ready {
        session_id: session.into(),
        model: "test".into(),
        engine_version: None,
        supported_protocol_versions: vec![1],
        methods: vec![],
        capabilities: vec![],
        raw: json!({"event":"ready", "session_id":session}),
    })));
    tab
}

fn select(host: &mut SessionHost, root: &str, start: impl FnOnce() -> Tab) -> bool {
    host.select(Workspace::new(root, None), start).unwrap()
}

#[test]
fn selection_restores_the_tab_and_rejects_other_destinations_even_with_the_same_session_id() {
    let mut host = SessionHost::default();
    assert!(select(&mut host, "/a", || tab("other")));
    host.tabs_mut().open(tab("same"));
    let a = host.tabs().active().id;
    assert!(!select(&mut host, "/a", || panic!(
        "must not create a worker"
    )));
    assert!(select(&mut host, "/b", || tab("same")));
    let b = host.tabs().active().id;
    assert_ne!(a, b);
    assert_eq!(
        host.check_scope("/a", Some(a), Some("same")),
        Err(SCOPE_CHANGED.into())
    );
    assert_eq!(
        host.check_scope("/b", Some(a), Some("same")),
        Err(SCOPE_CHANGED.into())
    );
    assert_eq!(
        host.check_scope("/b", Some(b), Some("other")),
        Err(SCOPE_CHANGED.into())
    );
    assert!(host.check_scope("/b", Some(b), Some("same")).is_ok());
    assert!(select(&mut host, "/a", || panic!(
        "must reuse the parked project"
    )));
    assert_eq!(host.tabs().active_index(), 1);
    assert_eq!(host.tabs().active().id, a);
    host.tabs_mut().active_mut().opening = Some(("other".into(), None));
    assert_eq!(
        host.check_scope("/a", Some(a), Some("same")),
        Err(SCOPE_CHANGED.into())
    );
}

#[test]
fn replay_settings_refresh_includes_parked_workers_at_the_saved_scope() {
    use crate::engine::SettingScope::{Global, Project};

    let mut host = SessionHost::default();
    select(&mut host, "/a", || tab("original"));
    host.tabs_mut().add_background(tab("background"));
    select(&mut host, "/b", || tab("selected"));

    let sessions = |root, scope| {
        let mut sessions: Vec<_> = host
            .tabs_for_settings_write(root, scope)
            .filter_map(Tab::session)
            .collect();
        sessions.sort_unstable();
        sessions
    };
    assert_eq!(sessions("/a", Project), ["background", "original"]);
    assert_eq!(
        sessions("/a", Global),
        ["background", "original", "selected"]
    );
}

#[test]
fn parked_settings_apply_keeps_its_owner_and_blocks_restart_and_removal_until_settled() {
    use RestartDecision::*;
    let mut host = SessionHost::default();
    select(&mut host, "/a", || tab("foreground"));
    let worker = tab("settings");
    let id = worker.id;
    host.tabs_mut().add_background(worker);
    select(&mut host, "/b", || tab("visible"));
    let visible = host.tabs().active().id;

    // Reduce a confirmed write the way the pump does, without a Tauri window or a provider.
    let (root, tabs) = host.parked_mut().next().unwrap();
    assert_eq!(root, "/a");
    assert_eq!(
        tabs.get_mut(1)
            .unwrap()
            .apply(Update::SettingsWritten { changed: true }),
        vec![Command::GetSettings, Command::ApplySettings]
    );
    assert!(tabs.close_idle().is_empty());
    assert_eq!(tabs.route_resume("settings"), Route::Switch(1));
    assert_eq!(host.tabs().active().id, visible);
    assert!(!host.tabs().active().model.applying_saved_settings());
    assert_eq!(host.active_session_count(), 1);
    assert_eq!(host.reserve_restart(vec![2], &[2]), Ok(Busy));
    assert!(host.check_model_removal("anything").is_err());

    let tabs = host.project_mut("/a").unwrap();
    tabs.get_mut(1).unwrap().apply(Update::RequestFailed {
        command: Command::ApplySettings,
        error: "not applied".into(),
    });
    assert_eq!(
        tabs.close_idle()
            .into_iter()
            .map(|t| t.id)
            .collect::<Vec<_>>(),
        [id]
    );
    tabs.active_mut().model.current_model = Some(crate::model::CurrentModel {
        model_id: "parked-model".into(),
        ..Default::default()
    });
    assert!(host.check_model_removal("parked-model").is_err());
    assert!(host.check_model_removal("unused").is_ok());
    assert_eq!(host.active_session_count(), 0);

    assert_eq!(
        host.reserve_restart(vec![1], &[]),
        Ok(ConfirmTerminals { ids: vec![1] })
    );
    assert_eq!(
        host.reserve_restart(vec![2], &[1]),
        Ok(ConfirmTerminals { ids: vec![2] })
    );
    assert!(!host.voice_busy());
    host.tabs_mut().active_mut().model.voice.start(None);
    assert!(host.voice_busy());
    assert_eq!(host.reserve_restart(vec![2], &[2]), Ok(Busy));
    select(&mut host, "/a", || panic!("must reuse the parked project"));
    assert!(host.voice_busy());
    select(&mut host, "/b", || panic!("must reuse the parked project"));
    host.tabs_mut().active_mut().model.voice.stop();
    assert!(host.voice_busy());
    assert_eq!(host.reserve_restart(vec![2], &[2]), Ok(Busy));
    host.tabs_mut().active_mut().model.voice.stopped();
    assert!(!host.voice_busy());
    assert_eq!(host.reserve_restart(vec![2], &[2]), Ok(Reserved));
    assert!(host.allow_work().is_err());
    assert!(
        host.select(Workspace::new("/a", None), || panic!("must not launch"))
            .is_err()
    );
    assert_eq!(host.root(), Some("/b"));
    host.release_restart();
    assert!(host.allow_work().is_ok());
}

#[test]
fn shutdown_collects_every_worker_in_selected_and_parked_projects() {
    let mut host = SessionHost::default();
    select(&mut host, "/a", || tab("a"));
    host.tabs_mut().add_background(tab("background"));
    select(&mut host, "/b", || tab("b"));
    let mut ids: Vec<_> = host
        .take_workers()
        .into_iter()
        .map(|t| t.session().unwrap().to_owned())
        .collect();
    ids.sort();
    assert_eq!(ids, ["a", "b", "background"]);
    assert!(host.root().is_none());
    assert!(host.project_mut("/a").is_none());
}

#[test]
fn parked_replacement_completes_its_scoped_reconnect_on_the_original_session() {
    let mut host = SessionHost::default();
    select(&mut host, "/a", || tab("startup"));
    let worker = host.tabs_mut().active_mut();
    let reply = worker.confirm_reconnect();
    let event = Event {
        kind: "active_session".into(),
        body: json!({"request_id":1, "session_id":"wanted"}),
    };
    let id = event.request_id().unwrap();
    worker.opening = Some(("wanted".into(), Some(id)));
    select(&mut host, "/b", || tab("wanted"));
    assert_eq!(reply.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty));
    let worker = host.project_mut("/a").unwrap().active_mut();
    worker.apply(Update::Message(Message::Event(event)));
    worker.apply(Update::Message(Message::Response {
        id,
        method: "resume".into(),
        result: Ok(json!({"session_id":"wanted"})),
    }));
    assert_eq!(reply.try_recv(), Ok(Ok(())));
    assert_eq!(host.root(), Some("/b"));
}
