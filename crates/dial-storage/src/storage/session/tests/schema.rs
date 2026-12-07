use super::*;

fn write_journal(e: &Env, name: &str, header: Value) -> PathBuf {
    let dir = e.layout.sessions_dir();
    crate::platform::atomic::private_dir(&dir).unwrap();
    let path = dir.join(name);
    let body = format!(
        "{header}\n{}\n{}\n",
        journal_message("m1", None, "hello"),
        journal_message("m2", Some("m1"), "again"),
    );
    fs::write(&path, body).unwrap();
    path
}

#[test]
fn new_sessions_declare_the_current_schema_version() {
    let e = env();
    let s = new_session(&e);
    let header = fs::read_to_string(s.path().unwrap()).unwrap();
    let header: Value = serde_json::from_str(header.lines().next().unwrap()).unwrap();
    assert_eq!(header["schema_version"], migrate::CURRENT_SCHEMA_VERSION);
    assert!(header["version"].is_string(), "release version is kept");
    assert_eq!(
        s.share_records()[0]["schema_version"],
        migrate::CURRENT_SCHEMA_VERSION
    );
}

#[test]
fn legacy_journals_without_a_schema_version_load_and_are_not_rewritten() {
    let e = env();
    let path = write_journal(&e, "20260101T000000000Z_abc123.jsonl", {
        json!({"type":"session","id":"abc123","started":"2026-01-01T00:00:00.000Z","model":"m","version":"0.1.0"})
    });
    let before = fs::read(&path).unwrap();
    let s = Session::read(&path).unwrap();
    assert_eq!(contents(&s.messages()), ["hello", "again"]);
    assert_eq!(Session::search(&e.layout, "hello", 10).unwrap().len(), 1);
    assert_eq!(fs::read(&path).unwrap(), before);
    let mut s = Session::open(&path).unwrap();
    s.append(user("third")).unwrap();
    let after = fs::read_to_string(&path).unwrap();
    assert!(
        after.starts_with(
            std::str::from_utf8(&before)
                .unwrap()
                .lines()
                .next()
                .unwrap()
        )
    );
    assert!(!after.lines().next().unwrap().contains("schema_version"));
}

#[test]
fn journals_from_a_newer_schema_are_refused_for_read_and_write() {
    let e = env();
    let path = write_journal(&e, "20260101T000000000Z_abc124.jsonl", {
        json!({"type":"session","id":"abc124","started":"2026-01-01T00:00:00.000Z","model":"m",
               "schema_version": migrate::CURRENT_SCHEMA_VERSION + 1})
    });
    for result in [Session::read(&path), Session::open(&path)] {
        let error = format!("{:#}", result.err().expect("future journal is refused"));
        assert!(
            error.contains("newer") && error.contains("update Dial"),
            "{error}"
        );
    }
    // A refused open leaves the writer lock free for a build that understands it.
    assert!(!Session::open_elsewhere(&path));
}

#[test]
fn history_search_ignores_incompatible_journals_even_if_previously_indexed() {
    let e = env();
    let path = write_journal(&e, "20260101T000000000Z_abc124.jsonl", {
        json!({"type":"session","id":"abc124","schema_version":migrate::CURRENT_SCHEMA_VERSION})
    });
    let original = fs::read(&path).unwrap();
    let mut supported = new_session(&e);
    supported
        .append(user("hello from a supported journal"))
        .unwrap();
    assert_eq!(Session::search(&e.layout, "hello", 10).unwrap().len(), 2);

    for invalid in [json!(migrate::CURRENT_SCHEMA_VERSION + 1), json!(null)] {
        let split = original.iter().position(|&b| b == b'\n').unwrap();
        let mut header: Value = serde_json::from_slice(&original[..split]).unwrap();
        header["schema_version"] = invalid;
        let mut bytes = serde_json::to_vec(&header).unwrap();
        bytes.extend_from_slice(&original[split..]);
        fs::write(&path, &bytes).unwrap();

        // An older indexer already consumed these bytes without checking their schema.
        let conn = Connection::open(e.layout.state_dir.join("sessions.sqlite3")).unwrap();
        conn.execute(
            "UPDATE indexed SET bytes = ?1, prefix_digest = ?2 WHERE session_id = 'abc124'",
            params![bytes.len() as i64, format!("{:x}", Sha256::digest(&bytes))],
        )
        .unwrap();
        drop(conn);

        let hits = Session::search(&e.layout, "hello", 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].session_id, supported.id());
        assert_eq!(
            fs::read(&path).unwrap(),
            bytes,
            "search must not rewrite the source"
        );
        assert!(Session::read(&path).is_err());

        fs::write(&path, &original).unwrap();
        let hits = Session::search(&e.layout, "hello", 10).unwrap();
        assert_eq!(hits.len(), 2);
        assert!(
            hits.iter()
                .any(|hit| hit.session_id == "abc124" && hit.entry_id == "m1")
        );
    }
}

