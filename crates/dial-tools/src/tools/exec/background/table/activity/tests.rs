use super::super::Ring;

#[test]
fn phases_and_ephemeral_blocks_follow_split_pipe_writes() {
    let mut ring = Ring::new(128);
    for (text, expected) in [
        (
            "Blocking waiting for file lock on private\n",
            "possible build lock",
        ),
        ("   \x1b[32mCompiling\x1b[0m private v0.1.0\n", "compiling"),
        (
            "Building [> ] 1/9: private\rBuilding [=> ] 2/9: private",
            "building 2/9",
        ),
        ("\nrunning 3 tests\ntest private ... ok\n", "testing 1/3"),
        ("test private ... FAILED\n", "testing 2/3"),
        ("npm http fetch GET private\n", "fetching dependencies"),
        ("Ok to proceed? (y) ", "possible input prompt"),
        ("yes\nmore output\n", "fetching dependencies"),
        ("PASS private.ts\n", "testing"),
        ("collected 4 items\n", "testing 0/4"),
        ("private.py .F [ 50%]\n", "testing 50%"),
    ] {
        for byte in text.as_bytes() {
            ring.push(std::slice::from_ref(byte));
        }
        assert_eq!(ring.activity().as_deref(), Some(expected), "{text:?}");
        assert_eq!(ring.cursor, 0);
    }
}

#[test]
fn failures_outlive_display_eviction_without_echoing_child_text() {
    let mut ring = Ring::new(32);
    ring.push(b"warning: private\nBlocking waiting for file lock on private\n");
    assert_eq!(ring.diagnostics(), None);
    ring.push(b"error[E1234]: private\nprivate.ts(1,1): error TS123: private\nFAILED private.py::private\n");
    ring.push(&b"noise\n".repeat(50_000));
    ring.push(b"npm error Missing script: private");
    ring.cursor = ring.total;
    ring.reached_eof = true;
    assert_eq!(
        ring.diagnostics().as_deref(),
        Some(
            "compiler error ×2 (line 3); test failure ×1 (line 5); missing script ×1 (line 50006)"
        )
    );
    assert_eq!(ring.cursor, ring.total);
}

#[test]
fn failed_suite_counts_mark_scan_limit_and_skip_unscanned_output() {
    let mut ring = Ring::new(32);
    ring.push(b"test result: FAILED. 2 passed; 1 failed; 0 ignored\n");
    ring.push(&b"\n".repeat(100_000));
    ring.push(b"FAILED private\n");
    ring.reached_eof = true;
    assert_eq!(
        ring.diagnostics().as_deref(),
        Some("2 passed, 1 failed, 0 ignored (line 1); partial")
    );
}
