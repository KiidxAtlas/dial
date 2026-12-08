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
