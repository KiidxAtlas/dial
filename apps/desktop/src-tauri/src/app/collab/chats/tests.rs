use super::*;
use crate::app::collab::{read_binding, write_binding};

#[test]
fn catalog_migrates_legacy_binding_and_persists_new_empty_chat_rename_and_selection() {
    let dir = tempfile::tempdir().unwrap();
    let home = Some(dir.path());
    let root = "/project";
    let path = binding_path(dir.path(), root);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    write_binding(&path, "original-session").unwrap();
    let mut chats = Chats::load_at(home, root, Some(path.clone()));
    assert_eq!(chats.session.as_deref(), Some("original-session"));
    chats.tab = 42;
    chats.own("worker-a");

    assert!(
        chats
            .change(home, root, "1", Action::Create, None, None)
            .unwrap()
    );
    assert_eq!(chats.title(), "Companion chat 2");
    assert!(chats.session.is_none());
    assert_eq!(chats.tab, 0);
    assert!(
        !chats
            .change(
                home,
                root,
                "2",
                Action::Rename,
                Some("2"),
                Some("  Release   notes ")
            )
            .unwrap()
    );
    assert_eq!(chats.title(), "Release notes");
    assert!(
        chats
            .change(home, root, "1", Action::Select, Some("1"), None)
            .is_err()
    );
    assert!(
        chats
            .change(home, root, "2", Action::Select, Some("bad"), None)
            .is_err()
    );
    assert!(
        chats
            .change(home, root, "2", Action::Rename, Some("2"), Some(" "))
            .is_err()
    );

    let mut reopened = Chats::load_at(home, root, Some(path.clone()));
    assert_eq!(reopened.catalog(), chats.catalog());
    assert!(reopened.by_id_mut("1").unwrap().defer_notices);
    assert!(!reopened.defer_notices);
    assert!(reopened.session.is_none());
    assert_eq!(
        read_binding(&path).unwrap().as_deref(),
        Some("original-session")
    );
    let hidden: Vec<_> = reopened.iter().flat_map(Chat::hidden_sessions).collect();
    assert!(hidden.contains(&"original-session".into()));
    assert!(hidden.contains(&"worker-a".into()));

    assert!(
        chats
            .change(home, root, "2", Action::Select, Some("1"), None)
            .unwrap()
    );
    assert_eq!(chats.tab, 42, "the original live owner remains intact");
    assert!(!chats.defer_notices);
    assert!(chats.by_id_mut("2").unwrap().defer_notices);
    assert_eq!(chats.session.as_deref(), Some("original-session"));
    assert_eq!(Chats::load_at(home, root, Some(path)).selected_id(), "1");
    let other = binding_path(dir.path(), "/other");
    assert_eq!(
        Chats::load_at(home, "/other", Some(other))
            .catalog()
            .chats
            .len(),
        1
    );
}

#[test]
fn reserved_journals_belong_to_distinct_chats_and_stale_writers_cannot_clobber_catalog() {
    let dir = tempfile::tempdir().unwrap();
    let home = Some(dir.path());
    let root = "/project";
    let path = binding_path(dir.path(), root);
    let mut chats = Chats::load_at(home, root, Some(path.clone()));
    let mut stale = Chats::load_at(home, root, Some(path.clone()));
    chats.reserve(home, root).unwrap();
    let first_binding = chats.binding.clone().unwrap();
    chats
        .change(home, root, "1", Action::Create, None, None)
        .unwrap();
    chats.reserve(home, root).unwrap();
    let second_binding = chats.binding.clone().unwrap();
    assert_ne!(first_binding, second_binding);
    assert!(lock_binding(&first_binding).is_err());
    assert!(lock_binding(&second_binding).is_err());
    assert!(
        stale
            .change(home, root, "1", Action::Create, None, None)
            .is_err()
    );
    assert_eq!(Chats::load_at(home, root, Some(path)).selected_id(), "2");
}

#[test]
fn deleted_slots_never_reuse_bindings_and_leave_the_wake_catalog() {
    let dir = tempfile::tempdir().unwrap();
    let home = Some(dir.path());
    let root = "/project";
    // An explicit base under the temporary home: on Linux `app_dir` follows XDG_CONFIG_HOME,
    // which parallel tests (and the developer) share.
    let path = binding_path(dir.path(), root);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    write_binding(&path, "old-session").unwrap();
    let mut chats = Chats::load_at(home, root, Some(path.clone()));
    assert!(
        chats
            .change(
                home,
                root,
                "1",
                Action::Delete,
                Some("1"),
                Some("Companion chat")
            )
            .unwrap()
    );
    assert_eq!(
        chats.take_removed("1").unwrap().session.as_deref(),
        Some("old-session")
    );
    assert_eq!(chats.selected_id(), "2");
    assert!(chats.session.is_none());
    let mut reopened = Chats::load_at(home, root, Some(path.clone()));
    assert_eq!(reopened.catalog(), chats.catalog());
    reopened
        .change(home, root, "2", Action::Create, None, None)
        .unwrap();
    assert_eq!(reopened.selected_id(), "3");
    reopened
        .change(home, root, "3", Action::Rename, Some("2"), Some("Dave"))
        .unwrap();
    assert!(reopened.catalog().wake_destination("2", "Dave"));
    assert!(
        reopened
            .change(
                home,
                root,
                "3",
                Action::Delete,
                Some("2"),
                Some("Companion chat")
            )
            .is_err()
    );
    assert!(reopened.catalog().wake_destination("2", "Dave"));
    assert!(
        !reopened
            .change(home, root, "3", Action::Delete, Some("2"), Some("Dave"))
            .unwrap()
    );
    assert!(reopened.take_removed("2").is_some());
    assert!(!reopened.catalog().wake_destination("2", "Dave"));
    assert_eq!(
        Chats::load_at(home, root, Some(path.clone())).catalog(),
        reopened.catalog()
    );
}

#[test]
fn new_default_title_fills_the_first_gap_without_reusing_a_slot() {
    let dir = tempfile::tempdir().unwrap();
    let home = Some(dir.path());
    let root = "/project";
    let path = binding_path(dir.path(), root);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut chats = Chats::load_at(home, root, Some(path.clone()));
    for expected in ["1", "2", "3"] {
        chats
            .change(home, root, expected, Action::Create, None, None)
            .unwrap();
    }
    chats
        .change(
            home,
            root,
            "4",
            Action::Rename,
            Some("3"),
            Some("Trip plans"),
        )
        .unwrap();
    chats
        .change(
            home,
            root,
            "4",
            Action::Delete,
            Some("2"),
            Some("Companion chat 2"),
        )
        .unwrap();

    let mut chats = Chats::load_at(home, root, Some(path.clone()));
    let survivors = chats.catalog().chats.clone();
    for (expected, id, title) in [
        ("4", "5", "Companion chat 2"),
        ("5", "6", "Companion chat 3"),
    ] {
        chats
            .change(home, root, expected, Action::Create, None, None)
            .unwrap();
        assert_eq!(chats.selected_id(), id);
        assert_eq!(chats.title(), title);
    }
    assert_eq!(chats.catalog().chats[..survivors.len()], survivors);
    assert_eq!(
        Chats::load_at(home, root, Some(path.clone())).catalog(),
        chats.catalog()
    );
}
