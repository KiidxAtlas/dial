use super::*;

#[test]
fn timing_projection_preserves_messages_and_uses_active_journal_entries() {
    let e = env();
    let mut session = new_session(&e);
    session.append(user("first")).unwrap();
    session.append(assistant("answer")).unwrap();
    session.append(user("abandoned")).unwrap();
    session.append(assistant("abandoned answer")).unwrap();
    session.rewind(1).unwrap();
    session.append(user("replacement")).unwrap();
    let archive = session.archived_messages();
    session.compact("summary".into(), 1).unwrap();
    let original = session.messages();
    let shown = session.timestamped_messages();
    assert_ne!(archive, original, "the model should see compacted history");
    assert_eq!(shown.len(), archive.len());
    for (mut shown, original) in shown.into_iter().zip(&archive) {
        let timestamp = shown
            .as_object_mut()
            .unwrap()
            .remove("dial_timestamp")
            .unwrap();
        assert!(timestamp.as_str().unwrap().ends_with('Z'));
        assert_eq!(shown, *original);
    }
    assert_eq!(
        session.messages(),
        original,
        "presentation must not mutate journal messages"
    );
    let reopened = Session::read(session.path().unwrap()).unwrap();
    assert_eq!(
        reopened.timestamped_messages(),
        session.timestamped_messages()
    );
}

#[test]
#[ignore = "manual cold session restoration benchmark"]
fn benchmark_cold_session_open() {
    let e = env();
    for count in [1_000, 10_000] {
        let mut body = format!(
            "{}\n",
            json!({"type":"session", "id":"abc123", "model":"m",
                "schema_version":migrate::CURRENT_SCHEMA_VERSION})
        );
        let payload = "example ".repeat(256);
        let mut parent = None;
        for i in 0..count {
            let id = format!("m{i}");
            let role = if i % 2 == 0 { "user" } else { "assistant" };
            let record = json!({"type":"message", "id":id, "parent":parent, "ts":"t",
                "message":{"role":role, "content":format!("{i} {payload}")}});
            body.push_str(&record.to_string());
            body.push('\n');
            parent = Some(id);
        }
        let path = write_journal(
            &e.layout.sessions_dir(),
            "20260101T000000000Z_abc123.jsonl",
            body.as_bytes(),
        );
        let bytes = body.len();
        drop(body);
        let mut times = Vec::new();
        for _ in 0..7 {
            let start = Instant::now();
            let mut session = Session::open(&path).unwrap();
            times.push(start.elapsed());
            assert!(session.take_recovery_diagnostics().is_empty());
            let archive = session.archived_messages();
            assert_eq!(archive.len(), count);
            assert_eq!(
                archive[count - 1]["content"],
                format!("{} {payload}", count - 1)
            );
        }
        times.sort_unstable();
        eprintln!(
            "{count} messages, {bytes} bytes: median {:?}, samples {times:?}",
            times[3]
        );
    }
}
