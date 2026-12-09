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
        assert_eq!(request(heard, name), Some(expected), "{heard:?}");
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
        assert_eq!(request(heard, name), None, "{heard:?}");
    }
}
