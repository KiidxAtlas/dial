use super::*;

fn messages(text: &str) -> Vec<Value> {
    vec![
        json!({"role": "user", "content": text}),
        json!({"role": "assistant", "content": format!("re: {text}")}),
    ]
}

#[test]
fn a_kept_copy_shows_at_once_and_the_engine_copy_replaces_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut previews = Previews::new(Some(dir.path().to_owned()));
    assert!(!previews.begin("/p", "s1"));
    assert!(
        previews.shown("/p", Some("s1")).is_none(),
        "nothing kept yet"
    );

    previews.update("/p", "s1", &messages("old"));
    previews.finish();
    let mut later = Previews::new(Some(dir.path().to_owned()));
    assert!(later.begin("/p", "s1"));
    assert_eq!(
        later
            .shown("/p", Some("s1"))
            .unwrap()
            .model
            .conversation
            .entries()
            .len(),
        2
    );

    later.update("/p", "s1", &[messages("new"), messages("more")].concat());
    assert_eq!(
        later
            .shown("/p", Some("s1"))
            .unwrap()
            .model
            .conversation
            .entries()
            .len(),
        4
    );
    // Another session being opened, or another project, clears the preview.
    assert!(later.shown("/p", Some("s2")).is_none());
    assert!(later.shown("/p", Some("s1")).is_none());
    later.finish();
}

#[test]
fn a_large_conversation_reopens_with_only_its_recent_rows() {
    let dir = tempfile::tempdir().unwrap();
    let mut previews = Previews::new(Some(dir.path().to_owned()));
    let mut history = vec![json!({"role": "user", "content": "x".repeat(4 * 1024 * 1024)})];
    history.extend((0..200).map(|i| json!({"role": "user", "content": format!("older {i}")})));
    history.extend(messages("most recent"));
    previews.update("/p", "s1", &history);
    previews.finish();

    let mut later = Previews::new(Some(dir.path().to_owned()));
    assert!(
        later.begin("/p", "s1"),
        "large chats should still have a disk preview"
    );
    let bytes = fs::read(later.file("/p", "s1").unwrap()).unwrap();
    assert!(bytes.len() < 128 * 1024);
    let saved: Value = serde_json::from_slice(&bytes).unwrap();
    let saved = saved["messages"].as_array().unwrap();
    assert!(saved.len() < history.len());
    assert_eq!(saved.last(), history.last());
}

#[test]
fn copies_stay_within_their_project_and_go_with_permanent_deletion() {
    let dir = tempfile::tempdir().unwrap();
    let mut previews = Previews::new(Some(dir.path().to_owned()));
    previews.update("/a", "s1", &messages("a"));
    previews.begin("/b", "s1");
    assert!(previews.shown("/b", Some("s1")).is_none());
    previews.begin("/a", "s1");
    assert!(previews.shown("/a", Some("s1")).is_some());
    previews.forget("/a", &["s1".into()]);
    assert!(previews.shown("/a", Some("s1")).is_none());
    previews.begin("/a", "s1");
    assert!(previews.shown("/a", Some("s1")).is_none());
    // Ids that could name another path are never used as file names.
    previews.update("/a", "../x", &messages("x"));
    assert!(previews.file("/a", "../x").is_none());
    let deleted = previews.file("/a", "s1").unwrap();
    previews.finish();
    assert!(!deleted.exists());
}

#[test]
fn compacted_previews_are_neither_saved_nor_loaded() {
    let dir = tempfile::tempdir().unwrap();
    let mut previews = Previews::new(Some(dir.path().to_owned()));
    let compacted = vec![
        json!({"role": "user", "dial_compaction_summary": true, "content": "summary"}),
        json!({"role": "user", "content": "recent"}),
    ];
    previews.update("/p", "s1", &compacted);
    previews.begin("/p", "s1");
    assert!(
        previews.shown("/p", Some("s1")).is_none(),
        "truncated history must not be cached"
    );

    // Even a stale truncated file already on disk is ignored.
    let file = previews.file("/p", "s1").unwrap();
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(
        &file,
        serde_json::to_vec(&json!({"root": "/p", "session_id": "s1", "messages": compacted}))
            .unwrap(),
    )
    .unwrap();
    previews.begin("/p", "s1");
    assert!(
        previews.shown("/p", Some("s1")).is_none(),
        "stale compacted disk preview must be ignored"
    );
}

