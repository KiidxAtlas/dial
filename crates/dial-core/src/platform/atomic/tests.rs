use super::*;

#[test]
fn policies_replace_without_leaving_temporary_files() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("record");
    write_private(&path, b"old").unwrap();
    write_private(&path, b"new").unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"new");
    assert!(platform_fs::is_owner_only(&File::open(&path).unwrap()).unwrap());
    write_checkpoint(&path, b"restored", 0o644).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"restored");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn entry_writes_require_an_existing_parent_and_clean_up_on_failure() {
    let root = tempfile::tempdir().unwrap();
    for write in [write_synced_entry, write_volatile_entry] {
        let dir = root.path().join("missing");
        let error = write(&dir.join("record"), b"new").unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert!(!dir.exists());
        let occupied = root.path().join("occupied");
        fs::create_dir(&occupied).unwrap();
        assert!(write(&occupied, b"new").is_err());
        fs::remove_dir(occupied).unwrap();
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
    }
}

#[test]
fn owner_only_store_entry_replaces_and_cleans_up_after_failed_publication() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("store");
    private_dir(&dir).unwrap();
    let path = dir.join("entry");
    write_owner_only_entry(&path, b"old").unwrap();
    write_owner_only_entry(&path, b"new").unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"new");
    assert!(platform_fs::is_owner_only(&File::open(&path).unwrap()).unwrap());
    let occupied = dir.join("occupied");
    fs::create_dir(&occupied).unwrap();
    assert!(write_owner_only_entry(&occupied, b"cannot replace a directory").is_err());
    assert!(occupied.is_dir());
    assert_eq!(fs::read_dir(dir).unwrap().count(), 2);
}

/// Verifying an existing private file through a read-only handle must still be able to restrict
/// it: on Windows that handle has no WRITE_DAC (the bundled Node runtime check failed with
/// "Access is denied").
#[test]
fn check_file_restricts_a_file_opened_read_only() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("runtime");
    write_checkpoint(&path, b"bytes", 0o644).unwrap();
    let file =
        platform_fs::open_nofollow_nonblocking(fs::OpenOptions::new().read(true), &path).unwrap();
    check_file(&file).unwrap();
    drop(file);
    assert!(platform_fs::is_owner_only(&File::open(&path).unwrap()).unwrap());
}

#[test]
fn deferred_checkpoint_writes_are_published_before_their_flush() {
    let dir = tempfile::tempdir().unwrap();
    // Checkpoint blobs start at files/0: a one-unit name exercises Windows' native buffer minimum.
    let path = dir.path().join("0");
    write_checkpoint(&path, b"old", 0o600).unwrap();
    let pending = write_checkpoint_deferred(&path, b"new", 0o600).unwrap();
    // Readers (and a restarted process) already see the complete record; no staging file remains.
    assert_eq!(fs::read(&path).unwrap(), b"new");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    assert_eq!(pending.path(), path);
    pending.finish().unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"new");
    // Flushing needs write access on Windows (`FlushFileBuffers`); a read-only handle is refused.
    platform_fs::sync_file(&fs::OpenOptions::new().write(true).open(&path).unwrap()).unwrap();
}

#[test]
fn concurrent_private_writers_do_not_mistake_each_other_for_unsafe_links() {
    let dir = tempfile::tempdir().unwrap();
    platform_fs::set_owner_only(dir.path()).unwrap();
    let path = dir.path().join("state");
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                for _ in 0..300 {
                    if let Err(error) = write_private_volatile(&path, b"state") {
                        // Windows may briefly refuse to replace an open file.
                        assert!(
                            !error.to_string().contains("unsafe private storage target"),
                            "{error:#}"
                        );
                    }
                }
            });
        }
    });
    assert_eq!(std::fs::read(&path).unwrap(), b"state");
}

#[cfg(unix)]
#[test]
fn workspace_preserves_symlinks_but_private_storage_rejects_links() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("target");
    let link = dir.path().join("link");
    fs::write(&target, "old").unwrap();
    std::os::unix::fs::symlink(&target, &link).unwrap();
    assert!(write_private(&link, b"forbidden").is_err());
    write_replacing(&link, b"new").unwrap();
    assert!(
        fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(fs::read(&target).unwrap(), b"new");
    let hard = dir.path().join("hard");
    fs::hard_link(&target, &hard).unwrap();
    assert!(write_private(&hard, b"forbidden").is_err());
    assert_eq!(fs::read(&target).unwrap(), b"new");
    write_synced_entry(&link, b"entry").unwrap();
    write_volatile_entry(&hard, b"volatile").unwrap();
    assert_eq!(fs::read(&link).unwrap(), b"entry");
    assert_eq!(fs::read(&hard).unwrap(), b"volatile");
    assert_eq!(fs::read(&target).unwrap(), b"new");
}