#[test]
fn unknown_record_types_and_labels_from_a_labeled_journal_load() {
    let e = env();
    let path = write_journal(&e, "20260101T000000000Z_abc125.jsonl", {
        json!({"type":"session","id":"abc125","started":"2026-01-01T00:00:00.000Z","model":"m",
               "schema_version": migrate::CURRENT_SCHEMA_VERSION})
    });
    let mut text = fs::read_to_string(&path).unwrap();
    text.push_str(
        &json!({"type":"label","id":"l1","parent":"m2","ts":"t","target":"m1","label":"start"})
            .to_string(),
    );
    text.push('\n');
    text.push_str(&json!({"type":"future_thing","id":"x1","parent":"l1","ts":"t"}).to_string());
    text.push('\n');
    fs::write(&path, text).unwrap();
    let mut s = Session::read(&path).unwrap();
    assert_eq!(s.label_of("m1").as_deref(), Some("start"));
    assert!(s.take_recovery_diagnostics().is_empty());
    assert_eq!(contents(&s.messages()), ["hello", "again"]);
}

#[test]
fn torn_tail_and_interrupted_copy_recover_idempotently_on_reopen_twice() {
    let e = env();
    let path = write_journal(
        &e,
        "20260101T000000000Z_torn01.jsonl",
        json!({"type":"session","id":"torn01","started":"2026-01-01T00:00:00.000Z","model":"m",
               "schema_version": migrate::CURRENT_SCHEMA_VERSION}),
    );
    let clean = fs::read(&path).unwrap();
    // Simulate an interrupted copy / torn tail after the committed records.
    let mut torn = clean.clone();
    torn.extend_from_slice(
        br#"{"type":"message","id":"m3","parent":"m2","message":{"role":"user","content":"half"#,
    );
    fs::write(&path, &torn).unwrap();

    // First open repairs the torn tail without losing committed entries.
    let mut first = Session::open(&path).unwrap();
    assert_eq!(contents(&first.messages()), ["hello", "again"]);
    assert_eq!(fs::read(&path).unwrap(), clean);
    let first_diag = first.take_recovery_diagnostics();
    drop(first);

    // Second open sees the exact same committed state and emits no new recovery diagnostics.
    let mut second = Session::open(&path).unwrap();
    assert_eq!(contents(&second.messages()), ["hello", "again"]);
    assert_eq!(fs::read(&path).unwrap(), clean);
    assert!(
        second.take_recovery_diagnostics().is_empty(),
        "reopen twice must be idempotent (first diagnostics: {first_diag:?})"
    );
}

#[test]
fn corrupt_middle_line_is_skipped_without_rewriting_and_reopen_twice_matches() {
    let e = env();
    let dir = e.layout.sessions_dir();
    crate::platform::atomic::private_dir(&dir).unwrap();
    let path = dir.join("20260101T000000000Z_corrupt01.jsonl");
    let header = json!({"type":"session","id":"corrupt01","started":"2026-01-01T00:00:00.000Z",
                        "model":"m","schema_version": migrate::CURRENT_SCHEMA_VERSION});
    let body = format!(
        "{header}\n{}\n{{not valid json\n{}\n",
        journal_message("m1", None, "first"),
        journal_message("m2", Some("m1"), "second"),
    );
    fs::write(&path, &body).unwrap();

    let first = Session::open(&path).unwrap();
    assert_eq!(contents(&first.messages()), ["first", "second"]);
    assert_eq!(fs::read_to_string(&path).unwrap(), body);
    drop(first);

    let second = Session::open(&path).unwrap();
    assert_eq!(contents(&second.messages()), ["first", "second"]);
    assert_eq!(fs::read_to_string(&path).unwrap(), body);
}

#[test]
fn concurrent_writer_claim_is_fenced_without_mutating_journal() {
    let e = env();
    let mut owner = new_session(&e);
    owner.append(user("owned")).unwrap();
    let path = owner.path().unwrap().to_owned();
    let before = fs::read(&path).unwrap();

    // A second writer cannot claim the same journal while the first owner holds the lock.
    let err = Session::open(&path)
        .err()
        .expect("second writer must be refused");
    assert!(
        format!("{err:#}").contains("already open for writing"),
        "{err:#}"
    );
    assert_eq!(fs::read(&path).unwrap(), before);

    // Dropping the owner releases the fence cleanly so a subsequent owner can append.
    drop(owner);
    let mut next = Session::open(&path).unwrap();
    assert_eq!(contents(&next.messages()), ["owned"]);
    next.append(user("after handoff")).unwrap();
    drop(next);

    let final_read = Session::read(&path).unwrap();
    assert_eq!(contents(&final_read.messages()), ["owned", "after handoff"]);
}
