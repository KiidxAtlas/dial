use super::*;

#[test]
fn stored_message_text_keeps_only_text_parts_in_order() {
    use serde_json::json;
    for (content, expected) in [
        (json!(" raw\n"), " raw\n"),
        (
            json!([{"text":"é"}, {"image_url":"ignored"}, {"text":""}, null, {"text":3}, {"text":"end"}]),
            "é\n\nend",
        ),
        (json!({"text":"not a content array"}), ""),
        (Value::Null, ""),
    ] {
        assert_eq!(content_text(&content), expected);
        let message = json!({"content":content, "dial_turn_draft":{"original":"typed"}});
        assert_eq!(message_text(&message), expected);
    }
    assert_eq!(message_text(&json!({})), "");
}

#[test]
fn truncate_bytes_respects_utf8_boundaries() {
    assert_eq!(truncate_bytes("hello", 10), "hello");
    assert_eq!(truncate_bytes("hello", 3), "hel");
    assert_eq!(truncate_bytes("aé😀", 2), "a");
    assert_eq!(truncate_bytes("aé😀", 3), "aé");
    assert_eq!(truncate_bytes("aé😀", 6), "aé");
    assert_eq!(truncate_bytes("aé😀", 7), "aé😀");
}

#[test]
fn tail_bytes_respects_utf8_boundaries() {
    for (budget, expected) in ["", "", "", "", "😀", "😀", "é😀", "aé😀", "aé😀"]
        .into_iter()
        .enumerate()
    {
        assert_eq!(tail_bytes("aé😀", budget), expected, "budget {budget}");
    }
}

#[test]
fn truncate_bytes_with_and_clip_bytes_to() {
    assert_eq!(truncate_bytes_with("hello", 5, "…"), "hello");
    assert_eq!(
        truncate_bytes_with("hello world", 5, " [cut]"),
        "hello [cut]"
    );
    assert_eq!(clip_bytes_to("hello world", 8, "..."), "hello...");
    assert_eq!(clip_bytes_to("hello", 5, "..."), "hello");
    assert_eq!(clip_bytes_to("hello", 2, "..."), "..");
}

#[test]
fn char_truncation_and_clipping() {
    assert_eq!(take_chars("aé😀z", 3), "aé😀");
    assert_eq!(truncate_chars("aé😀z", 4), "aé😀z");
    assert_eq!(truncate_chars("aé😀z", 3), "aé😀…");
    assert_eq!(truncate_chars_with("abcdef", 3, "..."), "abc...");
    assert_eq!(clip_chars_to("abcdef", 6, "…"), "abcdef");
    assert_eq!(clip_chars_to("abcdef", 4, "…"), "abc…");
    assert_eq!(clip_chars_to("abcdef", 2, "..."), "..");
}

#[test]
fn single_line_folding_and_whitespace_collapse() {
    assert_eq!(fold_line_breaks("  a\r\nb\rc\nd  "), "a b c d");
    assert_eq!(collapse_whitespace("  a\t\n  b   c "), "a b c");
    assert_eq!(clip_single_line("  hello\r\nworld  ", 5), "hello…");
}

#[test]
fn clip_middle_bytes_keeps_head_and_tail_on_char_boundaries() {
    let text = "0123456789abcdef";
    let clipped = clip_middle_bytes(text, 8, 3, |n| format!("[+{n}]"));
    assert_eq!(clipped, "012[+8]bcdef");

    let utf8 = "😀😀😀😀😀";
    let clipped = clip_middle_bytes(utf8, 10, 5, |n| format!("[{n}]"));
    assert!(clipped.starts_with('😀'));
    assert!(clipped.ends_with('😀'));
}

#[test]
fn estimate_tokens_from_bytes_rounds_up_by_four() {
    assert_eq!(estimate_tokens_from_bytes(0), 0);
    assert_eq!(estimate_tokens_from_bytes(1), 1);
    assert_eq!(estimate_tokens_from_bytes(4), 1);
    assert_eq!(estimate_tokens_from_bytes(5), 2);
}
