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

fn framing() -> ReasoningFraming {
    ReasoningFraming {
        open: "<|channel>thought".into(),
        close: "<channel|>".into(),
        label: Some("thought\n".into()),
    }
}

/// Every two-way split of `text` plus one character at a time must agree with the whole reply.
fn assert_every_split(healer: impl Fn() -> Healer, text: &str, visible: &str, reasoning: &str) {
    let feed = |parts: Vec<&str>| {
        let (seen, thought) = (
            std::cell::RefCell::new(String::new()),
            std::cell::RefCell::new(String::new()),
        );
        let mut on_visible = |part: &str| {
            seen.borrow_mut().push_str(part);
            true
        };
        let mut on_reasoning = |part: &str| {
            thought.borrow_mut().push_str(part);
            true
        };
        let mut healer = healer();
        for part in &parts {
            assert!(healer.push(part, &mut on_visible, &mut on_reasoning));
        }
        assert!(healer.finish(&mut on_visible, &mut on_reasoning));
        (seen.take(), thought.take())
    };
    let expected = (visible.to_owned(), reasoning.to_owned());
    for (at, _) in text.char_indices() {
        assert_eq!(
            feed(vec![&text[..at], &text[at..]]),
            expected,
            "{text:?} split at {at}"
        );
    }
    let characters = text.split("").filter(|part| !part.is_empty()).collect();
    assert_eq!(feed(characters), expected, "{text:?} by character");
}

#[test]
fn model_framing_is_removed_only_at_the_start_of_a_reply() {
    for (text, visible, reasoning) in [
        // The whole block leaked, or only its label after the server dropped the special tokens.
        (
            "<|channel>thought\nplan\n<channel|>Answer",
            "Answer",
            "\nplan\n",
        ),
        ("<|channel>thought\n<channel|>Answer", "Answer", "\n"),
        (
            "<|channel>thought\nunfinished <chan",
            "",
            "\nunfinished <chan",
        ),
        ("thought\nAnswer", "Answer", ""),
        ("thought\n<channel|>Answer", "Answer", ""),
        ("thought\n", "", ""),
        // Near misses stay exactly as written.
        ("thought", "thought", ""),
        ("thoughtful answer", "thoughtful answer", ""),
        ("thought about it\nyes", "thought about it\nyes", ""),
        ("Thought\nAnswer", "Thought\nAnswer", ""),
        (" thought\nAnswer", " thought\nAnswer", ""),
        ("A thought\nB", "A thought\nB", ""),
        ("thought\nthought\nB", "thought\nB", ""),
        (
            "See <|channel>thought\nx<channel|>",
            "See <|channel>thought\nx<channel|>",
            "",
        ),
        ("<|channel>other", "<|channel>other", ""),
        // The built-in tags still work.
        ("<think>plan</think>Answer", "Answer", "plan"),
        ("thought\n<think>plan</think>Answer", "Answer", "plan"),
    ] {
        let healer = || Healer::default().with_framing(Some(framing()));
        assert_every_split(healer, text, visible, reasoning);
        let healer = || dialect_healer().with_framing(Some(framing()));
        assert_every_split(healer, text, visible, reasoning);
    }
}

#[test]
fn a_call_after_the_framing_stays_opaque() {
    let call = "<tool_call>\n{\"name\": \"read\", \"arguments\": {\"path\": \"<think>a</think>\"}}\n</tool_call>";
    for opening in ["thought\n", "<|channel>thought<channel|>"] {
        assert_every_split(
            || dialect_healer().with_framing(Some(framing())),
            &format!("{opening}{call}"),
            call,
            "",
        );
    }
}

#[test]
fn without_usable_framing_nothing_changes() {
    let empty = ReasoningFraming {
        open: String::new(),
        close: String::new(),
        label: Some("thought\n".into()),
    };
    for framing in [None, Some(empty)] {
        assert_eq!(
            Healer::default()
                .with_framing(framing)
                .rewrite("thought\nAnswer"),
            ("thought\nAnswer".to_owned(), String::new())
        );
    }
}
