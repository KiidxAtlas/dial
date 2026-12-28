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
    let saved: Vec<_> = fs::read_dir(cp.dir.join(SHELL_SNAPSHOT_DIR))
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
    assert!(!cp.dir.join(SHELL_SNAPSHOT_DIR).exists());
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
    assert!(
        !cp.dir.join(SHELL_SNAPSHOT_DIR).join("0").exists(),
        "not copied"
    );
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

    assert!(cp.begin_shell_command(false).unwrap());
    fx.write("a.txt", "first change");
    fx.write("new.txt", "created");
    assert_eq!(cp.finish_shell_command().unwrap(), ["a.txt", "new.txt"]);

    assert!(cp.begin_shell_command(false).unwrap());
    fx.write("a.txt", "a second, longer change");
    fs::remove_file(fx.path("b.txt")).unwrap();
    assert_eq!(
        cp.finish_shell_command().unwrap(),
        ["a.txt", "b.txt"],
        "a file changed again is reported again; an untouched earlier change is not"
    );

    assert!(cp.begin_shell_command(false).unwrap());
    fs::remove_file(fx.path("touched.txt")).unwrap();
    fx.write("touched.txt", "before");
    assert!(
        cp.finish_shell_command().unwrap().is_empty(),
        "rewriting identical bytes is not a change"
    );

    // Changed between commands: someone else's, so undo leaves it alone.
    fx.write("touched.txt", "edited elsewhere");
    assert!(cp.begin_shell_command(false).unwrap());
    assert!(cp.finish_shell_command().unwrap().is_empty());

    cp.rollback(1).unwrap();
    for name in ["a.txt", "b.txt"] {
        assert_eq!(fx.read(name).as_deref(), Some("before"), "{name}");
    }
    assert_eq!(fx.read("touched.txt").as_deref(), Some("edited elsewhere"));
    assert_eq!(fx.read("new.txt"), None);
}

/// Two sessions of one project, as two chats open side by side.
fn sessions(fx: &Fixture) -> (Checkpoints, Checkpoints) {
    let mine = fx.open();
    let theirs = Checkpoints::new(mine.dir.with_file_name("session-2"), fx.root()).unwrap();
    mine.begin_turn("mine").unwrap();
    theirs.begin_turn("theirs").unwrap();
    (mine, theirs)
}

/// One session's edit tool changing `rel`.
fn tool_edit(fx: &Fixture, cp: &Checkpoints, rel: &str, text: &str) {
    cp.before_write(&fx.path(rel)).unwrap();
    fx.write(rel, text);
    cp.settle_changes();
}

#[test]
fn another_sessions_edits_during_a_command_are_not_this_sessions() {
    let fx = Fixture::new();
    for name in [
        "mine.txt",
        "theirs.txt",
        "gone.txt",
        "unsettled.txt",
        "both.txt",
    ] {
        fx.write(name, "before");
    }
    let (mine, theirs) = sessions(&fx);
    covered(&mine);
    assert!(mine.begin_shell_command(false).unwrap());
    fx.write("mine.txt", "my script");
    tool_edit(&fx, &theirs, "theirs.txt", "their edit");
    tool_edit(&fx, &theirs, "made.txt", "their file");
    theirs.before_write(&fx.path("gone.txt")).unwrap();
    fs::remove_file(fx.path("gone.txt")).unwrap();
    theirs.settle_changes();
    // Their file, then changed by my command: mine as it now stands.
    tool_edit(&fx, &theirs, "both.txt", "their edit");
    fx.write("both.txt", "my formatter ran after");
    // Announced and written, but their call has not returned.
    theirs.before_write(&fx.path("unsettled.txt")).unwrap();
    fx.write("unsettled.txt", "their edit");
    assert_eq!(
        mine.finish_shell_command().unwrap(),
        ["both.txt", "mine.txt"]
    );
    assert_eq!(mine.changed_files(1), ["both.txt", "mine.txt"]);

    mine.rollback(1).unwrap();
    assert_eq!(fx.read("mine.txt").as_deref(), Some("before"));
    for name in ["theirs.txt", "unsettled.txt"] {
        assert_eq!(fx.read(name).as_deref(), Some("their edit"), "{name}");
    }
    assert_eq!(fx.read("made.txt").as_deref(), Some("their file"));
    assert_eq!(fx.read("gone.txt"), None);
}

#[test]
fn a_claim_that_changed_nothing_does_not_hide_a_change() {
    let fx = Fixture::new();
    fx.write("a.txt", "before");
    let (mine, theirs) = sessions(&fx);
    covered(&mine);
    assert!(mine.begin_shell_command(false).unwrap());
    fx.write("a.txt", "my script");
    theirs.before_write(&fx.path("a.txt")).unwrap();
    theirs.settle_changes();
    assert_eq!(mine.finish_shell_command().unwrap(), ["a.txt"]);
}

