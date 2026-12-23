use super::super::tests::Fixture;
use super::*;

fn covered(cp: &Checkpoints) -> usize {
    match cp.snapshot_for_shell() {
        ShellCoverage::Covered { files } => files,
        ShellCoverage::Unavailable(reason) => panic!("no pre-image: {reason}"),
    }
}

#[test]
fn shell_changes_become_entries_that_rollback_restores() {
    let fx = Fixture::new();
    fx.write("keep.txt", "keep");
    fx.write("src/edit.txt", "before");
    fx.write("gone.db-wal", "frames");
    let cp = fx.open();
    let turn = cp.begin_turn("shell").unwrap();
    assert_eq!(covered(&cp), 3);

    fx.write("src/edit.txt", "after, and longer");
    fs::remove_file(fx.path("gone.db-wal")).unwrap();
    fx.write("made/new.txt", "created");
    let mut recorded = cp.record_shell_changes().unwrap();
    recorded.sort();
    let expected = ["gone.db-wal", "made/new.txt", "src/edit.txt"].map(Path::new);
    for paths in [recorded, cp.changed_files(turn)] {
        assert_eq!(paths.iter().map(Path::new).collect::<Vec<_>>(), expected);
    }
    assert!(
        cp.record_shell_changes().unwrap().is_empty(),
        "a recorded path is not recorded twice"
    );

    let report = cp.rollback(1).unwrap();
    assert!(report.warnings.is_empty(), "{report:?}");
    assert_eq!(fx.read("src/edit.txt").as_deref(), Some("before"));
    assert_eq!(fx.read("gone.db-wal").as_deref(), Some("frames"));
    assert_eq!(fx.read("made/new.txt"), None);
    assert!(
        !fx.path("made").exists(),
        "the created directory is removed"
    );
    assert_eq!(fx.read("keep.txt").as_deref(), Some("keep"));
}

#[test]
fn same_length_rewrite_is_detected_and_identical_rewrite_is_not() {
    let fx = Fixture::new();
    fx.write("a.txt", "aaaa");
    fx.write("b.txt", "bbbb");
    let cp = fx.open();
    cp.begin_turn("shell").unwrap();
    covered(&cp);
    // `sed -i` style replacement with the same length, and a rewrite of identical bytes.
    fs::remove_file(fx.path("a.txt")).unwrap();
    fx.write("a.txt", "AAAA");
    fs::remove_file(fx.path("b.txt")).unwrap();
    fx.write("b.txt", "bbbb");
    assert_eq!(cp.record_shell_changes().unwrap(), ["a.txt"]);
}

#[test]
fn timestamp_preserving_rewrite_is_detected_and_identical_rewrite_is_not() {
    let fx = Fixture::new();
    fx.write("a.txt", "aaaa");
    fx.write("b.txt", "bbbb");
    let cp = fx.open();
    cp.begin_turn("shell").unwrap();
    covered(&cp);
    for (name, bytes) in [("a.txt", "AAAA"), ("b.txt", "bbbb")] {
        let path = fx.path(name);
        let modified = fs::metadata(&path).unwrap().modified().unwrap();
        fx.write(name, bytes);
        fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(modified)
            .unwrap();
    }
    assert_eq!(cp.record_shell_changes().unwrap(), ["a.txt"]);
    assert!(cp.rollback(1).unwrap().warnings.is_empty());
    assert_eq!(fx.read("a.txt").as_deref(), Some("aaaa"));
}

#[test]
fn tool_edits_keep_their_own_pre_image() {
    let fx = Fixture::new();
    fx.write("a.txt", "original");
    let cp = fx.open();
    cp.begin_turn("mixed").unwrap();
    // The tool edit precedes the pre-image, which therefore holds the edited content.
    cp.before_write(&fx.path("a.txt")).unwrap();
    fx.write("a.txt", "tool edit");
    covered(&cp);
    fx.write("a.txt", "shell edit on top");
    cp.before_write(&fx.path("b.txt")).unwrap();
    fx.write("b.txt", "tool created");
    assert!(cp.record_shell_changes().unwrap().is_empty());
    cp.rollback(1).unwrap();
    assert_eq!(fx.read("a.txt").as_deref(), Some("original"));
    assert_eq!(fx.read("b.txt"), None);
}

#[test]
fn ignored_dependency_and_secret_paths_are_not_covered() {
    let fx = Fixture::new();
    fx.write(".gitignore", "*.log\n");
    fx.write("src/lib.rs", "code");
    fx.write("debug.log", "noise");
    fx.write("node_modules/pkg/index.js", "dep");
    fx.write(".env", "TOKEN=secret");
    fx.write(".git/HEAD", "ref");
    let cp = fx.open();
    cp.begin_turn("shell").unwrap();
    assert_eq!(covered(&cp), 2, ".gitignore and src/lib.rs");
    fx.write("debug.log", "more noise");
    fx.write("node_modules/pkg/index.js", "changed");
    fx.write(".env", "TOKEN=other");
    fx.write("target/out.o", "object");
    assert!(cp.record_shell_changes().unwrap().is_empty());
    let saved: Vec<_> = fs::read_dir(cp.dir.join(STORE))
        .unwrap()
        .map(|entry| fs::read(entry.unwrap().path()).unwrap())
        .collect();
    assert!(saved.iter().all(|bytes| bytes != b"TOKEN=secret"));
}

