use super::*;
use crate::app::collab::{read_binding, write_binding};

#[test]
fn catalog_migrates_legacy_binding_and_persists_new_empty_chat_rename_and_selection() {
    let home = tempfile::tempdir().unwrap();
    let home = Some(home.path());
    let root = "/project";
    let path = binding_path(home.unwrap(), root);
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
    let other = binding_path(home.unwrap(), "/other");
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
    let home = tempfile::tempdir().unwrap();
    let home = Some(home.path());
    let root = "/project";
    let path = binding_path(home.unwrap(), root);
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
