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

#[test]
fn node_results_count_once_and_ignore_other_tools_check_marks() {
    let mut progress = TestProgress::default();
    assert_eq!(progress.feed("✔ Built in 3s\n".as_bytes()), None);
    assert_eq!(
        progress.feed("✔ a (0.2ms)\n".as_bytes()).as_deref(),
        Some("1 test passed")
    );
    let run = "  ✔ nested (12.5ms)\n✖ b (0.07ms)\n﹣ c (0.02ms) # SKIP\nℹ tests 4\n\n✖ failing tests:\n\n✖ b (0.07ms)\n";
    assert_eq!(
        progress.feed(run.as_bytes()).as_deref(),
        Some("2 tests passed, 1 failed, 1 skipped")
    );
    assert_eq!(
        progress
            .feed("✔ next run (1ms)\n✖ d (1ms)\n".as_bytes())
            .as_deref(),
        Some("3 tests passed, 2 failed, 1 skipped")
    );
}
