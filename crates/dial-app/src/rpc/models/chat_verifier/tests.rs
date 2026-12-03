#[test]
fn text_probe_requires_visible_text_and_a_normal_terminal_finish() {
    for (text, finish, expected) in [
        ("OK", "stop", true),
        ("  ", "stop", false),
        ("OK", "", false),
        ("OK", "refusal", false),
        ("OK", "length", false),
        ("OK", "tool_calls", false),
    ] {
        let reply = crate::llm::Reply {
            text: text.into(),
            finish_reason: finish.into(),
            ..Default::default()
        };
        assert_eq!(
            super::usable_completion(&reply),
            expected,
            "{text:?}, {finish:?}"
        );
    }
}