#[cfg(unix)]
#[test]
fn workspace_and_checkpoint_modes_remain_distinct_from_private_state() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("script");
    fs::write(&path, "old").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o751)).unwrap();
    write_replacing(&path, b"new").unwrap();
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o751
    );
    write_checkpoint(&path, b"restored", 0o640).unwrap();
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o640
    );
    write_private(&path, b"private").unwrap();
    assert!(platform_fs::is_owner_only(&File::open(&path).unwrap()).unwrap());
}

#[cfg(windows)]
#[test]
fn workspace_replacement_keeps_a_protected_dacl() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("record");
    fs::write(&path, "old").unwrap();
    platform_fs::set_owner_only(&path).unwrap();
    let acl = || platform_fs::FileDacl::read(&File::open(&path).unwrap()).unwrap();
    let before = acl();
    write_replacing(&path, b"new").unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"new");
    assert_eq!(acl(), before);
}

#[cfg(unix)]
#[test]
fn workspace_publication_does_not_require_directory_read_permission() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("file");
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o300)).unwrap();
    let result = write_replacing(&path, b"published");
    // Restore before asserting so the fixture remains removable even on failure.
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    result.unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"published");
}

#[cfg(unix)]
#[test]
fn private_parent_symlinks_and_failed_publication_leave_targets_intact() {
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("real");
    fs::create_dir(&real).unwrap();
    let alias = dir.path().join("alias");
    std::os::unix::fs::symlink(&real, &alias).unwrap();
    assert!(write_private(&alias.join("record"), b"forbidden").is_err());
    assert!(!real.join("record").exists());
    assert!(write_replacing(&real, b"not a directory").is_err());
    assert!(real.is_dir());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn protected_publication_refuses_links_and_loose_modes_without_repair() {
    use std::os::unix::fs::PermissionsExt;

    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("home");
    let home = prepare_protected_dir(&dir).unwrap();
    let name = Path::new("credential");
    let path = dir.join(name);
    let publish = |bytes: &[u8]| write_protected_private_volatile_at(&home, name, bytes);
    publish(b"original").unwrap();

    let alias = root.path().join("alias");
    fs::hard_link(&path, &alias).unwrap();
    assert!(publish(b"replacement").is_err());
    assert_eq!(fs::read(&path).unwrap(), b"original");
    fs::remove_file(alias).unwrap();

    for (target, loose, private) in [(&path, 0o640, 0o600), (&dir, 0o750, 0o700)] {
        fs::set_permissions(target, fs::Permissions::from_mode(loose)).unwrap();
        assert!(publish(b"replacement").is_err(), "{}", target.display());
        assert_eq!(
            fs::metadata(target).unwrap().permissions().mode() & 0o777,
            loose
        );
        assert_eq!(fs::read(&path).unwrap(), b"original");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::set_permissions(target, fs::Permissions::from_mode(private)).unwrap();
    }
    publish(b"replacement").unwrap();
    assert_eq!(fs::read(path).unwrap(), b"replacement");
}

#[cfg(target_os = "macos")]
#[test]
fn protected_credential_publication_refuses_extended_acls_without_replacing_bytes() {
    let parent = tempfile::tempdir_in("/tmp").unwrap();
    let dir = parent.path().join("home");
    let home = prepare_protected_dir(&dir).unwrap();
    let name = Path::new("credential");
    let path = dir.join(name);
    write_protected_private_volatile_at(&home, name, b"first").unwrap();
    write_protected_private_volatile_at(&home, name, b"second").unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"second");
    for (target, acl) in [
        (path.as_path(), "everyone allow read"),
        (dir.as_path(), "everyone allow list,search"),
    ] {
        let before = platform_fs::mode(&fs::metadata(target).unwrap());
        let output = std::process::Command::new("/bin/chmod")
            .args(["+a", acl])
            .arg(target)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(platform_fs::mode(&fs::metadata(target).unwrap()), before);
        assert!(write_protected_private_volatile_at(&home, name, b"never published").is_err());
        assert_eq!(fs::read(&path).unwrap(), b"second");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        assert!(
            std::process::Command::new("/bin/chmod")
                .arg("-N")
                .arg(target)
                .status()
                .unwrap()
                .success()
        );
    }
}
