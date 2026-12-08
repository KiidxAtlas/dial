use super::*;

#[test]
fn prefix_keeps_a_compact_sentence_bounded_digest() {
    let mut prefix = Prefix::default();
    prefix.record("First, inspect Cargo.lock to find which workspace crates share version 0.4.2. Second, anchor the replacement regex on package header boundaries so third-party crates like getrandom are never matched. ");
    prefix.record(&"Repeating filler sentence over and over. ".repeat(30));
    let digest = prefix.digest().expect("digest captured");
    assert!(digest.len() <= PREFIX_MAX_BYTES);
    assert!(digest.contains("First, inspect Cargo.lock"));
    assert!(digest.ends_with('.'));
}

#[test]
fn short_prefix_has_no_digest() {
    let mut prefix = Prefix::default();
    prefix.record("Too short to carry.");
    assert!(prefix.digest().is_none());
}
