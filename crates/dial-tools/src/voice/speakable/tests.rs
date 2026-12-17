use super::*;
#[test]
fn removes_code_and_markdown() {
    assert_eq!(
        speakable("Hello **world**. `code`\n```rs\nignored()\n```", 200),
        "Hello world. code"
    );
}

#[test]
fn keeps_identifiers_and_unclosed_brackets() {
    assert_eq!(
        speakable("call my_fn_name() and 2*3", 200),
        "call my_fn_name() and 2*3"
    );
    assert_eq!(
        speakable("see [note here\nnext line", 200),
        "see [note here next line"
    );
    assert_eq!(
        speakable("a [link](https://x.y) and ![img](p.png) end", 200),
        "a link and  end"
    );
}

#[test]
fn verification_rejection_reads_only_the_candidate() {
    let reply = "## Read tool\n\n1. Updated **the description** in [the docs](https://example.com).\n~~~text\nduplicate Markdown source\n~~~\n- Kept `snake_case`.";
    for status in ["Incomplete", "Blocked"] {
        let report = format!(
            "{status}: focused checks failed and have not passed since. Blocking checks: cargo check. First error: error[E0433]: cannot find type `DataType`.\n\n{reply}"
        );
        let expected = "Read tool Updated the description in the docs. Kept snake_case.";
        assert_eq!(speakable(&report, expected.chars().count()), expected);
        assert_eq!(speakable(reply, 4000), expected);
    }
}

#[test]
fn explicit_blockers_and_intentional_repetition_still_speak() {
    assert_eq!(
        speakable(
            "Blocked: the focused checks failed.\n\nTry again.\n\nTry again.",
            200
        ),
        "Blocked: the focused checks failed. Try again. Try again."
    );
}

#[test]
fn developer_pronunciation_only_changes_synthesis_text() {
    for (reply, expected) in [
        (
            "Use the CLI, API and JSON.",
            "Use the C L I, A P I and Jason.",
        ),
        (
            "Check src/voice_stream.rs:42.",
            "Check voice stream dot R S line 42.",
        ),
        (r"Edit C:\src\main.ts:7!", "Edit main dot T S line 7!"),
        (
            "Check src/auth.rs:12-18 in CI.",
            "Check auth dot R S lines 12 through 18 in C I.",
        ),
        (
            "The GPU SDK reads UTF-8.",
            "The G P U S D K reads U T F eight.",
        ),
        (
            "Run cargo test --all-targets.",
            "Run cargo test dash dash all targets.",
        ),
        (
            "Use --config=src/my-file.json.",
            "Use dash dash config=src/my-file.json.",
        ),
        ("See https://example.org/docs?q=1.", "See link."),
        ("Use snake_case with v1.2.3.", "Use snake case with v1.2.3."),
        (
            "Rapid APIary: 2*3, 3.5 and café.",
            "Rapid APIary: 2*3, 3.5 and café.",
        ),
    ] {
        let visible = speakable(reply, 200);
        assert_eq!(visible, reply);
        assert_eq!(pronunciation(&visible, 200), expected);
    }
}

#[test]
fn bounded_clips_finish_at_a_pause_or_word_not_a_filename_dot() {
    for (text, limit, expected) in [
        ("It works. Now, consider this.", 16, "It works."),
        ("It works, but consider this.", 16, "It works,"),
        ("Check main.rs before merging.", 18, "Check main.rs"),
        ("Try v1.2.3 before merging.", 13, "Try v1.2.3"),
        ("Café déjà terminé", 11, "Café déjà"),
        ("日本語", 2, "日本"),
        ("Hello", 0, ""),
    ] {
        assert_eq!(speakable(text, limit), expected, "{text}");
    }
    assert_eq!(pronunciation("API is down.", 12), "API is down.");
}

#[test]
fn phrases_keep_short_replies_and_technical_terms_intact() {
    for text in ["Yes. Try again.", &"unbroken".repeat(60)] {
        assert_eq!(speech_phrases(text), [text]);
    }
    let opening = "When checking the build, I asked Dr. Smith about v1.2.3 and src/lib.rs:40. ";
    let text = format!("{opening}{}", "Café déjà terminé. ".repeat(35));
    let parts = speech_phrases(&text);
    assert_eq!(parts[0], opening);
    assert_eq!(parts.concat(), text);
    assert!(parts.len() > 2 && parts.len() < 7);
    assert!(parts.iter().all(|p| p.ends_with(". ")));
}
