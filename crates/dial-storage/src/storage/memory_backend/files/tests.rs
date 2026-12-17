use super::*;

#[cfg(unix)]
#[test]
fn recursive_cleanup_snapshots_names_and_does_not_follow_symlinks() {
    let project = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("keep"), b"outside").unwrap();
    let layout = Layout::with_user_dir(project.path(), home.path().join("dial")).unwrap();
    let directory = PrivateDirectory::open(&layout, "cleanup").unwrap();
    let nested = directory.child("nested").unwrap();
    for n in 0..256 {
        nested.write(&format!("item-{n}"), b"private").unwrap();
    }
    nested
        .child("deeper")
        .unwrap()
        .write("item", b"private")
        .unwrap();
    std::os::unix::fs::symlink(outside.path(), nested.path.join("outside")).unwrap();
    drop(nested);
    directory.remove_tree("nested").unwrap();
    assert!(!directory.path.join("nested").exists());
    assert_eq!(
        std::fs::read(outside.path().join("keep")).unwrap(),
        b"outside"
    );
}

#[cfg(unix)]
#[test]
fn child_directory_operations_refuse_links_and_stay_bound_to_the_open_parent() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let project = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let layout = Layout::with_user_dir(project.path(), home.path().join("dial")).unwrap();
    let directory = PrivateDirectory::open(&layout, "directories").unwrap();
    symlink(outside.path(), directory.path.join("linked")).unwrap();
    std::fs::write(directory.path.join("regular"), b"not a directory").unwrap();
    for name in ["linked", "regular", "..", "../escape", "", "two/names"] {
        assert!(directory.child(name).is_err(), "create child {name:?}");
        assert!(
            directory.existing_child(name).is_err(),
            "open child {name:?}"
        );
    }
    assert!(!outside.path().join("escape").exists());

    let moved = directory.path.with_file_name("moved");
    std::fs::rename(&directory.path, &moved).unwrap();
    symlink(outside.path(), &directory.path).unwrap();
    directory.child("bound").unwrap();
    assert!(directory.existing_child("bound").is_ok());
    assert!(moved.join("bound").is_dir());
    assert_eq!(
        std::fs::metadata(moved.join("bound"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700,
        "new child remains owner-only"
    );
    assert!(!outside.path().join("bound").exists());
}

#[cfg(windows)]
#[test]
fn windows_private_files_keep_owner_only_acl_and_handle_relative_replacement() {
    let project = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let layout = Layout::with_user_dir(project.path(), home.path().join("dial")).unwrap();
    let directory = PrivateDirectory::open(&layout, "test").unwrap();

    directory.write("state", b"before").unwrap();
    directory.write("state", b"after").unwrap();
    assert_eq!(directory.read_head("state", 32).unwrap().0, b"after");
    assert!(platform_fs::is_owner_only(&directory.handle).unwrap());
    assert!(
        platform_fs::is_owner_only(&File::open(directory.path.join("state")).unwrap()).unwrap()
    );

    let nested = directory.child("nested").unwrap();
    nested.write("item", b"private").unwrap();
    directory.remove_tree("nested").unwrap();
    assert!(!directory.path.join("nested").exists());
}

#[test]
fn database_modes_preserve_durability_and_read_only_access() {
    let project = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let layout = Layout::with_user_dir(project.path(), home.path().join("dial")).unwrap();
    assert!(
        PrivateDirectory::existing(&layout, "test")
            .unwrap()
            .is_none()
    );
    let directory = PrivateDirectory::open(&layout, "test").unwrap();
    for (name, journal, synchronous) in [("default.db", "delete", 2), ("wal.db", "wal", 1)] {
        assert!(directory.database_readonly(name).unwrap().is_none());
        assert!(!directory.path().join(name).exists());
        let writer = if journal == "wal" {
            directory.database_wal(name).unwrap()
        } else {
            directory.database(name).unwrap()
        };
        let mode: String = writer
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .unwrap();
        assert_eq!(mode, journal);
        for (pragma, expected) in [
            ("synchronous", synchronous),
            ("busy_timeout", 10000),
            ("foreign_keys", 1),
        ] {
            let value: i32 = writer
                .pragma_query_value(None, pragma, |row| row.get(0))
                .unwrap();
            assert_eq!(value, expected, "{journal} {pragma}");
        }
        let reader = directory.database_readonly(name).unwrap().unwrap();
        assert!(reader.is_readonly(rusqlite::MAIN_DB).unwrap());
        let timeout: i32 = reader
            .query_row("PRAGMA busy_timeout", [], |row| row.get(0))
            .unwrap();
        assert_eq!(timeout, 100);
    }
}
