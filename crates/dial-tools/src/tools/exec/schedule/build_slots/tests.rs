use super::*;

#[test]
fn builds_are_recognised_through_wrappers_pipelines_and_other_tools() {
    for (script, expected) in [
        ("cargo test -p x", Some(Build::Visible)),
        ("cargo +nightly build", Some(Build::Visible)),
        (
            "set -o pipefail; CARGO_TARGET_DIR=/t timeout 60 cargo clippy 2>&1 | grep error",
            Some(Build::Visible),
        ),
        ("bash -c 'cd x && make lint'", Some(Build::Visible)),
        ("cmake --build out", Some(Build::Visible)),
        ("go test ./...", Some(Build::Visible)),
        ("./gradlew assemble", Some(Build::Opaque)),
        ("npm run build", Some(Build::Opaque)),
        ("npm run build && cargo build", Some(Build::Visible)),
        ("cargo fmt --check", None),
        ("cargo build --help", None),
        ("echo cargo build", None),
        ("grep -rn 'cargo build' docs", None),
        ("cmake -S . -B out", None),
        ("npm test", None),
        ("git status", None),
    ] {
        assert_eq!(classify(script), expected, "{script}");
    }
}

#[test]
fn slots_are_shared_through_the_directory_and_freed_on_drop() {
    let dir = tempfile::tempdir().unwrap();
    // Two owners stand in for two sessions: each opens the lock files for itself.
    let (one, two) = (Slots::new(dir.path(), 2), Slots::new(dir.path(), 2));
    let first = one.try_take().unwrap().expect("a free slot");
    let _second = two.try_take().unwrap().expect("a second free slot");
    assert!(one.try_take().unwrap().is_none());
    assert!(two.try_take().unwrap().is_none());
    drop(first);
    assert!(two.try_take().unwrap().is_some());
}

#[test]
fn the_automatic_limit_follows_the_scarcer_resource() {
    const GIB: u64 = 1 << 30;
    for (cpus, memory, expected) in [
        (18, Some(48 * GIB), 3),
        (18, Some(16 * GIB), 1),
        (4, Some(64 * GIB), 1),
        (12, None, 2),
        (128, Some(1024 * GIB), MAX_AUTOMATIC),
    ] {
        assert_eq!(automatic_limit(cpus, memory), expected, "{cpus} {memory:?}");
    }
}
