use super::*;

#[test]
fn cancel_reaches_only_the_named_running_setup() {
    let first = begin("test-first").unwrap();
    let second = begin("test-second").unwrap();
    assert!(begin("test-first").is_err());
    assert!(cancel("test-first"));
    assert!(first.cancel.load(Ordering::Acquire));
    assert!(!second.cancel.load(Ordering::Acquire));
    drop(first);
    assert!(!cancel("test-first"));
    // A retry must not inherit the earlier cancellation.
    assert!(!begin("test-first").unwrap().cancel.load(Ordering::Acquire));
}
