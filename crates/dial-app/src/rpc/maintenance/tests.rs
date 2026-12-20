use super::*;
use crate::storage::session::{Session, SessionMeta};

fn layout() -> (tempfile::TempDir, tempfile::TempDir, Layout) {
    let project = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let layout = Layout::with_user_dir(project.path(), home.path().to_owned()).unwrap();
    (project, home, layout)
}

fn code(error: anyhow::Error) -> ErrorCode {
    error
        .downcast_ref::<super::super::RequestError>()
        .unwrap()
        .code
}

#[test]
fn exact_move_requires_consent_and_an_idle_writer_and_preserves_history() {
    let (_project, _home, source) = layout();
    let destination = tempfile::tempdir().unwrap();
    let target = Layout::with_user_dir(destination.path(), source.user_dir.clone()).unwrap();
    let mut session = Session::create(
        &source,
        SessionMeta {
            model: "test".into(),
        },
    )
    .unwrap();
    session
        .append(json!({"role":"user","content":"Keep this transcript"}))
        .unwrap();
    session.rename("Move me").unwrap();
    let id = session.id().to_owned();
    let path = session.path().unwrap().to_owned();
    let mut params = json!({"session_id": id, "path": destination.path()});
    assert_eq!(
        code(move_saved_session(&source, &params).unwrap_err()),
        ErrorCode::InvalidParams
    );
    params["confirm"] = json!(true);
    assert!(move_saved_session(&source, &params).is_err());
    assert!(path.exists());
    assert!(Session::find_exact(&target, &id).unwrap().is_none());
    drop(session);
    let result = move_saved_session(&source, &params).unwrap();
    assert_eq!(
        result,
        json!({"moved": true, "path": target.project_root, "session_id": id})
    );
    assert!(!path.exists());
    let moved = Session::find_exact(&target, &id).unwrap().unwrap();
    assert_eq!(moved.title, "Move me");
    assert_eq!(
        Session::read(&moved.path).unwrap().messages()[0]["content"],
        "Keep this transcript"
    );
    assert_eq!(
        code(move_saved_session(&source, &params).unwrap_err()),
        ErrorCode::NotFound
    );
}

#[test]
fn schedules_require_consent_and_preserve_explicit_tool_access() {
    let (_project, _home, layout) = layout();
    for params in [
        json!({"prompt":"review","every":"1h"}),
        json!({"prompt":"review","every":"1h","approve_all":true}),
        json!({"prompt":"review","every":"1h","confirm":"yes"}),
        json!({"prompt":"review","every":"1h","confirm":true,"approval":"auto"}),
        json!({"prompt":"review","every":"1s","confirm":true}),
    ] {
        assert_eq!(
            code(schedule_add(&layout, &params).unwrap_err()),
            ErrorCode::InvalidParams,
            "{params}"
        );
        assert!(Store::new(&layout).unwrap().load().unwrap().is_empty());
    }
    for (id, extra, approval, allow) in [
        ("safe", json!({}), "readonly", vec![]),
        (
            "tools",
            json!({"allow":["read,grep", "read"]}),
            "readonly",
            vec!["read", "grep"],
        ),
        ("all", json!({"approve_all":true}), "auto", vec![]),
    ] {
        let mut params = json!({"id":id,"prompt":"review","every":"1h","confirm":true});
        params
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        assert_eq!(schedule_add(&layout, &params).unwrap()["id"], id);
        let entries = Store::new(&layout).unwrap().load().unwrap();
        let entry = entries.iter().find(|entry| entry.id == id).unwrap();
        assert_eq!(entry.approval, approval);
        assert_eq!(entry.allow, allow);
    }
    let listed = schedule_list(&layout, &json!({})).unwrap();
    assert_eq!(listed["schedules"].as_array().unwrap().len(), 3);
    assert!(listed["schedules"][0]["last_run"].is_null());
    assert_eq!(
        code(schedule_remove(&layout, &json!({"id":"safe"})).unwrap_err()),
        ErrorCode::InvalidParams
    );
    schedule_remove(&layout, &json!({"id":"safe","confirm":true})).unwrap();
    assert_eq!(
        code(schedule_remove(&layout, &json!({"id":"safe","confirm":true})).unwrap_err()),
        ErrorCode::NotFound
    );
    assert_eq!(schedule_status(&layout, &json!({})).unwrap()["entries"], 2);
}

