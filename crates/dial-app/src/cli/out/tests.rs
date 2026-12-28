use super::*;

const PIPE: Style = Style {
    color: false,
    ascii: false,
    width: None,
};

fn terminal(width: usize) -> Style {
    Style {
        width: Some(width),
        ..PIPE
    }
}

const COLUMNS: [Column; 4] = [
    Column::new("ID").role(Role::Accent),
    Column::new("MSGS").right().drop_at(1),
    Column::new("TITLE").fit(Fit::Start(10)),
    Column::new("PROJECT").fit(Fit::End(10)).drop_at(2),
];

fn rows() -> Vec<[String; 4]> {
    vec![
        [
            "01234567".into(),
            "12".into(),
            "fix the flaky retry test in the scheduler".into(),
            "~/dev/projects/dial".into(),
        ],
        [
            "fedcba98".into(),
            "3".into(),
            "模型模型".into(),
            "~/p".into(),
        ],
    ]
}

#[test]
fn a_pipe_gets_every_column_in_full() {
    assert_eq!(
        table(&PIPE, &COLUMNS, &rows()),
        "ID        MSGS  TITLE                                      PROJECT\n\
         01234567    12  fix the flaky retry test in the scheduler  ~/dev/projects/dial\n\
         fedcba98     3  模型模型                                   ~/p\n"
    );
    assert_eq!(
        table(&PIPE, &[Column::new("NAME"), Column::new("KIND")], &[]),
        "NAME  KIND\n"
    );
}

#[test]
fn terminal_rows_fit_by_dropping_then_shortening() {
    for width in 21..100 {
        let out = table(&terminal(width), &COLUMNS, &rows());
        assert!(
            out.lines().all(|line| text::width(line) < width),
            "{width}: {out}"
        );
    }
    let narrow = table(&terminal(30), &COLUMNS, &rows());
    assert!(!narrow.contains("PROJECT"), "{narrow}");
    assert!(narrow.contains("MSGS") && narrow.contains('…'), "{narrow}");
    let narrower = table(&terminal(21), &COLUMNS, &rows());
    assert!(
        !narrower.contains("MSGS") && narrower.contains("01234567"),
        "{narrower}"
    );
}

#[test]
fn the_middle_cut_keeps_both_ends() {
    assert_eq!(ellipsize_middle("abcdefghij", 7, false), "abc…hij");
    assert_eq!(ellipsize_middle("abcdefghij", 10, false), "abcdefghij");
    for width in 0..12 {
        assert!(text::width(&ellipsize_middle("模型模型模型", width, true)) <= width);
    }
}

#[test]
fn colour_follows_the_flag_then_the_terminal_and_environment() {
    let none = |_: &str| None;
    let no_color = |key: &str| (key == "NO_COLOR").then(|| "1".to_owned());
    let dumb = |key: &str| (key == "TERM").then(|| "dumb".to_owned());
    for (choice, terminal, env, expected) in [
        (ColorChoice::Auto, true, &none as &dyn Fn(&str) -> _, true),
        (ColorChoice::Auto, false, &none, false),
        (ColorChoice::Auto, true, &no_color, false),
        (ColorChoice::Auto, true, &dumb, false),
        (ColorChoice::Always, false, &no_color, true),
        (ColorChoice::Never, true, &none, false),
    ] {
        assert_eq!(
            use_color(choice, terminal, env),
            expected,
            "{choice:?} terminal={terminal}"
        );
    }
    let colored = Style {
        color: true,
        ..PIPE
    };
    assert_eq!(colored.paint(Role::Accent, "id"), "\x1b[36mid\x1b[0m");
    assert_eq!(PIPE.paint(Role::Accent, "id"), "id");
}

#[test]
fn pager_choice_honours_the_environment() {
    assert_eq!(pager_command(None), Some(vec!["less".to_owned()]));
    assert_eq!(
        pager_command(Some("less -S")),
        Some(vec!["less".to_owned(), "-S".to_owned()])
    );
    assert_eq!(pager_command(Some("cat")), None);
    assert_eq!(pager_command(Some("")), None);
}

#[test]
fn a_hint_wider_than_the_terminal_breaks_between_alternatives() {
    let hint = "Add: `dial a` · switch: `dial b`";
    assert_eq!(fit_hint(hint, None), hint);
    assert_eq!(fit_hint(hint, Some(80)), hint);
    assert_eq!(fit_hint(hint, Some(20)), "Add: `dial a`\nSwitch: `dial b`");
}

#[test]
fn prose_wraps_between_words_and_never_inside_a_link() {
    let link = "Docs: https://example.com/a/long/path/to/a/page";
    let text = format!("one two three four\n  five six seven\n{link}");
    assert_eq!(wrap(&text, None), text);
    assert_eq!(
        wrap(&text, Some(15)),
        format!("one two three\nfour\n  five six\n  seven\n{link}")
    );
}