#[test]
fn an_earlier_claim_does_not_hide_a_command_that_restores_that_state() {
    let fx = Fixture::new();
    fx.write("a.txt", "before");
    let (mine, theirs) = sessions(&fx);
    tool_edit(&fx, &theirs, "a.txt", "their edit");
    fx.write("a.txt", "changed since");
    std::thread::sleep(std::time::Duration::from_millis(5));
    covered(&mine);
    assert!(mine.begin_shell_command(false).unwrap());
    fx.write("a.txt", "their edit");
    assert_eq!(mine.finish_shell_command().unwrap(), ["a.txt"]);
}

#[test]
fn a_change_seen_by_two_overlapping_commands_belongs_to_the_first_to_end() {
    let fx = Fixture::new();
    fx.write("a.txt", "before");
    let (build, script) = sessions(&fx);
    covered(&build);
    covered(&script);
    assert!(build.begin_shell_command(false).unwrap());
    assert!(script.begin_shell_command(false).unwrap());
    fx.write("a.txt", "scripted");
    assert_eq!(script.finish_shell_command().unwrap(), ["a.txt"]);
    assert!(build.finish_shell_command().unwrap().is_empty());
    assert!(build.changed_files(1).is_empty());
}

#[test]
fn a_command_is_compared_with_what_others_left_before_it() {
    let fx = Fixture::new();
    fx.write("a.txt", "before");
    fx.write("gone.txt", "before");
    let cp = fx.open();
    cp.begin_turn("shell").unwrap();
    covered(&cp);
    fx.write("a.txt", "an editor saved this");
    fx.write("new.txt", "an editor made this");
    fs::remove_file(fx.path("gone.txt")).unwrap();

    assert!(cp.begin_shell_command(false).unwrap());
    fx.write("a.txt", "my script");
    fx.write("new.txt", "my script too");
    fx.write("gone.txt", "my script made it again");
    assert_eq!(
        cp.finish_shell_command().unwrap(),
        ["a.txt", "gone.txt", "new.txt"]
    );
    cp.rollback(1).unwrap();
    assert_eq!(fx.read("a.txt").as_deref(), Some("an editor saved this"));
    assert_eq!(fx.read("new.txt").as_deref(), Some("an editor made this"));
    assert_eq!(fx.read("gone.txt"), None);
}

#[test]
fn background_work_keeps_its_changes_between_commands_but_not_claimed_ones() {
    let fx = Fixture::new();
    fx.write("a.txt", "before");
    fx.write("theirs.txt", "before");
    let (mine, theirs) = sessions(&fx);
    covered(&mine);
    fx.write("a.txt", "my background job");
    tool_edit(&fx, &theirs, "theirs.txt", "their edit");
    assert!(mine.begin_shell_command(true).unwrap());
    assert!(mine.finish_shell_command().unwrap().is_empty());
    assert_eq!(mine.changed_files(1), ["a.txt"]);
    fx.write("late.txt", "my background job");
    assert_eq!(mine.record_shell_changes().unwrap(), ["late.txt"]);
}

#[test]
fn undo_in_one_session_is_not_another_sessions_change() {
    let fx = Fixture::new();
    fx.write("a.txt", "before");
    let (mine, theirs) = sessions(&fx);
    tool_edit(&fx, &theirs, "a.txt", "their edit");
    covered(&mine);
    assert!(mine.begin_shell_command(false).unwrap());
    theirs.rollback(1).unwrap();
    assert_eq!(fx.read("a.txt").as_deref(), Some("before"));
    assert!(mine.finish_shell_command().unwrap().is_empty());
}

#[test]
fn turn_paths_are_attributed_by_comparison_or_else_by_claims() {
    let fx = Fixture::new();
    fx.write(".gitignore", "*.log\n");
    for name in ["mine.txt", "editor.txt", "theirs.txt", "gone.txt"] {
        fx.write(name, "before");
    }
    let started = SystemTime::now();
    let (mine, theirs) = sessions(&fx);
    covered(&mine);
    assert!(mine.begin_shell_command(false).unwrap());
    fx.write("mine.txt", "my script");
    fx.write("mine.log", "ignored, so not compared");
    tool_edit(&fx, &theirs, "theirs.txt", "their edit");
    mine.finish_shell_command().unwrap();
    fx.write("editor.txt", "saved after my command");
    fx.write("made.txt", "saved after my command");
    fs::remove_file(fx.path("gone.txt")).unwrap();

    let paths = [
        "editor.txt",
        "gone.txt",
        "made.txt",
        "mine.log",
        "mine.txt",
        "theirs.txt",
    ]
    .map(str::to_owned);
    let others = |all_compared| {
        mine.changed_by_others(1, started, all_compared, &paths)
            .into_iter()
            .collect::<Vec<_>>()
    };
    assert_eq!(
        others(true),
        ["editor.txt", "gone.txt", "made.txt", "theirs.txt"]
    );
    // A command without a pre-image may have made any of the unclaimed changes.
    assert_eq!(others(false), ["theirs.txt"]);
}