#[test]
fn schedule_list_links_only_run_results_in_order() {
    let (_project, _home, layout) = layout();
    let params = json!({"id":"brief","prompt":"brief","at":["8am"],"confirm":true});
    schedule_add(&layout, &params).unwrap();
    let log = Store::new(&layout).unwrap().log_path("brief");
    std::fs::create_dir_all(log.parent().unwrap()).unwrap();
    let runs = concat!(
        "--- 100 exit 0 after 1.000s\n",
        "{\"type\":\"result\",\"session_id\":\"first\"}\n[stderr]\n",
        "{\"type\":\"result\",\"session_id\":\"unrelated\"}\n",
        "--- 110 exit 0 after 2.000s\n",
        "{\"type\":\"result\",\"session_id\":\"second\"}\n"
    );
    std::fs::write(&log, runs).unwrap();
    let list = || schedule_list(&layout, &json!({})).unwrap()["schedules"][0].clone();
    assert_eq!(list()["session_ids"], json!(["first", "second"]));
    assert_eq!(list()["last_session_id"], "second");
    std::fs::write(log, format!("{runs}--- 120 exit 1 after 0.100s\nfatal\n")).unwrap();
    assert!(list()["last_session_id"].is_null());
}

#[test]
fn clock_schedules_save_normalized_times_and_report_their_next_run() {
    let (_project, _home, layout) = layout();
    for params in [
        json!({"prompt":"brief","days":["weekdays"],"confirm":true}),
        json!({"prompt":"brief","at":["25:00"],"confirm":true}),
        json!({"prompt":"brief","at":["8am"],"days":["someday"],"confirm":true}),
        json!({"prompt":"brief","at":["8am"]}),
    ] {
        assert_eq!(
            code(schedule_add(&layout, &params).unwrap_err()),
            ErrorCode::InvalidParams,
            "{params}"
        );
    }
    let params =
        json!({"id":"brief","prompt":"brief","at":["8am"],"days":["mon-fri"],"confirm":true});
    schedule_add(&layout, &params).unwrap();
    let entry = &Store::new(&layout).unwrap().load().unwrap()[0];
    assert_eq!(entry.at, ["08:00"]);
    assert_eq!(entry.days, ["mon", "tue", "wed", "thu", "fri"]);
    let listed = schedule_list(&layout, &json!({})).unwrap();
    let next = listed["schedules"][0]["next_run"].as_u64().unwrap();
    let now = crate::schedule::now();
    assert!(next > now && next <= now + 4 * 86_400, "{next} vs {now}");
    // Edit, pause and resume replace the saved definition in place.
    let paused = json!({"id":"brief","prompt":"brief v2","at":["9:30"],"paused":true,"replace":true,"confirm":true});
    assert_eq!(schedule_add(&layout, &paused).unwrap()["paused"], true);
    let listed = schedule_list(&layout, &json!({})).unwrap();
    assert_eq!(listed["schedules"].as_array().unwrap().len(), 1);
    assert_eq!(listed["schedules"][0]["entry"]["prompt"], "brief v2");
    assert_eq!(listed["schedules"][0]["entry"]["at"], json!(["09:30"]));
    assert_eq!(listed["schedules"][0]["entry"]["paused"], true);
    assert!(listed["schedules"][0]["next_run"].is_null());
    let resumed =
        json!({"id":"brief","prompt":"brief v2","at":["9:30"],"replace":true,"confirm":true});
    schedule_add(&layout, &resumed).unwrap();
    let listed = schedule_list(&layout, &json!({})).unwrap();
    assert!(listed["schedules"][0]["entry"].get("paused").is_none());
    assert!(listed["schedules"][0]["next_run"].is_u64());
    let missing = json!({"id":"other","prompt":"x","at":["8am"],"replace":true,"confirm":true});
    assert_eq!(
        code(schedule_add(&layout, &missing).unwrap_err()),
        ErrorCode::NotFound
    );
    let anonymous = json!({"prompt":"x","at":["8am"],"replace":true,"confirm":true});
    assert_eq!(
        code(schedule_add(&layout, &anonymous).unwrap_err()),
        ErrorCode::InvalidParams
    );
}