#[test]
fn pre_image_is_per_turn_and_absent_without_one() {
    let fx = Fixture::new();
    fx.write("a.txt", "one");
    let cp = fx.open();
    assert_eq!(
        cp.snapshot_for_shell(),
        ShellCoverage::Unavailable("no checkpoint turn is active".into())
    );
    cp.begin_turn("first").unwrap();
    covered(&cp);
    fx.write("a.txt", "two");
    // The first turn ends without a comparison; the next turn must not inherit its pre-image.
    let second = cp.begin_turn("second").unwrap();
    assert!(!cp.dir.join(STORE).exists());
    assert!(cp.record_shell_changes().unwrap().is_empty());
    covered(&cp);
    fx.write("a.txt", "three");
    assert_eq!(cp.record_shell_changes().unwrap(), ["a.txt"]);
    assert_eq!(
        cp.turn_versions(second).unwrap()[0].before.as_deref(),
        Some(&b"two"[..])
    );
}

#[test]
fn oversized_file_is_listed_as_skipped_not_restored() {
    let fx = Fixture::new();
    let big = fx.path("big.bin");
    fs::File::create(&big)
        .unwrap()
        .set_len(MAX_FILE_BYTES + 1)
        .unwrap();
    let cp = fx.open();
    let turn = cp.begin_turn("shell").unwrap();
    covered(&cp);
    assert!(!cp.dir.join(STORE).join("0").exists(), "not copied");
    fs::write(&big, "truncated").unwrap();
    assert_eq!(cp.record_shell_changes().unwrap(), ["big.bin"]);
    assert_eq!(cp.changed_files(turn), ["big.bin"]);
    let report = cp.rollback(1).unwrap();
    assert!(
        report.unrestorable.iter().any(|w| w.contains("too large")),
        "{report:?}"
    );
    assert!(report.warnings.is_empty(), "{report:?}");
}

#[cfg(unix)]
#[test]
fn mode_change_is_restored_and_symlinks_are_left_alone() {
    use std::os::unix::fs::PermissionsExt;
    let fx = Fixture::new();
    fx.write("run.sh", "#!/bin/sh\n");
    fx.write("real.txt", "real");
    std::os::unix::fs::symlink(fx.path("real.txt"), fx.path("link.txt")).unwrap();
    fs::set_permissions(fx.path("run.sh"), fs::Permissions::from_mode(0o644)).unwrap();
    let cp = fx.open();
    cp.begin_turn("shell").unwrap();
    assert_eq!(covered(&cp), 2);
    fs::set_permissions(fx.path("run.sh"), fs::Permissions::from_mode(0o755)).unwrap();
    fs::remove_file(fx.path("link.txt")).unwrap();
    assert_eq!(cp.record_shell_changes().unwrap(), ["run.sh"]);
    cp.rollback(1).unwrap();
    let mode = fs::metadata(fx.path("run.sh"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o644);
}

#[test]
fn each_shell_command_reports_only_the_files_it_changed() {
    let fx = Fixture::new();
    for name in ["a.txt", "b.txt", "touched.txt"] {
        fx.write(name, "before");
    }
    let cp = fx.open();
    cp.begin_turn("shell").unwrap();
    covered(&cp);

    cp.begin_shell_command().unwrap();
    fx.write("a.txt", "first change");
    fx.write("new.txt", "created");
    assert_eq!(cp.finish_shell_command().unwrap(), ["a.txt", "new.txt"]);

    cp.begin_shell_command().unwrap();
    fx.write("a.txt", "a second, longer change");
    fs::remove_file(fx.path("b.txt")).unwrap();
    assert_eq!(
        cp.finish_shell_command().unwrap(),
        ["a.txt", "b.txt"],
        "a file changed again is reported again; an untouched earlier change is not"
    );

    cp.begin_shell_command().unwrap();
    fs::remove_file(fx.path("touched.txt")).unwrap();
    fx.write("touched.txt", "before");
    assert!(
        cp.finish_shell_command().unwrap().is_empty(),
        "rewriting identical bytes is not a change"
    );

    // Changed between commands: recorded for undo, but not this command's doing.
    fx.write("touched.txt", "edited elsewhere");
    cp.begin_shell_command().unwrap();
    assert!(cp.finish_shell_command().unwrap().is_empty());

    cp.rollback(1).unwrap();
    for name in ["a.txt", "b.txt", "touched.txt"] {
        assert_eq!(fx.read(name).as_deref(), Some("before"), "{name}");
    }
    assert_eq!(fx.read("new.txt"), None);
}
