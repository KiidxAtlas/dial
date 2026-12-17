use super::*;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct CounterDoc {
    count: u32,
}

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
fn update_json_document_is_safe_under_concurrent_writers() {
    let dir = tempfile::tempdir().expect("tempdir");
    // Windows creates owner-only files only inside an already protected directory.
    let store = dir.path().join("store");
    crate::platform::atomic::private_dir(&store).expect("private store");
    let path = Arc::new(store.join("prefs.json"));
    let mut handles = Vec::new();
    for _ in 0..8 {
        let path = Arc::clone(&path);
        handles.push(std::thread::spawn(move || {
            for _ in 0..5 {
                update_json_document::<CounterDoc, _>(&path, |doc| {
                    doc.count += 1;
                    Ok(())
                })
                .expect("update_json_document");
            }
        }));
    }
    for handle in handles {
        handle.join().expect("writer thread");
    }
    let bytes = fs::read(&*path).expect("read final doc");
    let final_doc: CounterDoc = serde_json::from_slice(&bytes).expect("parse final doc");
    assert_eq!(final_doc.count, 40);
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
