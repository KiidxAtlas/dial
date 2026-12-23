use super::*;

#[test]
fn companion_lock_path_appends_lock_suffix() {
    assert_eq!(
        companion_lock_path(Path::new("/tmp/prefs.json")),
        PathBuf::from("/tmp/prefs.json.lock")
    );
    assert_eq!(
        companion_lock_path(Path::new("/tmp/state")),
        PathBuf::from("/tmp/state..lock")
    );
}

#[test]
fn locked_for_honors_pre_set_cancel_flag() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = dir.path().join("store");
    crate::platform::atomic::private_dir(&store).expect("private store");
    let lock_path = store.join("test.lock");
    let cancel = AtomicBool::new(true);
    let err = locked_for(&lock_path, Some(&cancel), Duration::from_secs(1))
        .expect_err("pre-set cancel should abort lock wait");
    assert!(err.to_string().contains("cancelled"));
}
