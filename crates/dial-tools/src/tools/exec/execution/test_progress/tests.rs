use super::TestProgress;

#[test]
fn totals_follow_results_across_binaries_and_split_chunks() {
    let mut progress = TestProgress::default();
    assert_eq!(progress.feed(b"   Compiling server\ntest a ... ok\n"), None);
    assert_eq!(
        progress.feed(b"\nrunning 3 tests\ntest a ... o"),
        None,
        "a total alone is not progress"
    );
    assert_eq!(
        progress.feed(b"k\n").as_deref(),
        Some("1 of 3 tests passed")
    );
    assert_eq!(
        progress
            .feed(b"test b ... FAILED\ntest c ... ignored, slow\n")
            .as_deref(),
        Some("1 of 3 tests passed, 1 failed, 1 skipped")
    );
    assert_eq!(progress.feed(b"test result: FAILED. 1 passed\n"), None);
    assert_eq!(
        progress
            .feed(b"running 1 test\n\x1b[0mtest d ... \x1b[32mok\x1b[0m\n")
            .as_deref(),
        Some("2 of 4 tests passed, 1 failed, 1 skipped")
    );
}
