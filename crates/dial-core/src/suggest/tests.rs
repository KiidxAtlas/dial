use super::*;

#[test]
fn distance_counts_edits_and_adjacent_transpositions() {
    for (a, b, expected) in [
        ("", "", 0),
        ("", "abc", 3),
        ("abc", "", 3),
        ("same", "same", 0),
        ("kitten", "sitting", 3),
        ("modles", "models", 1),
        ("sesions", "sessions", 1),
        ("ab", "ba", 1),
        // Alignment is restricted: a transposed pair is not edited again.
        ("ca", "abc", 3),
        ("é", "e", 1),
    ] {
        assert_eq!(edit_distance(a, b), expected, "{a:?} -> {b:?}");
        assert_eq!(edit_distance(b, a), expected, "{b:?} -> {a:?}");
    }
}

#[test]
fn closest_respects_the_limit_case_and_stable_ties() {
    let names = ["openai", "anthropic", "xai-oauth"];
    assert_eq!(closest("OpenIA", names, 2), Some("openai"));
    assert_eq!(closest("antropic", names, 2), Some("anthropic"));
    assert_eq!(closest("nope", names, 2), None);
    assert_eq!(closest("cat", ["hat", "bat"], 1), Some("bat"));
    assert_eq!(closest("cat", ["bat", "hat"], 1), Some("bat"));
    assert_eq!(closest("modle", ["mode", "model"], 2), Some("model"));
    assert_eq!(closest("x", [], 3), None);
}