#[test]
fn scheduler_status_tracks_the_real_lease_and_releases_its_probe() {
    let (_project, _home, layout) = layout();
    assert_eq!(
        schedule_status(&layout, &json!({})).unwrap()["running"],
        false
    );
    std::fs::create_dir_all(&layout.state_dir).unwrap();
    let lease = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(layout.state_dir.join("schedule.lock"))
        .unwrap();
    lease.try_lock().unwrap();
    assert_eq!(
        schedule_status(&layout, &json!({})).unwrap()["running"],
        true
    );
    drop(lease);
    assert_eq!(
        schedule_status(&layout, &json!({})).unwrap()["running"],
        false
    );
    let lease = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(layout.state_dir.join("schedule.lock"))
        .unwrap();
    lease.try_lock().unwrap();
}

#[test]
fn schedule_log_is_bounded_project_local_and_uses_the_exact_id() {
    let (_project, _home, source) = layout();
    let other = tempfile::tempdir().unwrap();
    let target = Layout::with_user_dir(other.path(), source.user_dir.clone()).unwrap();
    let id = json!({"id":"finished"});
    let log = Store::new(&source).unwrap().log_path("finished");
    std::fs::create_dir_all(log.parent().unwrap()).unwrap();
    let input = format!(
        "older run\n{}\nlatest\r\nunsafe\x1b\x07\n",
        "x".repeat(64 * 1024)
    );
    std::fs::write(&log, input).unwrap();
    // The retained log is available even when its definition has been removed.
    let result = schedule_log(&source, &id).unwrap();
    assert_eq!(result["id"], "finished");
    assert_eq!(result["found"], true);
    assert_eq!(result["truncated"], true);
    let text = result["text"].as_str().unwrap();
    assert!(text.len() <= 32 * 1024 && !text.contains("older run"));
    assert!(text.ends_with("\nlatest\nunsafe\n"));
    assert_eq!(schedule_log(&target, &id).unwrap()["found"], false);
    for bad in [
        json!({}),
        json!({"id":"../finished"}),
        json!({"id":"finished.log"}),
        json!({"id":"finished","path":source.project_root}),
    ] {
        assert_eq!(
            code(schedule_log(&source, &bad).unwrap_err()),
            ErrorCode::InvalidParams
        );
    }
    let outside = other.path().join("outside.log");
    std::fs::write(&outside, "private").unwrap();
    std::fs::remove_file(&log).unwrap();
    std::fs::hard_link(&outside, &log).unwrap();
    assert_eq!(
        code(schedule_log(&source, &id).unwrap_err()),
        ErrorCode::Failed
    );
    std::fs::remove_file(&log).unwrap();
    std::fs::create_dir(&log).unwrap();
    assert_eq!(
        code(schedule_log(&source, &id).unwrap_err()),
        ErrorCode::Failed
    );
}

#[cfg(unix)]
#[test]
fn schedule_log_never_follows_file_or_directory_symlinks() {
    use std::os::unix::fs::symlink;
    let (_project, _home, layout) = layout();
    let outside = tempfile::tempdir().unwrap();
    let data = outside.path().join("finished.log");
    std::fs::write(&data, "private").unwrap();
    let log = Store::new(&layout).unwrap().log_path("finished");
    let dir = log.parent().unwrap();
    std::fs::create_dir_all(dir).unwrap();
    symlink(&data, &log).unwrap();
    let params = json!({"id":"finished"});
    assert_eq!(
        code(schedule_log(&layout, &params).unwrap_err()),
        ErrorCode::Failed
    );
    std::fs::remove_dir_all(dir).unwrap();
    symlink(outside.path(), dir).unwrap();
    assert_eq!(
        code(schedule_log(&layout, &params).unwrap_err()),
        ErrorCode::Failed
    );
    std::fs::remove_file(dir).unwrap();
    std::fs::create_dir(dir).unwrap();
    std::fs::write(log, "private").unwrap();
    let projects = layout.user_dir.join("projects");
    let elsewhere = outside.path().join("projects");
    std::fs::rename(&projects, &elsewhere).unwrap();
    symlink(&elsewhere, &projects).unwrap();
    assert_eq!(
        code(schedule_log(&layout, &params).unwrap_err()),
        ErrorCode::Failed
    );
}

