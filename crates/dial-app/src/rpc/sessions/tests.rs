use super::*;
use crate::storage::session::SessionMeta;

fn layout() -> (tempfile::TempDir, tempfile::TempDir, Layout) {
    let project = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let layout = Layout::with_user_dir(project.path(), home.path().to_path_buf()).unwrap();
    (project, home, layout)
}

/// A closed journal holding one user request, so the listing counts it as a conversation.
fn conversation(layout: &Layout, text: &str) -> String {
    let mut session = Session::create(
        layout,
        SessionMeta {
            model: "test-model".into(),
        },
    )
    .unwrap();
    session
        .append(json!({"role":"user","content":text}))
        .unwrap();
    session.id().to_owned()
}

fn ids(page: &Value) -> Vec<String> {
    page["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|session| session["session_id"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn rename_saved_addresses_only_the_exact_closed_session() {
    let (_project, _home, layout) = layout();
    let source = conversation(&layout, "original chat");
    let other = conversation(&layout, "other chat");
    let params =
        |id: &str, title: &str| RenameParams::parse(&json!({"session_id": id, "title": title}));
    assert_eq!(
        code(params(&source, " \t").err().unwrap()),
        "invalid_params"
    );
    assert_eq!(
        code(
            params(&source[..4], "x")
                .unwrap()
                .rename_saved(&layout)
                .unwrap_err()
        ),
        "not_found"
    );
    let writer = Session::open_exact(&layout, &find(&layout, &source).unwrap().path).unwrap();
    assert_eq!(
        code(
            params(&source, "x")
                .unwrap()
                .rename_saved(&layout)
                .unwrap_err()
        ),
        "busy"
    );
    drop(writer);
    assert_eq!(
        params(&source, "  renamed   chat ")
            .unwrap()
            .rename_saved(&layout)
            .unwrap(),
        json!({"session_id": source, "title": "renamed chat"})
    );
    assert_eq!(find(&layout, &source).unwrap().title, "renamed chat");
    assert_eq!(find(&layout, &other).unwrap().title, "other chat");
}

#[test]
fn oversized_preview_refuses_instead_of_breaking_the_resume_transport() {
    let rows = vec![json!({"role":"user","content":"\"\\\n"})];
    let body = json!({"session_id":"s","messages":rows});
    let bytes = serde_json::to_vec(&body).unwrap().len();
    assert_eq!(bounded_preview("s", rows.clone(), bytes).unwrap(), body);
    assert_eq!(
        code(bounded_preview("s", rows, bytes - 1).unwrap_err()),
        "refused"
    );
}

#[test]
fn session_messages_can_read_a_bounded_recent_preview_without_opening_the_chat() {
    let (_project, _home, layout) = layout();
    let mut session = Session::create(
        &layout,
        SessionMeta {
            model: "test-model".into(),
        },
    )
    .unwrap();
    for i in 0..100 {
        session
            .append(json!({"role":"user", "content": format!("prompt {i}")}))
            .unwrap();
    }
    session
        .append(json!({"role":"assistant", "content": "x".repeat(128 * 1024)}))
        .unwrap();
    session
        .append(json!({"role":"user", "content": "latest"}))
        .unwrap();
    let id = session.id();
    let preview = messages(&layout, &json!({"session_id":id, "recent":true})).unwrap();
    assert_eq!(preview["session_id"], id);
    let rows = preview["messages"].as_array().unwrap();
    assert_eq!(rows.len(), 79);
    assert_eq!(rows[0]["content"], "prompt 22");
    assert_eq!(rows.last().unwrap()["content"], "latest");
    assert!(serde_json::to_vec(&preview).unwrap().len() < 128 * 1024);
    let full = messages(&layout, &json!({"session_id":id})).unwrap();
    assert_eq!(full["messages"].as_array().unwrap().len(), 102);
}

#[test]
fn resolve_session_checks_the_whole_project_without_opening_it() {
    let (_project, _home, layout) = layout();
    // The header and filename both carry the id, just as in a newly created journal.
    let seed = conversation(&layout, "test");
    let original = find(&layout, &seed).unwrap().path;
    let journal = std::fs::read_to_string(&original).unwrap();
    for id in ["abc1000000000000", "abc2000000000000"] {
        let name = original
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .replace(&seed, id);
        std::fs::write(original.with_file_name(name), journal.replace(&seed, id)).unwrap();
    }
    std::fs::remove_file(original).unwrap();
    let resolved = resolve(&layout, &json!({"prefix":"abc2"})).unwrap();
    assert_eq!(resolved, json!({"session_id":"abc2000000000000"}));
    assert_eq!(
        code(resolve(&layout, &json!({"prefix":"abc"})).unwrap_err()),
        "invalid_params"
    );
    assert_eq!(
        code(resolve(&layout, &json!({"prefix":"z"})).unwrap_err()),
        "not_found"
    );
    assert_eq!(
        code(resolve(&layout, &json!({"prefix":""})).unwrap_err()),
        "invalid_params"
    );
    assert_eq!(Session::count_for_picker(&layout, false).unwrap(), 2);
}

#[test]
fn session_messages_reads_a_saved_conversation_without_resuming_it() {
    let (_project, _home, layout) = layout();
    let id = conversation(&layout, "hello there");
    let read = messages(&layout, &json!({"session_id": id})).unwrap();
    assert_eq!(read["session_id"], id.as_str());
    assert_eq!(read["messages"][0]["role"], "user");
    assert_eq!(read["messages"][0]["content"], "hello there");
    // Reading is repeatable: no writer lock was claimed.
    assert!(!Session::open_elsewhere(&find(&layout, &id).unwrap().path));
    assert!(messages(&layout, &json!({"session_id": "missing"})).is_err());
    assert!(messages(&layout, &json!({})).is_err());
}

#[test]
fn session_messages_rejects_prefixes_and_conflicting_journals() {
    let (_project, _home, layout) = layout();
    let id = conversation(&layout, "original");
    let preview = |id: &str| messages(&layout, &json!({"session_id":id,"recent":true}));
    assert_eq!(code(preview("").unwrap_err()), "invalid_params");
    assert_eq!(code(preview(&id[..4]).unwrap_err()), "not_found");

    let path = find(&layout, &id).unwrap().path;
    let duplicate = path.with_file_name(format!("copy_{id}.jsonl"));
    std::fs::copy(&path, &duplicate).unwrap();
    assert_eq!(code(preview(&id).unwrap_err()), "failed");
    std::fs::remove_file(duplicate).unwrap();

    // A matching filename must not authorize exposing a different journal's history.
    let other_id = conversation(&layout, "different chat");
    std::fs::copy(find(&layout, &other_id).unwrap().path, &path).unwrap();
    assert_eq!(code(preview(&id).unwrap_err()), "failed");
}

#[test]
fn diagnostic_dumps_only_the_named_journal_without_creating_a_session() {
    let (_project, _home, layout) = layout();
    let a = conversation(&layout, "unique message A");
    let b = conversation(&layout, "unique message B");
    let _owner = Session::open(&find(&layout, &b).unwrap().path).unwrap();
    let report = diagnostic(&layout, &json!({"session_id": a, "action":"dump"})).unwrap();
    assert_eq!(report["session_id"], a);
    let path = report["path"].as_str().unwrap();
    let text = std::fs::read_to_string(path).unwrap();
    std::fs::remove_file(path).unwrap();
    assert!(text.contains("unique message A") && !text.contains("unique message B"));
    assert_eq!(Session::count_for_picker(&layout, false).unwrap(), 2);
    assert!(diagnostic(&layout, &json!({"session_id": &a[..4], "action":"dump"})).is_err());
}

#[test]
fn anonymize_writes_only_a_private_copy_of_the_exact_session() {
    let (_project, _home, layout) = layout();
    let first = conversation(&layout, "private first message");
    let second = conversation(&layout, "private second message");
    let source = find(&layout, &first).unwrap().path;
    let before = std::fs::read(&source).unwrap();
    let result = diagnostic(&layout, &json!({"session_id":first,"action":"anonymize"})).unwrap();
    let out = std::path::Path::new(result["path"].as_str().unwrap());
    let file = out.join(crate::storage::anonymize::safe_session_name(&source));
    let copy = std::fs::read_to_string(&file);
    #[cfg(unix)]
    let mode = {
        use std::os::unix::fs::PermissionsExt;
        file.metadata().unwrap().permissions().mode() & 0o777
    };
    std::fs::remove_dir_all(out).unwrap();
    #[cfg(unix)]
    assert_eq!(mode, 0o600);
    assert_eq!(result["session_id"], first);
    let copy = copy.unwrap();
    assert!(copy.contains(&first) && !copy.contains(&second));
    assert!(!copy.contains("private first message"));
    assert_eq!(std::fs::read(source).unwrap(), before);
}

#[test]
fn list_pages_pins_first_and_marks_the_current_session() {
    let (_project, _home, layout) = layout();
    let first = conversation(&layout, "first");
    let second = conversation(&layout, "second");
    let empty = Session::create(
        &layout,
        SessionMeta {
            model: "test-model".into(),
        },
    )
    .unwrap()
    .id()
    .to_owned();

    let all = list(&layout, Some(&first), &json!({})).unwrap();
    assert_eq!(all["total"], 2, "{all}");
    assert!(!ids(&all).contains(&empty));
    let with_empty = list(&layout, None, &json!({"include_empty":true})).unwrap();
    assert_eq!(with_empty["total"], 3);

    pin(&layout, &json!({"session_id":second,"pinned":true})).unwrap();
    let pinned = list(&layout, Some(&first), &json!({})).unwrap();
    assert_eq!(ids(&pinned)[0], second);
    assert_eq!(pinned["sessions"][0]["pinned"], true);
    let current = pinned["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|session| session["session_id"] == first.as_str())
        .unwrap();
    assert_eq!(current["current"], true);
    assert_eq!(current["first_message"], "first");

    let page = list(&layout, None, &json!({"offset":1,"limit":1})).unwrap();
    assert_eq!(page["sessions"].as_array().unwrap().len(), 1);
    assert_eq!(page["offset"], 1);
    assert_eq!(page["next_offset"], Value::Null);
    assert_eq!(
        list(&layout, None, &json!({"limit":1})).unwrap()["next_offset"],
        1
    );
    assert!(list(&layout, None, &json!({"offset":3})).is_err());
    assert!(list(&layout, None, &json!({"limit":"many"})).is_err());
}

#[test]
fn pin_is_idempotent_and_refuses_unknown_sessions() {
    let (_project, _home, layout) = layout();
    let id = conversation(&layout, "hello");
    let first = pin(&layout, &json!({"session_id":id,"pinned":true})).unwrap();
    assert_eq!(first["changed"], true);
    let again = pin(&layout, &json!({"session_id":id,"pinned":true})).unwrap();
    assert_eq!(again["changed"], false);
    let off = pin(&layout, &json!({"session_id":id,"pinned":false})).unwrap();
    assert_eq!(off["changed"], true);
    assert!(pin(&layout, &json!({"session_id":"missing","pinned":true})).is_err());
    assert!(pin(&layout, &json!({"session_id":id})).is_err());
    // A prefix is not an id.
    assert!(pin(&layout, &json!({"session_id":&id[..4],"pinned":true})).is_err());
}

#[test]
fn delete_removes_another_session_and_its_pin_but_refuses_the_active_one() {
    let (_project, _home, layout) = layout();
    let active = conversation(&layout, "active");
    let other = conversation(&layout, "other");
    pin(&layout, &json!({"session_id":other,"pinned":true})).unwrap();

    let refused = delete(&layout, Some(&active), &json!({"session_id":active})).unwrap_err();
    assert!(refused.to_string().contains("active session"), "{refused}");
    assert!(delete(&layout, Some(&active), &json!({"session_id":"missing"})).is_err());

    let deleted = delete(&layout, Some(&active), &json!({"session_id":other})).unwrap();
    assert_eq!(deleted["deleted"], true);
    assert_eq!(
        ids(&list(&layout, Some(&active), &json!({})).unwrap()),
        [active]
    );
    assert!(
        !session_pins::load(&layout.user_dir)
            .unwrap()
            .contains(&other)
    );
}

#[test]
fn delete_missing_ok_reports_only_a_confirmed_absence_and_keeps_not_found_by_default() {
    let (_project, _home, layout) = layout();
    let current = conversation(&layout, "current");
    let before = ids(&list(&layout, Some(&current), &json!({})).unwrap());
    let absent = json!({"session_id":"0000missing","missing_ok":true});
    assert_eq!(
        delete(&layout, Some(&current), &absent).unwrap(),
        json!({"session_id":"0000missing","deleted":false})
    );
    assert_eq!(
        code(
            delete(
                &layout,
                Some(&current),
                &json!({"session_id":"0000missing"})
            )
            .unwrap_err()
        ),
        "not_found"
    );
    assert_eq!(
        code(
            delete(
                &layout,
                Some(&current),
                &json!({"session_id":"0000missing","missing_ok":"yes"})
            )
            .unwrap_err()
        ),
        "invalid_params"
    );
    // A refusal still wins over the opt-in: the active session is never reported as absent.
    assert_eq!(
        code(
            delete(
                &layout,
                Some(&current),
                &json!({"session_id":current,"missing_ok":true})
            )
            .unwrap_err()
        ),
        "invalid_params"
    );
    assert_eq!(
        ids(&list(&layout, Some(&current), &json!({})).unwrap()),
        before
    );
}

#[test]
fn delete_reports_a_failed_companion_cleanup_as_deleted_and_drops_the_pin() {
    let (_project, _home, layout) = layout();
    let current = conversation(&layout, "current");
    let other = conversation(&layout, "other");
    pin(&layout, &json!({"session_id":other,"pinned":true})).unwrap();
    let journal = Session::find_exact(&layout, &other).unwrap().unwrap().path;
    // A directory where the side-thread file belongs cannot be removed as a file.
    let side = crate::storage::side_thread::path_for(&journal);
    std::fs::create_dir(&side).unwrap();

    let error = delete(&layout, Some(&current), &json!({"session_id":other})).unwrap_err();
    assert!(format!("{error:#}").contains("was deleted"), "{error:#}");
    assert_eq!(code(error), "failed");
    assert!(!journal.exists());
    assert!(
        !session_pins::load(&layout.user_dir)
            .unwrap()
            .contains(&other)
    );

    // Repeating the delete finishes the cleanup. While the leftover still cannot be removed it
    // reports that failure again, with or without `missing_ok`, never an absent session.
    for params in [
        json!({"session_id":other}),
        json!({"session_id":other,"missing_ok":true}),
    ] {
        let error = delete(&layout, Some(&current), &params).unwrap_err();
        assert_eq!(code(error), "failed");
        assert!(side.exists());
    }
    std::fs::remove_dir(&side).unwrap();
    std::fs::write(&side, b"{}").unwrap();
    assert_eq!(
        delete(&layout, Some(&current), &json!({"session_id":other})).unwrap(),
        json!({"session_id":other,"deleted":true})
    );
    assert!(!side.exists());
    // Nothing is left, so the session is plainly absent again.
    assert_eq!(
        code(delete(&layout, Some(&current), &json!({"session_id":other})).unwrap_err()),
        "not_found"
    );
    assert_eq!(
        delete(
            &layout,
            Some(&current),
            &json!({"session_id":other,"missing_ok":true})
        )
        .unwrap(),
        json!({"session_id":other,"deleted":false})
    );
}

/// Unsent input a terminal saved for `id`: its record and one pasted-image sidecar.
fn saved_input(layout: &Layout, id: &str) -> [std::path::PathBuf; 2] {
    let dir = layout.state_dir.join("input-recovery");
    let images = dir.join(format!("{id}-images"));
    std::fs::create_dir_all(&images).unwrap();
    let record = dir.join(format!("{id}.json"));
    std::fs::write(&record, b"{}").unwrap();
    std::fs::write(images.join("0".repeat(64)), b"image").unwrap();
    [record, images]
}

#[test]
fn delete_removes_the_saved_unsent_input_of_the_deleted_session_only() {
    let (_project, _home, layout) = layout();
    let current = conversation(&layout, "current");
    let other = conversation(&layout, "other");
    let kept = saved_input(&layout, &current);
    let removed = saved_input(&layout, &other);

    // A refused delete keeps the journal and therefore the input saved for it.
    assert!(delete(&layout, Some(&current), &json!({"session_id":current})).is_err());
    assert!(kept.iter().all(|path| path.exists()));

    delete(&layout, Some(&current), &json!({"session_id":other})).unwrap();
    assert!(removed.iter().all(|path| !path.exists()));
    assert!(kept.iter().all(|path| path.exists()));

    // Input left behind by a delete that removed only the journal is removed by repeating it.
    let leftover = saved_input(&layout, &other);
    assert_eq!(
        delete(
            &layout,
            Some(&current),
            &json!({"session_id":other,"missing_ok":true})
        )
        .unwrap(),
        json!({"session_id":other,"deleted":true})
    );
    assert!(leftover.iter().all(|path| !path.exists()));
}

fn code(error: anyhow::Error) -> &'static str {
    error
        .downcast_ref::<super::super::RequestError>()
        .map_or("failed", |error| error.code.as_str())
}

#[test]
fn administration_refusals_carry_codes_a_client_can_branch_on() {
    let (_project, _home, layout) = layout();
    let current = conversation(&layout, "current");
    let other = conversation(&layout, "other");
    assert_eq!(
        code(pin(&layout, &json!({"session_id":"missing","pinned":true})).unwrap_err()),
        "not_found"
    );
    assert_eq!(
        code(pin(&layout, &json!({"session_id":other})).unwrap_err()),
        "invalid_params"
    );
    assert_eq!(
        code(delete(&layout, Some(&current), &json!({"session_id":current})).unwrap_err()),
        "invalid_params"
    );
    assert_eq!(
        code(list(&layout, None, &json!({"offset":99})).unwrap_err()),
        "invalid_params"
    );
    assert_eq!(
        code(list(&layout, None, &json!("x")).unwrap_err()),
        "invalid_params"
    );
}

#[test]
fn search_returns_bounded_hydrated_windows_without_changing_journals() {
    let (_project, _home, layout) = layout();
    let id = conversation(&layout, "needle title");
    conversation(&layout, "another needle");
    let info = Session::find_prefix(&layout, &id).unwrap().pop().unwrap();
    let before = std::fs::read(&info.path).unwrap();
    let first = search(&layout, &json!({"query":" needle ","limit":1})).unwrap();
    assert_eq!(first["hits"].as_array().unwrap().len(), 1);
    assert_eq!(first["has_more"], true);
    let all = search(&layout, &json!({"query":"needle","limit":1000})).unwrap();
    assert_eq!(all["has_more"], false);
    let hits = all["hits"].as_array().unwrap();
    assert_eq!(hits.len(), 2);
    let hit = hits.iter().find(|hit| hit["session_id"] == id).unwrap();
    assert_eq!(hit["title"], info.title);
    assert!(!hit["entry_id"].as_str().unwrap().is_empty());
    assert!(hit["preview"].as_str().unwrap().contains("needle"));
    assert_eq!(std::fs::read(&info.path).unwrap(), before);
    let (_other, _home, other) = self::layout();
    assert!(
        search(&other, &json!({"query":"needle"})).unwrap()["hits"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn search_refuses_invalid_parameters_with_codes() {
    let (_project, _home, layout) = layout();
    for params in [
        Value::Null,
        json!({}),
        json!({"query":" "}),
        json!({"query":"x".repeat(4097)}),
        json!({"query":42}),
        json!({"query":"x","limit":0}),
        json!({"query":"x","limit":1001}),
        json!({"query":"x","limit":1.5}),
        json!({"query":"x","limit":-1}),
        json!({"query":"x","limit":null}),
        json!({"query":"x","offset":2}),
    ] {
        assert_eq!(
            code(search(&layout, &params).unwrap_err()),
            "invalid_params",
            "{params}"
        );
    }
}

#[test]
fn search_index_failures_are_coded() {
    let (_project, _home, layout) = layout();
    conversation(&layout, "needle");
    std::fs::write(layout.state_dir.join("sessions.sqlite3"), b"not sqlite").unwrap();
    assert_eq!(
        code(search(&layout, &json!({"query":"needle"})).unwrap_err()),
        "failed"
    );
}

#[test]
fn exact_lookup_distinguishes_an_absent_journal_from_an_unreadable_one() {
    let (_project, _home, layout) = layout();
    let id = conversation(&layout, "kept");
    let path = find(&layout, &id).unwrap().path;
    assert_eq!(
        code(find(&layout, "absent0000000000").unwrap_err()),
        "not_found"
    );
    // An unsupported schema is unreadable on every platform, even with elevated permissions.
    let damaged = json!({"type":"session", "schema_version":"invalid", "id":id}).to_string();
    std::fs::write(&path, &damaged).unwrap();
    assert_eq!(code(find(&layout, &id).unwrap_err()), "failed");
    assert_eq!(
        code(messages(&layout, &json!({"session_id": id})).unwrap_err()),
        "failed"
    );
    assert_eq!(
        code(pin(&layout, &json!({"session_id": id, "pinned": true})).unwrap_err()),
        "failed"
    );
    assert_eq!(
        code(delete(&layout, None, &json!({"session_id":id, "missing_ok":true})).unwrap_err()),
        "failed"
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), damaged);
}

#[test]
fn damaged_pins_leave_read_only_listing_and_exact_lookup_working() {
    let (_project, _home, layout) = layout();
    let id = conversation(&layout, "hello");
    let pins = crate::config::paths::session_pins_file(&layout.user_dir);
    std::fs::write(&pins, b"{oops").unwrap();
    assert_eq!(
        ids(&list(&layout, None, &json!({})).unwrap()),
        vec![id.clone()]
    );
    assert_eq!(
        ids(&list(&layout, None, &json!({"include_empty":true})).unwrap()),
        vec![id.clone()]
    );
    assert_eq!(find(&layout, &id).unwrap().id, id);
    assert_eq!(
        resolve(&layout, &json!({"prefix": &id[..4]})).unwrap()["session_id"],
        id.as_str()
    );
    assert_eq!(
        code(pin(&layout, &json!({"session_id": id, "pinned": true})).unwrap_err()),
        "failed"
    );
    assert_eq!(
        std::fs::read(&pins).unwrap(),
        b"{oops",
        "damaged pins must not be overwritten"
    );
}

#[test]
fn exact_lookup_fails_closed_on_a_mismatched_header_or_a_nonregular_entry() {
    let (_project, _home, layout) = layout();
    let id = conversation(&layout, "kept");
    let path = find(&layout, &id).unwrap().path;
    // The header now names another id, so the file name no longer proves this session's identity.
    let journal = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, journal.replace(&id, "other0000000000")).unwrap();
    assert_eq!(code(find(&layout, &id).unwrap_err()), "failed");
    // A directory at a journal's name is an unreadable entry, not an absent session.
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    assert_eq!(code(find(&layout, &id).unwrap_err()), "failed");
}

#[test]
fn project_session_filters_apply_before_pagination_and_fork_rows_keep_hierarchy() {
    let (_project, _home, layout) = layout();
    let source = conversation(&layout, "from the original conversation");
    let unrelated = conversation(&layout, "a hedgehog at midnight");
    let session = Session::read(&find(&layout, &source).unwrap().path).unwrap();
    let fork = session.fork(&layout).unwrap();
    let filtered = list(
        &layout,
        None,
        &json!({"query":"hedgehog midnight","limit":1}),
    )
    .unwrap();
    assert_eq!(ids(&filtered), [unrelated]);
    assert_eq!(filtered["total"], 1);
    let tree = list(&layout, None, &json!({"tree":true})).unwrap();
    let rows = tree["sessions"].as_array().unwrap();
    let index = rows
        .iter()
        .position(|row| row["session_id"] == source)
        .unwrap();
    assert_eq!(rows[index]["depth"], 0);
    assert_eq!(rows[index + 1]["session_id"], fork.id());
    assert_eq!(rows[index + 1]["depth"], 1);
}
