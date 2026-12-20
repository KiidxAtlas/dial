use super::*;
use tempfile::TempDir;

#[test]
fn repack_drops_abandoned_branches_and_superseded_compacted_entries() {
    let dir = TempDir::new().unwrap();
    let layout = Layout::with_user_dir(dir.path(), dir.path().join("user")).unwrap();
    let mut session = Session::create(
        &layout,
        SessionMeta {
            model: "test-model".into(),
        },
    )
    .unwrap();
    let path = session.path().unwrap().to_path_buf();

    session.rename("my session").unwrap();
    for i in 0..8 {
        session
            .append(json!({"role":"user","content":format!("msg {i}")}))
            .unwrap();
        session
            .append(json!({"role":"assistant","content":format!("reply {i}")}))
            .unwrap();
    }
    // Create an abandoned branch by rewinding a few turns and appending.
    session.rewind(4).unwrap();
    session
        .append(json!({"role":"user","content":"new branch"}))
        .unwrap();
    session
        .append(json!({"role":"assistant","content":"new reply"}))
        .unwrap();
    // Compact away older entries on the active branch.
    session.compact("earlier summary".into(), 2).unwrap();

    let report = session.repack().unwrap();
    assert!(report.repacked);
    assert!(report.dropped_entries > 0);
    assert!(report.entries_after < report.entries_before);
    assert!(report.bytes_after < report.bytes_before);

    // A second repack immediately afterwards is a clean no-op.
    let second = session.repack().unwrap();
    assert!(!second.repacked);
    assert_eq!(second.dropped_entries, 0);

    // Reopening from disk preserves the title and active compacted view.
    drop(session);
    let reopened = Session::load(&path).unwrap();
    assert_eq!(reopened.title(), "my session");
    let messages = reopened.messages();
    assert!(
        messages.iter().any(|m| {
            m["content"]
                .as_str()
                .is_some_and(|s| s.contains("earlier summary"))
        }),
        "compaction summary must survive repack: {messages:?}"
    );
    assert!(
        messages
            .iter()
            .any(|m| m["content"].as_str() == Some("new reply")),
        "kept active branch reply must survive repack: {messages:?}"
    );
}