#[test]
fn archive_returns_owner_records_and_rejects_unsupported_filters() {
    let (_project, _home, layout) = layout();
    let mut session = Session::create(
        &layout,
        SessionMeta {
            model: "test".into(),
        },
    )
    .unwrap();
    session
        .append(json!({"role":"user","content":"archived prompt"}))
        .unwrap();
    let view = archive(
        &layout,
        &json!({"view":"sessions","project":layout.project_root}),
    )
    .unwrap();
    assert_eq!(view["records"][0]["id"], session.id());
    assert!(view["text"].is_string());
    for params in [
        json!({"view":"projects","query":"x"}),
        json!({"view":"sessions","query":"x"}),
        json!({"view":"delete"}),
        json!({"limit":0}),
        json!({"limit":501}),
        json!({"unknown":true}),
    ] {
        assert_eq!(
            code(archive(&layout, &params).unwrap_err()),
            ErrorCode::InvalidParams,
            "{params}"
        );
    }
}

fn with_agent(f: impl FnOnce(&Config, &Arc<AtomicBool>, &mut Agent<'_>)) {
    let (_project, _home, layout) = layout();
    let mut config = Config {
        state_dir: layout.state_dir.clone(),
        compute_locks: false,
        ..Config::default()
    };
    config.codebase.enabled = false;
    config.memory.backend = crate::config::memory_backend::MemoryBackendId::Off;
    let backend = crate::llm::provider::Backend::new(
        crate::llm::provider::ProviderKind::Endpoint {
            base_url: "http://127.0.0.1:9/v1".into(),
            model: "test".into(),
            api_key: None,
        },
        PathBuf::new(),
        5,
    );
    let interrupt = Arc::new(AtomicBool::new(false));
    let session = Session::create(
        &layout,
        SessionMeta {
            model: "test".into(),
        },
    )
    .unwrap();
    let mut agent = Agent::interactive(
        &config,
        backend,
        layout,
        session,
        None,
        None,
        interrupt.clone(),
    )
    .unwrap();
    f(&config, &interrupt, &mut agent);
}

#[test]
fn active_session_label_pack_and_branch_validation_use_the_owners() {
    with_agent(|config, interrupt, agent| {
        agent
            .session_mut()
            .append(json!({"role":"user","content":"keep me"}))
            .unwrap();
        let labeled = label(agent, &json!({"label":"  useful  point "})).unwrap();
        assert_eq!(labeled["label"], "useful point");
        assert!(
            agent
                .session()
                .tree()
                .iter()
                .any(|node| node.label.as_deref() == Some("useful point"))
        );
        label(agent, &json!({"label":""})).unwrap();
        let packed = pack(agent, &json!({})).unwrap();
        let output = std::path::Path::new(packed["path"].as_str().unwrap());
        let original = std::fs::read(output).unwrap();
        assert_eq!(
            code(pack(agent, &json!({})).unwrap_err()),
            ErrorCode::Conflict
        );
        assert_eq!(std::fs::read(output).unwrap(), original);
        let messages = agent.session().messages();
        for params in [
            json!({"turns":1}),
            json!({"turns":0,"confirm":true}),
            json!({"turns":2,"confirm":true}),
        ] {
            assert_eq!(
                code(branch(config, interrupt, agent, &params).unwrap_err()),
                ErrorCode::InvalidParams
            );
            assert_eq!(agent.session().messages(), messages);
        }
        let journal = agent.session().path().unwrap().to_owned();
        for params in [
            json!({"path":"missing"}),
            json!({"path":"missing","confirm":true}),
            json!({"path":"","confirm":true}),
        ] {
            assert_eq!(
                code(move_session(agent, &toml::Table::new(), &params).unwrap_err()),
                ErrorCode::InvalidParams,
            );
            assert_eq!(agent.session().path(), Some(journal.as_path()));
            assert_eq!(agent.session().messages(), messages);
            assert!(journal.exists());
        }
    });
}
