use super::*;

fn tab(tab_id: &str, session_id: Option<&str>) -> SessionTab {
    SessionTab {
        tab_id: tab_id.into(),
        workspace_root: "/repo".into(),
        session_id: session_id.map(str::to_owned),
        title: tab_id.into(),
        turn_running: false,
        unread: false,
        lease: LeaseRole::Writer,
    }
}

#[test]
fn session_mux_routes_existing_sessions_tracks_unread_and_closes_cleanly() {
    let mut mux = SessionMux::default();
    mux.open_tab(tab("t1", Some("s1")));
    mux.open_tab(tab("t2", Some("s2")));
    assert_eq!(mux.active_tab().unwrap().tab_id, "t2");
    assert_eq!(mux.tab_for_session("s1").unwrap().tab_id, "t1");

    mux.mark_activity("t1");
    assert!(mux.tabs()[0].unread);
    assert!(mux.activate("t1"));
    assert!(!mux.tabs()[0].unread);

    assert!(mux.close("t1"));
    assert_eq!(mux.active_tab().unwrap().tab_id, "t2");
}

#[test]
fn selection_survives_background_changes_and_invalid_indices() {
    let mut tabs = TabSet::default();
    assert_eq!(tabs.active_index(), None);
    tabs.push_active("first");
    tabs.push_active("second");
    tabs.push_background("third");
    assert_eq!(tabs.select(3), None);
    assert_eq!(tabs.remove(3), None);
    assert_eq!(tabs.active_tab(), Some(&"second"));
    assert_eq!(tabs.remove(0), Some("first"));
    assert_eq!(tabs.active_index(), Some(0));
    assert_eq!(tabs.active_tab(), Some(&"second"));
    assert_eq!(tabs.select(1).as_deref(), Some(&"third"));
    assert_eq!(tabs.remove(1), Some("third"));
    assert_eq!(tabs.active_tab(), Some(&"second"));
    assert_eq!(tabs.remove(0), Some("second"));
    assert_eq!(tabs.active_tab(), None);
}
