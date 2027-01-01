use super::*;

#[test]
fn follows_only_targets_it_can_name_without_a_shell() {
    let root = Path::new("/w");
    let cwd = root.join("sub");
    let scratch = root.join(crate::workspace_copy::SCRATCH_DIR);
    let cases = [
        ("cargo test > log 2>&1", vec![(cwd.join("log"), false)]),
        (
            "cargo test &>> \"$TMPDIR/bg.log\"",
            vec![(scratch.join("bg.log"), true)],
        ),
        ("make 2> '/tmp/a b'", vec![("/tmp/a b".into(), false)]),
        ("echo 'a > b'; x >/dev/null; y > \"$L\"; z >&2", vec![]),
    ];
    for (command, expected) in cases {
        assert_eq!(targets(command, &cwd, root), expected, "{command}");
    }
}

#[test]
fn reports_new_failures_written_to_the_target_after_the_job_started() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log");
    std::fs::write(&log, "test a ... FAILED\n").unwrap();
    let mut redirects = Redirects::new("run > log", dir.path(), dir.path(), Duration::ZERO);
    redirects.since = SystemTime::now() + Duration::from_secs(3600);
    assert_eq!(redirects.poll(|_| {}), Vec::<String>::new(), "stale file");
    redirects.since = SystemTime::UNIX_EPOCH;

    redirects.last = None;
    std::fs::write(&log, "test b ... ok\ntest c ... FAILED\n").unwrap();
    let mut lines = Vec::new();
    let found = redirects.poll(|line| lines.push(line.to_owned()));
    assert_eq!(lines, ["test b ... ok", "test c ... FAILED"]);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].starts_with("test c ... FAILED (in "), "{found:?}");

    redirects.last = None;
    assert!(redirects.poll(|_| {}).is_empty(), "repeated");
}
