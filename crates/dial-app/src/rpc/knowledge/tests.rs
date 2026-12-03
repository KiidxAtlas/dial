use super::*;

#[test]
fn knowledge_report_reads_only_existing_project_statistics() {
    let project = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let layout = Layout::with_user_dir(project.path(), home.path().to_path_buf()).unwrap();
    let config = Config::default();
    let stats = json!({"action":"stats"});
    assert!(report(&layout, &config, &stats).is_err());
    assert!(!crate::stats::db_path(&layout.user_dir).exists());
    for action in ["experience", "understanding"] {
        assert!(report(&layout, &config, &json!({"action":action})).is_err());
    }
    assert!(!layout.state_dir.exists());

    let mut db = crate::stats::Db::open_default(&layout.user_dir).unwrap();
    let owned_key = layout.state_dir.file_name().unwrap().to_str().unwrap();
    for (project, input) in [(owned_key, 7), ("another-private-project", 9000)] {
        db.record_request(&crate::stats::RequestRecord {
            project: project.into(),
            model: "private-model-label".into(),
            input,
            reported: true,
            ..Default::default()
        })
        .unwrap();
    }
    drop(db);
    let result = report(&layout, &config, &stats).unwrap();
    let text = result["text"].as_str().unwrap();
    assert!(text.contains("Requests: 1"), "{text}");
    assert!(text.contains("Input: 7 ·"), "{text}");
    assert!(!text.contains("private-model-label"));
    assert!(!text.contains("another-private-project"));
}

#[test]
fn knowledge_rejects_scope_overrides_and_mutating_actions() {
    let project = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let layout = Layout::with_user_dir(project.path(), home.path().to_path_buf()).unwrap();
    let mut config = Config::default();
    config.codebase.enabled = true;
    config.codebase.history = true;
    for params in [
        json!({"action":"stats","port":0}),
        json!({"action":"stats","range":"--port 0"}),
        json!({"action":"stats","project":"another"}),
        json!({"action":"history","args":"clear"}),
        json!({"action":"understanding","query":"build"}),
        json!({"action":"understanding","query":"clear"}),
    ] {
        assert!(report(&layout, &config, &params).is_err(), "{params}");
    }
    for view in [
        json!({"action":"trace","port":0}),
        json!({"action":"memory","scope":"global"}),
        json!({"action":"correct","reference":"artifact://example"}),
        json!({"action":"compare","references":[]}),
    ] {
        assert!(
            request::<SessionRead>(&json!({"session_id":"active","view":view})).is_err(),
            "{view}"
        );
    }
    assert!(!layout.state_dir.exists());
}