// Hold back the disk worker deterministically, like a drive that hasn't caught up.
fn offline_previews(dir: &Path) -> Previews {
    Previews {
        disk: Some(DiskWriter {
            dir: dir.join("session-previews"),
            worker: Arc::new(Worker::default()),
            handle: None,
        }),
        ..Previews::default()
    }
}

fn run_pending(previews: &Previews) {
    let disk = previews.disk.as_ref().unwrap();
    disk.close();
    disk.worker.run();
}

#[test]
fn pending_writes_are_coalesced_and_cannot_resurrect_a_deleted_preview() {
    let dir = tempfile::tempdir().unwrap();
    let mut first = Previews::new(Some(dir.path().to_owned()));
    first.update("/p", "deleted", &messages("old on disk"));
    first.finish();

    let mut previews = offline_previews(dir.path());
    let deleted = previews.file("/p", "deleted").unwrap();
    previews.update("/p", "deleted", &messages("pending write"));
    previews.forget("/p", &["deleted".into()]);
    assert!(
        deleted.exists(),
        "forget must not do filesystem work itself"
    );
    assert!(
        !previews.begin("/p", "deleted"),
        "the old disk copy must be hidden"
    );

    // Repeated writes must not crowd unrelated writes out of the bounded queue.
    previews.update("/p", "other", &messages("keep"));
    for i in 0..MAX_PENDING + 1 {
        previews.update("/p", "updated", &messages(&i.to_string()));
    }
    let updated = previews.file("/p", "updated").unwrap();
    assert!(
        !updated.exists(),
        "update must not do filesystem work itself"
    );
    run_pending(&previews);
    assert!(
        !deleted.exists(),
        "the worker must not restore the deleted copy"
    );

    let mut later = Previews::new(Some(dir.path().to_owned()));
    assert!(later.begin("/p", "other"));
    assert_eq!(
        later.load("/p", "updated"),
        Some(messages(&MAX_PENDING.to_string()))
    );
    later.finish();
}

#[test]
fn delete_overflow_resets_only_the_project_unless_many_projects_are_queued() {
    for same_project in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let mut first = Previews::new(Some(dir.path().to_owned()));
        first.update("/p0", "s0", &messages("deleted"));
        first.update("/unrelated", "kept", &messages("unrelated"));
        first.finish();

        let mut previews = offline_previews(dir.path());
        let deleted = previews.file("/p0", "s0").unwrap();
        let kept = previews.file("/unrelated", "kept").unwrap();
        assert!(deleted.exists() && kept.exists());
        for i in 0..=MAX_PENDING {
            let root = if same_project {
                "/p0".into()
            } else {
                format!("/p{i}")
            };
            previews.forget(&root, &[format!("s{i}")]);
        }
        assert!(!previews.begin("/p0", "s0"));
        assert_eq!(previews.begin("/unrelated", "kept"), same_project);
        previews.update("/p0", "new", &messages("written after delete"));
        run_pending(&previews);
        assert!(!deleted.exists());
        assert_eq!(kept.exists(), same_project);
        assert!(previews.file("/p0", "new").unwrap().exists());
    }
}

#[test]
fn typed_prompts_are_newest_first_and_leave_out_received_mail() {
    let messages = vec![
        json!({"role": "user", "content": "first"}),
        json!({"role": "assistant", "content": "answer"}),
        json!({"role": "user", "content": "worker report", "dial_worker_result": "Scout"}),
        json!({"role": "user", "content": "draft", "dial_turn_draft": {"original": "as typed"}}),
        json!({"role": "user", "content": "  "}),
    ];
    assert_eq!(typed_prompts(Some(&messages)), ["as typed", "first"]);
    assert!(typed_prompts(None).is_empty());
}
