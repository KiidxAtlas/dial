use super::request;

#[test]
fn recognizes_leading_phrases_and_leaves_request_text_intact() {
    for (heard, name, expected) in [
        (
            "... HEY, DIAL! Find ‘Résumé.pdf’. ",
            None,
            "Find ‘Résumé.pdf’.",
        ),
        ("Hay Dyal—open the log", None, "open the log"),
        ("Hey Dyle", None, ""),
        ("Hey, die-al: the next step?", None, "the next step?"),
        ("Hey, ALEX—RIVERA: Show me", Some("Alex Rivera"), "Show me"),
        ("hey ana maría, ¿qué pasó?", Some("Ana-María"), "¿qué pasó?"),
        ("Hey, O’Connor!", Some("O'Connor"), ""),
        ("Hey Dial Assistant: go", Some("Dial Assistant"), "go"),
    ] {
        assert_eq!(
            request::<&str>(heard, name, []),
            Some((None, expected)),
            "{heard:?}"
        );
    }
}

#[test]
fn ignores_background_speech_and_partial_or_other_names() {
    for (heard, name) in [
        ("", None),
        ("Hey!", None),
        ("Dial, open it", None),
        ("I said hey dial", None),
        ("Not now; hey, Atlas", Some("Atlas")),
        ("Hey, Dialect", None),
        ("Hey, Dial2", None),
        ("They dial", None),
        ("Heydial!", None),
        ("Hey AtlasNorth", Some("Atlas")),
        ("Hey Alex, open it", Some("Alex Rivera")),
        ("Hey Atlas, open it", Some("Mira")),
        ("Hey someone", Some("?!")),
    ] {
        assert_eq!(request::<&str>(heard, name, []), None, "{heard:?}");
    }
}

#[test]
fn named_chats_preserve_current_aliases_and_do_not_guess_between_duplicates() {
    let chats = [
        ("2", "Project Notes"),
        ("3", "Project"),
        ("4", "Team Notes"),
        ("5", "team-notes"),
        ("6", "Dial"),
        ("7", "Atlas"),
    ];
    for (heard, expected) in [
        (
            "Hey Project Notes, show the log",
            Some((Some("2"), "show the log")),
        ),
        ("Hey Project!", Some((Some("3"), ""))),
        ("Hey Team Notes, open it", None),
        ("Hey Dial, open it", Some((None, "open it"))),
        ("Hey Atlas, open it", Some((None, "open it"))),
        ("Hey Companion, open it", Some((None, "open it"))),
        ("Hey Project Notebook", Some((Some("3"), "Notebook"))),
    ] {
        assert_eq!(request(heard, Some("Atlas"), chats), expected, "{heard:?}");
    }
}
