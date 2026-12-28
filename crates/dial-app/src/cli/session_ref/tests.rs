use super::*;

fn info(id: &str, title: &str, messages: usize) -> SessionInfo {
    serde_json::from_value(serde_json::json!({
        "id": id, "title": title, "messages": messages, "started": "",
        // A session without a request is not a conversation; busier fixtures are newer.
        "updated": messages.to_string(),
        "journal_updated_at": "", "model": "", "parent_id": null, "first_message": "",
        "last_message": "", "last_answer": "", "user_messages": messages, "project": "",
    }))
    .unwrap()
}

#[test]
fn a_session_is_named_by_latest_id_prefix_or_title() {
    let sessions = [
        info("aa11", "", 0),
        info("bb22", "Fix retry test", 4),
        info("bb33", "Fix retry", 2),
        info("cc44", "bb", 1),
    ];
    for (wanted, expected) in [
        ("latest", Some("bb22")),
        ("bb3", Some("bb33")),
        ("aa", Some("aa11")),
        ("fix retry", Some("bb33")),
        ("RETRY TEST", Some("bb22")),
        ("nothing", None),
    ] {
        let found = select(&sessions, wanted).unwrap().map(|s| s.id.as_str());
        assert_eq!(found, expected, "{wanted}");
    }
    for ambiguous in ["bb", "retry"] {
        let error = select(&sessions, ambiguous).unwrap_err().to_string();
        assert!(error.contains("matches 2 sessions"), "{error}");
    }
}

#[test]
fn a_picker_answer_is_a_row_number_or_a_name() {
    let sessions = [info("aa11", "First", 2), info("bb22", "Second", 1)];
    let row = |answer| match picked(answer, &sessions) {
        Pick::Listed(session) => session.id.clone(),
        Pick::Named(name) => format!("name:{name}"),
        Pick::Cancelled => "cancelled".to_owned(),
    };
    for (answer, expected) in [
        ("1\n", "aa11"),
        (" 2 ", "bb22"),
        ("\n", "cancelled"),
        ("", "cancelled"),
        ("0", "name:0"),
        ("3", "name:3"),
        ("99f0", "name:99f0"),
        ("latest", "name:latest"),
    ] {
        assert_eq!(row(answer), expected, "{answer:?}");
    }
}
