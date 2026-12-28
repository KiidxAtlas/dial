use super::{Style, table};
use dial::storage::session::SessionInfo;

fn info(id: &str, title: &str, messages: usize, project: &str) -> SessionInfo {
    SessionInfo {
        id: id.to_owned(),
        path: Default::default(),
        started: "2020-01-01T00:00:00.000Z".to_owned(),
        updated: "2020-01-01T00:00:00.000Z".to_owned(),
        journal_updated_at: "2020-01-01T00:00:00.000Z".to_owned(),
        title: title.to_owned(),
        messages,
        model: String::new(),
        parent_id: None,
        first_message: String::new(),
        last_message: String::new(),
        last_answer: String::new(),
        user_messages: 0,
        project: project.to_owned(),
    }
}

fn terminal(width: usize, color: bool) -> Style {
    Style {
        color,
        ascii: false,
        width: Some(width),
    }
}

#[test]
fn terminal_session_table_fits_titles_and_colours_ids() {
    let sessions = [
        info(
            "0123456789abcdef",
            "fix the flaky retry test\nand more",
            12,
            "/home/u/p",
        ),
        info("fedcba9876543210", "", 3, "/home/u/p"),
    ];
    let out = table(&terminal(50, false), &sessions, false, Some("/home/u"));
    let lines: Vec<&str> = out.lines().collect();
    assert!(lines[0].starts_with("ID        UPDATED"), "{out}");
    assert!(lines[1].starts_with("01234567  "), "{out}");
    assert!(lines[1].ends_with('…'), "{out}");
    assert!(lines[2].ends_with("(untitled)"), "{out}");
    assert!(
        lines.iter().all(|line| dial::ui::text::width(line) < 50),
        "{out}"
    );
    assert!(!out.contains('\x1b'), "no colour when disabled: {out:?}");

    let every = table(&terminal(100, false), &sessions, true, Some("/home/u"));
    assert!(
        every.lines().next().unwrap().ends_with("PROJECT"),
        "{every}"
    );
    assert!(every.lines().nth(1).unwrap().ends_with("  ~/p"), "{every}");

    let coloured = table(&terminal(60, true), &sessions, false, None);
    assert!(coloured.contains("\x1b[36m01234567\x1b[0m"), "{coloured:?}");
}
