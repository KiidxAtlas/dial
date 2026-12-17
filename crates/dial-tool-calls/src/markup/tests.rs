use super::*;
use crate::ToolDialect;

fn dialect_healer() -> Healer {
    Healer::for_dialect(Some(ToolDialect::Qwen3))
}

#[test]
fn only_the_first_tag_of_a_dialect_reply_can_be_an_orphan_close() {
    // Without a selected dialect the tag is dropped and the text stays visible, as before.
    assert_eq!(
        rewrite("plan</think>Answer"),
        ("planAnswer".to_owned(), String::new())
    );
    for (text, visible, reasoning) in [
        ("plan</think>Answer", "Answer", "plan"),
        ("plan</thinking> Answer", " Answer", "plan"),
        ("<think>a</think>b</think>c", "bc", "a"),
        ("</think>Answer", "Answer", ""),
    ] {
        assert_eq!(
            dialect_healer().rewrite(text),
            (visible.to_owned(), reasoning.to_owned()),
            "{text}"
        );
    }
}
