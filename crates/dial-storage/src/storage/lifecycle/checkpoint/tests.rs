use super::*;

pub(super) struct Fixture {
    _state: tempfile::TempDir,
    project: tempfile::TempDir,
    dir: PathBuf,
}

impl Fixture {
    pub(super) fn new() -> Self {
        let state = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let dir = state.path().join("session-1");
        Self {
            _state: state,
            project,
            dir,
        }
    }
    pub(super) fn root(&self) -> PathBuf {
        fs::canonicalize(self.project.path()).unwrap()
    }
    pub(super) fn open(&self) -> Checkpoints {
        Checkpoints::new(self.dir.clone(), self.root()).unwrap()
    }
    pub(super) fn path(&self, rel: &str) -> PathBuf {
        self.root().join(rel)
    }
    pub(super) fn write(&self, rel: &str, text: &str) {
        let p = self.path(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }
    pub(super) fn read(&self, rel: &str) -> Option<String> {
        fs::read_to_string(self.path(rel)).ok()
    }
}
#[test]
fn sealed_review_requires_session_and_unchanged_journaled_content_after_reopen() {
    let f = Fixture::new();
    let cp = f.open();
    let t = cp.begin_conversation_turn("edit", "s").unwrap();
    f.write("a", "before");
    cp.before_write(&f.path("a")).unwrap();
    f.write("a", "after");
    cp.settle_changes();
    assert!(!cp.conversation_diff("s", t, "a").unwrap().2);
    assert_eq!(cp.conversation_matches("s", t, &["a"]), [None]);
    cp.seal_review(t).unwrap();
    drop(cp);
    let cp = f.open();
    assert!(cp.conversation_diff("s", t, "a").unwrap().2);
    assert_eq!(cp.conversation_matches("s", t, &["a"]), [Some(true)]);
    assert_eq!(cp.conversation_matches("other", t, &["a"]), [None]);
    assert!(cp.conversation_diff("other", t, "a").is_err());
    f.write("a", "later user work");
    assert!(!cp.conversation_diff("s", t, "a").unwrap().2);
    assert_eq!(cp.conversation_matches("s", t, &["a"]), [Some(false)]);
    #[cfg(unix)]
    {
        f.write("outside", "after");
        fs::remove_file(f.path("a")).unwrap();
        std::os::unix::fs::symlink(f.path("outside"), f.path("a")).unwrap();
        assert_eq!(cp.conversation_matches("s", t, &["a"]), [None]);
    }
}

#[test]
fn sealed_review_never_crosses_an_unjournaled_edit_after_a_noop() {
    let f = Fixture::new();
    let cp = f.open();
    let t = cp.begin_conversation_turn("edit", "s").unwrap();
    f.write("a", "original");
    cp.before_write(&f.path("a")).unwrap();
    cp.settle_changes();
    f.write("a", "user edit");
    cp.before_write(&f.path("a")).unwrap();
    f.write("a", "user edit plus Dial");
    cp.settle_changes();
    cp.seal_review(t).unwrap();
    assert!(!cp.conversation_diff("s", t, "a").unwrap().2);
}

#[test]
fn changed_paths_are_relative_and_scoped_to_their_turn() {
    let fixture = Fixture::new();
    let checkpoint = fixture.open();
    fixture.write("src/lib.rs", "before");
    let first = checkpoint.begin_turn("edit").unwrap();
    checkpoint
        .before_write(&fixture.path("src/lib.rs"))
        .unwrap();
    assert_eq!(checkpoint.changed_files(first), vec!["src/lib.rs"]);
    assert!(checkpoint.changed_files(first + 1).is_empty());

    let second = checkpoint.begin_turn("next").unwrap();
    fixture.write("README.md", "new");
    checkpoint.before_write(&fixture.path("README.md")).unwrap();
    // A completed turn keeps its inventory: `app.rs` lets the user review any earlier turn.
    assert_eq!(checkpoint.changed_files(first), vec!["src/lib.rs"]);
    assert_eq!(checkpoint.changed_files(second), vec!["README.md"]);
}

#[test]
fn repair_sources_are_exact_and_survive_further_edits_and_rollback() {
    let fixture = Fixture::new();
    let checkpoint = fixture.open();
    fixture.write("src/lib.rs", "original");
    let turn = checkpoint.begin_turn("repair").unwrap();
    modify(&checkpoint, &fixture, "src/lib.rs", "failing");
    let failure = checkpoint.repair_changes(turn).unwrap();
    modify(&checkpoint, &fixture, "src/lib.rs", "passing");
    let pass = checkpoint.repair_changes(turn).unwrap();
    assert_ne!(failure[0].after_sha256, pass[0].after_sha256);
    assert_eq!(failure[0].before_sha256, pass[0].before_sha256);
    checkpoint.rollback(1).unwrap();
    assert_eq!(
        fs::read_to_string(failure[0].before_ref.as_ref().unwrap()).unwrap(),
        "original"
    );
    assert_eq!(
        fs::read_to_string(failure[0].after_ref.as_ref().unwrap()).unwrap(),
        "failing"
    );
    assert_eq!(
        fs::read_to_string(pass[0].after_ref.as_ref().unwrap()).unwrap(),
        "passing"
    );
    assert!(checkpoint.list().is_empty());
}

#[test]
fn repair_sources_represent_creation_and_deletion() {
    let fixture = Fixture::new();
    let checkpoint = fixture.open();
    let turn = checkpoint.begin_turn("create").unwrap();
    modify(&checkpoint, &fixture, "new.rs", "new");
    let created = checkpoint.repair_changes(turn).unwrap();
    assert_eq!(created[0].before_sha256, None);
    assert_eq!(created[0].before_ref, None);
    assert!(created[0].after_ref.is_some());
    fs::remove_file(fixture.path("new.rs")).unwrap();
    let removed = checkpoint.repair_changes(turn).unwrap();
    assert_eq!(removed[0].after_sha256, None);
    assert_eq!(removed[0].after_ref, None);
    assert!(checkpoint.repair_changes(turn + 1).is_err());
}

/// Mimic a tool: record, then mutate.
fn modify(cp: &Checkpoints, fx: &Fixture, rel: &str, text: &str) {
    cp.before_write(&fx.path(rel)).unwrap();
    fx.write(rel, text);
}

/// Undo removes the directories a turn created for a new file, but an empty directory that was
/// already there stays.
#[test]
fn undo_removes_only_directories_the_turn_created() {
    let fx = Fixture::new();
    fs::create_dir_all(fx.path("kept")).unwrap();
    let cp = fx.open();
    cp.begin_turn("t").unwrap();
    modify(&cp, &fx, "kept/new.txt", "x");
    modify(&cp, &fx, "kept/made/deeper/new.txt", "y");
    let report = cp.rollback(1).unwrap();
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    assert!(
        fx.path("kept").is_dir(),
        "a pre-existing empty directory stays"
    );
    assert!(!fx.path("kept/made").exists(), "the turn's directories go");
}

#[test]
fn turn_versions_pair_saved_content_with_current_content() {
    let fx = Fixture::new();
    let cp = fx.open();
    fx.write("a.txt", "A0");
    fx.write("gone.txt", "G0");
    let turn = cp.begin_turn("edit").unwrap();
    modify(&cp, &fx, "a.txt", "A1");
    modify(&cp, &fx, "new.txt", "N1");
    cp.before_write(&fx.path("gone.txt")).unwrap();
    fs::remove_file(fx.path("gone.txt")).unwrap();
    let mut versions = cp.turn_versions(turn).unwrap();
    versions.sort_by(|a, b| a.path.cmp(&b.path));
    let view: Vec<_> = versions
        .iter()
        .map(|v| {
            (
                v.path.as_str(),
                v.in_project,
                v.before.as_deref(),
                v.after.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        view,
        vec![
            ("a.txt", true, Some(&b"A0"[..]), Some(&b"A1"[..])),
            ("gone.txt", true, Some(&b"G0"[..]), None),
            ("new.txt", true, None, Some(&b"N1"[..])),
        ]
    );
    for (entries, bytes, expected) in [(1, 8, 1), (3, 4, 1), (3, 8, 3), (3, 1, 0)] {
        let bounded = cp.turn_versions_bounded(turn, entries, bytes).unwrap();
        assert_eq!(bounded.len(), expected, "{entries} entries, {bytes} bytes");
        assert!(bounded.iter().all(|v| versions.contains(v)));
    }
    assert!(cp.turn_versions(turn + 1).is_err());
}

#[test]
fn rolls_back_modified_created_and_deleted_files() {
    let fx = Fixture::new();
    fx.write("a.txt", "A0");
    fx.write("b.txt", "B0");
    let cp = fx.open();
    cp.begin_turn("turn one").unwrap();
    modify(&cp, &fx, "a.txt", "A1");
    modify(&cp, &fx, "new/deep/c.txt", "C1");
    cp.before_write(&fx.path("b.txt")).unwrap();
    fs::remove_file(fx.path("b.txt")).unwrap();

    let report = cp.rollback(1).unwrap();
    assert_eq!(fx.read("a.txt").as_deref(), Some("A0"));
    assert_eq!(fx.read("b.txt").as_deref(), Some("B0"));
    assert!(!fx.path("new/deep/c.txt").exists());
    assert!(
        !fx.path("new").exists(),
        "directories created by the turn are cleaned up"
    );
    let mut restored = report.restored.clone();
    restored.sort();
    assert_eq!(restored, ["a.txt", "b.txt"]);
    assert_eq!(report.removed, ["new/deep/c.txt"]);
    assert!(report.warnings.is_empty());
    assert!(cp.list().is_empty(), "consumed checkpoints are gone");
    assert!(cp.rollback(1).is_err(), "nothing left to roll back");
}

#[test]
fn only_the_first_write_per_turn_is_recorded() {
    let fx = Fixture::new();
    fx.write("a.txt", "A0");
    let cp = fx.open();
    cp.begin_turn("t").unwrap();
    modify(&cp, &fx, "a.txt", "A1");
    modify(&cp, &fx, "a.txt", "A2");
    modify(&cp, &fx, "a.txt", "A3");
    assert_eq!(
        cp.list(),
        [CheckpointInfo {
            turn: 1,
            label: "t".into(),
            files: 1
        }]
    );
    cp.rollback(1).unwrap();
    assert_eq!(fx.read("a.txt").as_deref(), Some("A0"));
}

#[test]
fn multiple_turns_roll_back_newest_first_and_partially() {
    let fx = Fixture::new();
    fx.write("a.txt", "A0");
    let cp = fx.open();
    cp.begin_turn("one").unwrap();
    modify(&cp, &fx, "a.txt", "A1");
    modify(&cp, &fx, "x.txt", "X1");
    cp.begin_turn("two").unwrap();
    modify(&cp, &fx, "a.txt", "A2");
    cp.begin_turn("read only").unwrap();
    cp.begin_turn("three").unwrap();
    modify(&cp, &fx, "a.txt", "A3");
    modify(&cp, &fx, "x.txt", "X3");

    let labels: Vec<_> = cp
        .list()
        .into_iter()
        .map(|c| (c.turn, c.label, c.files))
        .collect();
    assert_eq!(
        labels,
        [
            (4, "three".to_string(), 2),
            (2, "two".to_string(), 1),
            (1, "one".to_string(), 2)
        ]
    );

    cp.rollback(1).unwrap();
    assert_eq!(
        (fx.read("a.txt").as_deref(), fx.read("x.txt").as_deref()),
        (Some("A2"), Some("X1"))
    );
    // Two more turns: the oldest recorded state (A0, no x.txt) must win.
    cp.rollback(2).unwrap();
    assert_eq!(fx.read("a.txt").as_deref(), Some("A0"));
    assert!(!fx.path("x.txt").exists());
}

#[test]
fn rollback_survives_restart() {
    let fx = Fixture::new();
    fx.write("a.txt", "A0");
    {
        let cp = fx.open();
        cp.begin_turn("before restart").unwrap();
        modify(&cp, &fx, "a.txt", "A1");
        modify(&cp, &fx, "n.txt", "N1");
    }
    let cp = fx.open();
    assert_eq!(cp.list().len(), 1);
    // New turns after reopen get fresh numbers and stack on top.
    assert_eq!(cp.begin_turn("after restart").unwrap(), 2);
    modify(&cp, &fx, "a.txt", "A2");
    cp.rollback(2).unwrap();
    assert_eq!(fx.read("a.txt").as_deref(), Some("A0"));
    assert!(!fx.path("n.txt").exists());
}

#[test]
fn restores_binary_content_and_permissions() {
    let fx = Fixture::new();
    let bin: Vec<u8> = (0..=255u8).collect();
    fs::write(fx.path("blob.bin"), &bin).unwrap();
    #[cfg(unix)]
    platform_fs::set_mode(&fx.path("blob.bin"), 0o755).unwrap();
    let cp = fx.open();
    cp.begin_turn("t").unwrap();
    cp.before_write(&fx.path("blob.bin")).unwrap();
    fs::write(fx.path("blob.bin"), b"x").unwrap();
    #[cfg(unix)]
    platform_fs::set_mode(&fx.path("blob.bin"), 0o600).unwrap();
    cp.rollback(1).unwrap();
    assert_eq!(fs::read(fx.path("blob.bin")).unwrap(), bin);
    #[cfg(unix)]
    assert_eq!(
        platform_fs::mode(&fs::metadata(fx.path("blob.bin")).unwrap()) & 0o777,
        0o755
    );
}

#[test]
fn refuses_paths_outside_the_project() {
    let fx = Fixture::new();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("secret"), "s").unwrap();
    let cp = fx.open();
    cp.begin_turn("t").unwrap();
    assert!(cp.before_write(&outside.path().join("secret")).is_err());
    assert!(cp.before_write(&outside.path().join("not-yet")).is_err());
    assert!(cp.before_write(&fx.root().join("../escape.txt")).is_err());
    assert!(cp.before_write(Path::new("relative.txt")).is_err());
    assert!(
        cp.before_write(&fx.root()).is_err(),
        "the root itself is not a file"
    );
    // A symlink inside the project that points out is judged by where it leads.
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(outside.path().join("secret"), fx.path("link")).unwrap();
        assert!(cp.before_write(&fx.path("link")).is_err());
        std::os::unix::fs::symlink(outside.path(), fx.path("linkdir")).unwrap();
        assert!(cp.before_write(&fx.path("linkdir/new.txt")).is_err());
    }
    assert!(cp.list().is_empty());
}

#[test]
fn tampered_manifest_cannot_restore_outside_the_root() {
    let fx = Fixture::new();
    fx.write("a.txt", "A0");
    let cp = fx.open();
    cp.begin_turn("t").unwrap();
    modify(&cp, &fx, "a.txt", "A1");
    let manifest_path = turn_dir(&cp.dir, 1).join("manifest.json");
    let evil = tempfile::tempdir().unwrap();
    let target = evil.path().join("pwned");
    let text = fs::read_to_string(&manifest_path)
        .unwrap()
        .replace("a.txt", &format!("../../..{}", target.display()));
    fs::write(&manifest_path, text).unwrap();
    let report = cp.rollback(1).unwrap();
    assert!(report.restored.is_empty() && !report.warnings.is_empty());
    assert!(!target.exists());
    assert!(
        turn_dir(&cp.dir, 1).exists(),
        "a failed restore keeps the checkpoint for another try"
    );
}

#[cfg(unix)]
#[test]
fn rollback_refuses_replacement_symlinks_without_touching_their_targets() {
    use std::os::unix::fs::symlink;

    // Test both overwrite and deletion restores, in the project and an attached root.
    for existed in [false, true] {
        for added in [false, true] {
            let fx = Fixture::new();
            let extra = tempfile::tempdir().unwrap();
            let cp = fx.open();
            let root = if added {
                let root = fs::canonicalize(extra.path()).unwrap();
                cp.set_added_roots(std::slice::from_ref(&root));
                root
            } else {
                fx.root()
            };
            let a = root.join("a.txt");
            let b = root.join("b.txt");
            if existed {
                fs::write(&a, "original a").unwrap();
            }
            fs::write(&b, "unrelated b").unwrap();
            cp.begin_turn("edit a").unwrap();
            cp.before_write(&a).unwrap();
            fs::write(&a, "changed a").unwrap();
            fs::remove_file(&a).unwrap();
            symlink(&b, &a).unwrap();

            let report = cp.rollback(1).unwrap();
            assert!(report.restored.is_empty() && report.removed.is_empty());
            assert!(report.warnings.iter().any(|w| w.contains("different file")));
            assert_eq!(fs::read_to_string(&b).unwrap(), "unrelated b");
            assert!(fs::symlink_metadata(&a).unwrap().file_type().is_symlink());
            assert_eq!(cp.list().len(), 1, "refused restore stays retryable");

            fs::remove_file(&a).unwrap();
            fs::write(&a, "changed a").unwrap();
            let retry = cp.rollback(1).unwrap();
            assert!(retry.warnings.is_empty(), "{:?}", retry.warnings);
            if existed {
                assert_eq!(fs::read_to_string(&a).unwrap(), "original a");
            } else {
                assert!(!a.exists());
            }
            assert_eq!(fs::read_to_string(&b).unwrap(), "unrelated b");
        }
    }
}

#[cfg(unix)]
#[test]
fn rollback_preserves_canonicalized_symlink_capture() {
    use std::os::unix::fs::symlink;

    let fx = Fixture::new();
    let cp = fx.open();
    fx.write("b.txt", "original b");
    symlink(fx.path("b.txt"), fx.path("a.txt")).unwrap();
    let turn = cp.begin_turn("edit through symlink").unwrap();
    cp.before_write(&fx.path("a.txt")).unwrap();
    fx.write("a.txt", "changed b");
    assert_eq!(cp.changed_files(turn), ["b.txt"]);
    let report = cp.rollback(1).unwrap();
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    assert_eq!(report.restored, ["b.txt"]);
    assert_eq!(fx.read("b.txt").as_deref(), Some("original b"));
    assert!(
        fs::symlink_metadata(fx.path("a.txt"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
}

#[test]
fn oversized_files_are_skipped_with_a_warning() {
    let fx = Fixture::new();
    let big = fx.path("big.bin");
    fs::File::create(&big)
        .unwrap()
        .set_len(MAX_FILE_BYTES + 1)
        .unwrap();
    fx.write("a.txt", "A0");
    let cp = fx.open();
    cp.begin_turn("t").unwrap();
    cp.before_write(&big).unwrap();
    cp.before_write(&big).unwrap();
    modify(&cp, &fx, "a.txt", "A1");
    let report = cp.rollback(1).unwrap();
    assert_eq!(report.restored, ["a.txt"]);
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    assert!(report.unrestorable.iter().any(|w| w.contains("big.bin")));
}

/// A file too large to checkpoint can never be restored, so it is reported once and does not
/// block the turn or the older turns behind it.
#[test]
fn an_oversized_file_does_not_block_undoing_older_turns() {
    let fx = Fixture::new();
    let big = fx.path("big.bin");
    fs::File::create(&big)
        .unwrap()
        .set_len(MAX_FILE_BYTES + 1)
        .unwrap();
    fx.write("a.txt", "A0");
    let cp = fx.open();
    cp.begin_turn("older").unwrap();
    modify(&cp, &fx, "a.txt", "A1");
    cp.begin_turn("newer").unwrap();
    cp.before_write(&big).unwrap();
    modify(&cp, &fx, "a.txt", "A2");
    let report = cp.rollback(1).unwrap();
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    assert_eq!(report.unrestorable.len(), 1, "{:?}", report.unrestorable);
    assert_eq!(fx.read("a.txt").as_deref(), Some("A1"));
    let report = cp.rollback(1).unwrap();
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    assert!(report.unrestorable.is_empty(), "{:?}", report.unrestorable);
    assert_eq!(fx.read("a.txt").as_deref(), Some("A0"));
}

#[test]
fn implicit_turn_and_nested_checkpoint_storage_stay_separate() {
    let fx = Fixture::new();
    fx.write("a.txt", "A0");
    let cp = fx.open();
    modify(&cp, &fx, "a.txt", "A1");
    assert_eq!(cp.list().len(), 1);
    let nested_dir = fx.root().join(".cp");
    let nested = Checkpoints::new(nested_dir.clone(), fx.root()).unwrap();
    assert!(
        nested
            .before_write(&nested_dir.join("manifest.json"))
            .is_err()
    );
    nested.before_write(&fx.path("a.txt")).unwrap();
    fs::write(fx.path("a.txt"), "A2").unwrap();
    assert_eq!(nested.rollback(1).unwrap().restored, ["a.txt"]);
    assert_eq!(fs::read_to_string(fx.path("a.txt")).unwrap(), "A1");
    assert!(cp.rollback(0).is_err());
}

/// Files under a directory attached with `/add-dir` are recorded and rolled back like project
/// files; created files are removed together with the directories the turn made.
#[test]
fn added_directories_are_recorded_and_rolled_back() {
    let fx = Fixture::new();
    let extra = tempfile::tempdir().unwrap();
    let extra_root = fs::canonicalize(extra.path()).unwrap();
    fs::write(extra_root.join("page.vue"), "old").unwrap();
    let cp = fx.open();
    assert!(
        cp.before_write(&extra_root.join("page.vue")).is_err(),
        "not attached yet"
    );
    cp.set_added_roots(std::slice::from_ref(&extra_root));
    cp.begin_turn("t").unwrap();
    cp.before_write(&extra_root.join("page.vue")).unwrap();
    fs::write(extra_root.join("page.vue"), "new").unwrap();
    let created = extra_root.join("public/install.sh");
    cp.before_write(&created).unwrap();
    fs::create_dir_all(created.parent().unwrap()).unwrap();
    fs::write(&created, "#!/bin/sh").unwrap();

    let shown = extra_root.join("page.vue").to_string_lossy().into_owned();
    assert!(
        cp.changed_files(1).contains(&shown),
        "{:?}",
        cp.changed_files(1)
    );
    let report = cp.rollback(1).unwrap();
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    assert_eq!(report.restored, [shown]);
    assert_eq!(
        fs::read_to_string(extra_root.join("page.vue")).unwrap(),
        "old"
    );
    assert!(!created.exists() && !extra_root.join("public").exists());
    assert!(
        extra_root.exists(),
        "the added root itself is never removed"
    );
}

/// Detaching a directory stops restores into it; a manifest naming a root that is not
/// attached cannot write there.
#[test]
fn detached_or_forged_added_roots_are_not_restored_into() {
    let fx = Fixture::new();
    let extra = tempfile::tempdir().unwrap();
    let extra_root = fs::canonicalize(extra.path()).unwrap();
    fs::write(extra_root.join("f.txt"), "old").unwrap();
    let cp = fx.open();
    cp.set_added_roots(std::slice::from_ref(&extra_root));
    cp.begin_turn("t").unwrap();
    cp.before_write(&extra_root.join("f.txt")).unwrap();
    fs::write(extra_root.join("f.txt"), "new").unwrap();
    cp.set_added_roots(&[]);
    let report = cp.rollback(1).unwrap();
    assert!(report.restored.is_empty());
    assert!(
        report
            .warnings
            .iter()
            .any(|w| w.contains("no longer attached"))
    );
    assert_eq!(fs::read_to_string(extra_root.join("f.txt")).unwrap(), "new");

    let evil = tempfile::tempdir().unwrap();
    let evil_root = fs::canonicalize(evil.path()).unwrap();
    let manifest_path = turn_dir(&cp.dir, 1).join("manifest.json");
    let text = fs::read_to_string(&manifest_path).unwrap().replace(
        &serde_json::to_string(&extra_root).unwrap(),
        &serde_json::to_string(&evil_root).unwrap(),
    );
    fs::write(&manifest_path, text).unwrap();
    cp.set_added_roots(std::slice::from_ref(&extra_root));
    let report = cp.rollback(1).unwrap();
    assert!(report.restored.is_empty() && !report.warnings.is_empty());
    assert!(!evil_root.join("f.txt").exists());
}

/// A failed newer manifest must stop the rollback: older manifests stay untouched, so a
/// retry after reattaching cannot replay the newer saved content over the older restore.
#[test]
fn failed_newer_manifest_stops_older_rollbacks_across_retries() {
    let fx = Fixture::new();
    fx.write("a.txt", "A0");
    let extra = tempfile::tempdir().unwrap();
    let extra_root = fs::canonicalize(extra.path()).unwrap();
    fs::write(extra_root.join("b.txt"), "B0").unwrap();
    let cp = fx.open();
    cp.set_added_roots(std::slice::from_ref(&extra_root));
    cp.begin_turn("one").unwrap();
    modify(&cp, &fx, "a.txt", "A1");
    cp.begin_turn("two").unwrap();
    modify(&cp, &fx, "a.txt", "A2");
    cp.before_write(&extra_root.join("b.txt")).unwrap();
    fs::write(extra_root.join("b.txt"), "B1").unwrap();

    cp.set_added_roots(&[]);
    let report = cp.rollback(2).unwrap();
    assert!(
        report
            .warnings
            .iter()
            .any(|w| w.contains("no longer attached"))
    );
    assert_eq!(fx.read("a.txt").as_deref(), Some("A1"));
    assert_eq!(
        cp.list().len(),
        2,
        "both checkpoints are retained for a retry"
    );

    cp.set_added_roots(std::slice::from_ref(&extra_root));
    let retry = cp.rollback(2).unwrap();
    assert!(retry.warnings.is_empty(), "{:?}", retry.warnings);
    assert_eq!(fx.read("a.txt").as_deref(), Some("A0"));
    assert_eq!(fs::read_to_string(extra_root.join("b.txt")).unwrap(), "B0");
    assert!(cp.list().is_empty());
}

#[test]
fn rollback_refuses_unreadable_newer_checkpoints_before_restoring_any_file() {
    for missing in [false, true] {
        let fx = Fixture::new();
        let cp = fx.open();
        fx.write("a.txt", "A");
        let first = cp.begin_turn("one").unwrap();
        modify(&cp, &fx, "a.txt", "B");
        let second = cp.begin_turn("two").unwrap();
        modify(&cp, &fx, "a.txt", "C");
        cp.begin_turn("flush").unwrap();
        let path = turn_dir(&fx.dir, second).join("manifest.json");
        let saved = fs::read(&path).unwrap();
        if missing {
            fs::remove_file(&path).unwrap();
        } else {
            fs::write(&path, "broken").unwrap();
        }
        for turns in [1, 2] {
            assert!(
                cp.rollback(turns).is_err(),
                "missing={missing}, turns={turns}"
            );
            assert_eq!(fx.read("a.txt").as_deref(), Some("C"));
            assert!(turn_dir(&fx.dir, first).exists());
        }
        fs::write(&path, saved).unwrap();
        cp.rollback(1).unwrap();
        assert_eq!(fx.read("a.txt").as_deref(), Some("B"));
        cp.rollback(1).unwrap();
        assert_eq!(fx.read("a.txt").as_deref(), Some("A"));
    }
}

#[test]
fn rollback_refuses_non_directory_checkpoint_entries() {
    let fx = Fixture::new();
    let cp = fx.open();
    fx.write("a.txt", "A");
    cp.begin_turn("one").unwrap();
    modify(&cp, &fx, "a.txt", "B");
    let second = cp.begin_turn("two").unwrap();
    modify(&cp, &fx, "a.txt", "C");
    cp.begin_turn("flush").unwrap();
    let path = turn_dir(&fx.dir, second);
    let saved = fx.dir.join("saved-second");
    fs::rename(&path, &saved).unwrap();
    fs::write(&path, "not a checkpoint directory").unwrap();
    assert!(cp.rollback(1).is_err());
    assert_eq!(fx.read("a.txt").as_deref(), Some("C"));
    fs::remove_file(&path).unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&saved, &path).unwrap();
        assert!(cp.rollback(1).is_err());
        assert_eq!(fx.read("a.txt").as_deref(), Some("C"));
        fs::remove_file(&path).unwrap();
    }
    fs::rename(saved, path).unwrap();
    cp.rollback(1).unwrap();
    assert_eq!(fx.read("a.txt").as_deref(), Some("B"));
}

#[test]
fn missing_checkpoint_storage_blocks_restore_and_review() {
    let fx = Fixture::new();
    let cp = fx.open();
    fx.write("a.txt", "A");
    let turn = cp.begin_turn("one").unwrap();
    modify(&cp, &fx, "a.txt", "B");
    cp.begin_turn("flush").unwrap();
    let items = vec![("a.txt".to_owned(), cp.review_file(turn, "a.txt").unwrap().1)];
    let saved = fx.dir.with_extension("saved");
    fs::rename(&fx.dir, &saved).unwrap();
    assert!(cp.rollback(1).is_err());
    assert!(cp.rollback_conversation("test-session", &[turn]).is_err());
    assert!(cp.review_turn(turn).is_err());
    assert!(cp.restore_files(turn, &items, true).is_err());
    assert_eq!(fx.read("a.txt").as_deref(), Some("B"));
    fs::rename(saved, &fx.dir).unwrap();
}

#[test]
fn review_limit_counts_formatted_bytes_and_refuses_incomplete_diffs() {
    let fx = Fixture::new();
    let cp = fx.open();
    fx.write("a.txt", "original\n");
    let turn = cp.begin_turn("edit").unwrap();
    modify(&cp, &fx, "a.txt", "🌱\n");
    cp.begin_turn("flush").unwrap();
    let sample = cp.review_file(turn, "a.txt").unwrap().0;
    let padding = "x".repeat(24 * 1024 - sample.len());
    fx.write("a.txt", &format!("{padding}🌱\n"));
    let (diff, token) = cp.review_file(turn, "a.txt").unwrap();
    assert_eq!(diff, sample.replace('🌱', &format!("{padding}🌱")));
    assert!(!token.is_empty());
    fx.write("a.txt", &format!("{padding}x🌱\n"));
    let error = cp.review_file(turn, "a.txt").unwrap_err();
    assert_eq!(
        error.to_string(),
        "diff exceeds interactive review limit; inspect and restore manually"
    );
}

#[test]
fn unreadable_later_checkpoint_blocks_selective_restore() {
    let fx = Fixture::new();
    let cp = fx.open();
    fx.write("a.txt", "A");
    let turn = cp.begin_turn("one").unwrap();
    modify(&cp, &fx, "a.txt", "B");
    let second = cp.begin_turn("two").unwrap();
    modify(&cp, &fx, "a.txt", "C");
    cp.begin_turn("flush").unwrap();
    let items = vec![("a.txt".to_owned(), cp.review_file(turn, "a.txt").unwrap().1)];
    fs::write(turn_dir(&fx.dir, second).join("manifest.json"), "broken").unwrap();
    assert!(cp.review_turn(turn).is_err());
    assert!(cp.restore_files(turn, &items, true).is_err());
    assert_eq!(fx.read("a.txt").as_deref(), Some("C"));
}

/// A checkpoint whose directory cannot be discarded after a full restore is reported and
/// stops the rollback instead of being silently replayed later.
#[cfg(unix)]
#[test]
fn undeletable_checkpoint_directory_stops_the_rollback() {
    use std::os::unix::fs::PermissionsExt;
    let fx = Fixture::new();
    fx.write("a.txt", "A0");
    let cp = fx.open();
    cp.begin_turn("one").unwrap();
    modify(&cp, &fx, "a.txt", "A1");
    let files = turn_dir(&cp.dir, 1).join("files");
    fs::set_permissions(&files, fs::Permissions::from_mode(0o500)).unwrap();
    let report = cp.rollback(1);
    fs::set_permissions(&files, fs::Permissions::from_mode(0o700)).unwrap();
    let report = report.unwrap();
    assert_eq!(fx.read("a.txt").as_deref(), Some("A0"));
    assert!(
        report
            .warnings
            .iter()
            .any(|w| w.contains("could not be discarded")),
        "{:?}",
        report.warnings
    );
    assert_eq!(cp.list().len(), 1, "the checkpoint is kept for a retry");
}

mod grouped_review {
    use super::super::*;

    fn setup() -> (tempfile::TempDir, tempfile::TempDir, Checkpoints) {
        let root = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        for name in ["a.txt", "b.txt", "c.txt"] {
            fs::write(root.path().join(name), "original").unwrap();
        }
        let cp = Checkpoints::new(state.path().to_owned(), root.path().to_owned()).unwrap();
        (root, state, cp)
    }

    fn write(cp: &Checkpoints, root: &Path, name: &str, owner: &str) {
        cp.before_write_as(&root.join(name), owner).unwrap();
        fs::write(root.join(name), format!("edited by {owner}")).unwrap();
    }

    #[test]
    fn groups_writers_and_flags_shared_and_later_files() {
        let (root, _state, cp) = setup();
        let turn = cp.begin_turn("two writers").unwrap();
        write(&cp, root.path(), "a.txt", "main");
        write(&cp, root.path(), "b.txt", "worker-1");
        write(&cp, root.path(), "c.txt", "main");
        write(&cp, root.path(), "c.txt", "worker-1");
        let later = cp.begin_turn("later").unwrap();
        write(&cp, root.path(), "a.txt", "main");
        let review = cp.review_turn(turn).unwrap();
        let by = |p: &str| review.files.iter().find(|f| f.path == p).unwrap().clone();
        assert_eq!(by("a.txt").later_turns, [later]);
        assert!(by("c.txt").shared() && by("c.txt").overlap().is_some());
        assert!(by("b.txt").overlap().is_none());
        let groups = review.groups();
        assert_eq!(groups[0].0, "main");
        let plan = cp.group_plan(turn, "worker-1").unwrap();
        assert_eq!(plan.safe, ["b.txt"]);
        assert_eq!(
            plan.held.len(),
            1,
            "shared file is held for individual review"
        );
        assert_eq!(
            cp.group_plan(turn, "main").unwrap().safe,
            Vec::<String>::new()
        );
    }

    #[test]
    fn group_revert_checks_up_front_and_is_undoable() {
        let (root, _state, cp) = setup();
        let turn = cp.begin_turn("edits").unwrap();
        write(&cp, root.path(), "a.txt", "w");
        write(&cp, root.path(), "b.txt", "w");
        let items: Vec<_> = ["a.txt", "b.txt"]
            .iter()
            .map(|p| (p.to_string(), cp.review_file(turn, p).unwrap().1))
            .collect();
        // A concurrent edit of one file cancels the whole revert and keeps that edit.
        fs::write(root.path().join("b.txt"), "user edit").unwrap();
        assert!(cp.restore_files(turn, &items, false).is_err());
        assert_eq!(
            fs::read_to_string(root.path().join("a.txt")).unwrap(),
            "edited by w"
        );
        assert_eq!(
            fs::read_to_string(root.path().join("b.txt")).unwrap(),
            "user edit"
        );
        let items: Vec<_> = ["a.txt", "b.txt"]
            .iter()
            .map(|p| (p.to_string(), cp.review_file(turn, p).unwrap().1))
            .collect();
        cp.restore_files(turn, &items, false).unwrap();
        assert_eq!(
            fs::read_to_string(root.path().join("a.txt")).unwrap(),
            "original"
        );
        assert_eq!(
            fs::read_to_string(root.path().join("b.txt")).unwrap(),
            "original"
        );
        cp.rollback(1).unwrap();
        assert_eq!(
            fs::read_to_string(root.path().join("a.txt")).unwrap(),
            "edited by w"
        );
    }

    #[test]
    fn overlapping_files_need_explicit_confirmation() {
        let (root, _state, cp) = setup();
        let turn = cp.begin_turn("shared").unwrap();
        write(&cp, root.path(), "a.txt", "main");
        write(&cp, root.path(), "a.txt", "worker-1");
        let items = vec![(
            "a.txt".to_string(),
            cp.review_file(turn, "a.txt").unwrap().1,
        )];
        let error = cp
            .restore_files(turn, &items, false)
            .unwrap_err()
            .to_string();
        assert!(error.contains("overlaps other work"), "{error}");
        assert_eq!(
            fs::read_to_string(root.path().join("a.txt")).unwrap(),
            "edited by worker-1"
        );
        cp.restore_files(turn, &items, true).unwrap();
        assert_eq!(
            fs::read_to_string(root.path().join("a.txt")).unwrap(),
            "original"
        );
    }

    #[test]
    fn old_checkpoints_without_writers_are_unattributed() {
        let (root, _state, cp) = setup();
        let turn = cp.begin_turn("legacy").unwrap();
        cp.before_write(&root.path().join("a.txt")).unwrap();
        let mut manifest = cp.manifest(turn).unwrap();
        manifest.entries[0].writers.clear();
        write_manifest(&cp.dir, &manifest).unwrap();
        cp.lock().current = None;
        let review = cp.review_turn(turn).unwrap();
        assert_eq!(review.files[0].writers, [UNATTRIBUTED]);
    }
}

mod changed_review {
    use super::super::*;

    #[test]
    fn changed_file_aborts_group_before_writing() {
        let root = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        for n in ["a.txt", "b.txt"] {
            fs::write(root.path().join(n), "original").unwrap();
        }
        let cp = Checkpoints::new(state.path().to_owned(), root.path().to_owned()).unwrap();
        let turn = cp.begin_turn("edits").unwrap();
        for n in ["a.txt", "b.txt"] {
            cp.before_write_as(&root.path().join(n), "w").unwrap();
            fs::write(root.path().join(n), "edited").unwrap();
        }
        let items: Vec<_> = ["a.txt", "b.txt"]
            .iter()
            .map(|p| (p.to_string(), cp.review_file(turn, p).unwrap().1))
            .collect();
        // Replace the second file after preview but before group validation.
        fs::remove_file(root.path().join("b.txt")).unwrap();
        fs::create_dir(root.path().join("b.txt")).unwrap();
        assert!(cp.restore_files(turn, &items, false).is_err());
        // Up-front validation refuses the group without changing the first file.
        assert_eq!(
            fs::read_to_string(root.path().join("a.txt")).unwrap(),
            "edited"
        );
    }
}

#[test]
fn conversation_rollback_is_exact_and_readonly_links_survive_restart() {
    let fx = Fixture::new();
    fx.write("a", "original");
    let cp = fx.open();
    let edit = cp.begin_conversation_turn("edit", "session").unwrap();
    modify(&cp, &fx, "a", "edited");
    let readonly = cp.begin_conversation_turn("read", "session").unwrap();
    drop(cp);
    let cp = fx.open();
    assert!(
        cp.rollback_conversation("session", &[readonly])
            .unwrap()
            .warnings
            .is_empty()
    );
    assert_eq!(fx.read("a").as_deref(), Some("edited"));
    assert!(
        cp.rollback_conversation("session", &[edit])
            .unwrap()
            .warnings
            .is_empty()
    );
    assert_eq!(fx.read("a").as_deref(), Some("original"));
    drop(cp);
    let cp = fx.open();
    assert!(
        cp.begin_conversation_turn("replacement", "session")
            .unwrap()
            > readonly
    );
}

#[test]
fn conversation_rollback_rejects_legacy_foreign_missing_and_intervening_links() {
    let fx = Fixture::new();
    fx.write("a", "original");
    let cp = fx.open();
    let legacy = cp.begin_turn("legacy").unwrap();
    modify(&cp, &fx, "a", "legacy");
    let linked = cp.begin_conversation_turn("edit", "session").unwrap();
    modify(&cp, &fx, "a", "linked");
    let unrelated = cp.begin_turn("selective revert").unwrap();
    modify(&cp, &fx, "a", "unrelated");
    for (session, turns) in [
        ("session", vec![legacy]),
        ("fork", vec![linked]),
        ("session", vec![999]),
        ("session", vec![linked]),
    ] {
        assert!(
            cp.rollback_conversation(session, &turns).is_err(),
            "{session}: {turns:?}"
        );
        assert_eq!(fx.read("a").as_deref(), Some("unrelated"));
    }
    cp.rollback(1).unwrap();
    assert!(!cp.list().iter().any(|info| info.turn == unrelated));
    cp.rollback_conversation("session", &[linked]).unwrap();
    assert_eq!(fx.read("a").as_deref(), Some("legacy"));
    cp.rollback(1).unwrap();
    assert_eq!(fx.read("a").as_deref(), Some("original"));
}

#[test]
fn conversation_range_restores_newest_first_and_names_oversized_files() {
    let fx = Fixture::new();
    fx.write("a", "original");
    let cp = fx.open();
    let first = cp.begin_conversation_turn("first", "session").unwrap();
    modify(&cp, &fx, "a", "first");
    let second = cp.begin_conversation_turn("second", "session").unwrap();
    modify(&cp, &fx, "a", "second");
    assert!(
        cp.rollback_conversation("session", &[first, second])
            .unwrap()
            .warnings
            .is_empty()
    );
    assert_eq!(fx.read("a").as_deref(), Some("original"));
    let partial = cp.begin_conversation_turn("partial", "session").unwrap();
    modify(&cp, &fx, "a", "partial");
    let large = fs::File::create(fx.path("large")).unwrap();
    large.set_len(MAX_FILE_BYTES + 1).unwrap();
    cp.before_write(&fx.path("large")).unwrap();
    let report = cp.rollback_conversation("session", &[partial]).unwrap();
    assert_eq!(report.restored, ["a"]);
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    assert!(
        report
            .unrestorable
            .iter()
            .any(|note| note.contains("large") && note.contains("too large to checkpoint"))
    );
    assert_eq!(fx.read("a").as_deref(), Some("original"));
}

#[test]
fn conversation_rollback_retry_does_not_replay_completed_newer_turn() {
    let fx = Fixture::new();
    let cp = fx.open();
    fx.write("older", "original older");
    fx.write("newer", "original newer");
    let older = cp.begin_conversation_turn("older", "session").unwrap();
    modify(&cp, &fx, "older", "changed older");
    let newer = cp.begin_conversation_turn("newer", "session").unwrap();
    modify(&cp, &fx, "newer", "changed newer");
    fs::remove_file(fx.path("older")).unwrap();
    fs::create_dir(fx.path("older")).unwrap();
    let report = cp
        .rollback_conversation("session", &[older, newer])
        .unwrap();
    assert!(!report.warnings.is_empty());
    assert_eq!(fx.read("newer").as_deref(), Some("original newer"));
    // Reopen to require durable progress rather than an in-memory skip list.
    drop(cp);
    let cp = fx.open();
    fs::remove_dir(fx.path("older")).unwrap();
    fx.write("newer", "after completed restore");
    let report = cp
        .rollback_conversation("session", &[older, newer])
        .unwrap();
    assert!(report.warnings.is_empty(), "{report:?}");
    assert_eq!(fx.read("older").as_deref(), Some("original older"));
    assert_eq!(fx.read("newer").as_deref(), Some("after completed restore"));
    cp.finalize_conversation_rollback("session", &[older, newer])
        .unwrap();
    assert!(
        cp.rollback_conversation("session", &[older, newer])
            .is_err()
    );
}

#[test]
fn rollback_refuses_saved_content_truncated_before_its_background_flush() {
    let fx = Fixture::new();
    fx.write("a.txt", "original a");
    let cp = fx.open();
    let turn = cp.begin_turn("t").unwrap();
    modify(&cp, &fx, "a.txt", "changed a");
    // A power loss before the flush may leave the published record partial.
    fs::write(turn_dir(&cp.dir, turn).join("files").join("0"), "orig").unwrap();
    let report = cp.rollback(1).unwrap();
    assert!(report.restored.is_empty(), "{report:?}");
    assert!(
        report.warnings.iter().any(|w| w.contains("incomplete")),
        "{report:?}"
    );
    assert_eq!(fx.read("a.txt").as_deref(), Some("changed a"));
    // The checkpoint is kept rather than consumed.
    assert_eq!(cp.list().len(), 1);
}

#[test]
fn checkpoints_recorded_without_a_saved_length_still_restore() {
    let fx = Fixture::new();
    fx.write("a.txt", "original a");
    let cp = fx.open();
    let turn = cp.begin_turn("t").unwrap();
    modify(&cp, &fx, "a.txt", "changed a");
    let manifest_path = turn_dir(&cp.dir, turn).join("manifest.json");
    let mut manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();
    let entry = manifest["entries"][0].as_object_mut().unwrap();
    assert_eq!(entry.remove("len"), Some(serde_json::json!(10)));
    fs::write(&manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    let report = cp.rollback(1).unwrap();
    assert_eq!(report.restored, ["a.txt"], "{report:?}");
    assert_eq!(fx.read("a.txt").as_deref(), Some("original a"));
}

/// The preview names what a rollback then does, flags later edits, and writes nothing.
#[test]
fn rollback_preview_matches_the_rollback_and_changes_nothing() {
    let f = Fixture::new();
    let cp = f.open();
    f.write("kept", "original");
    let first = cp.begin_conversation_turn("one", "s").unwrap();
    for (name, text) in [("kept", "one"), ("created", "one")] {
        cp.before_write(&f.path(name)).unwrap();
        f.write(name, text);
        cp.settle_changes();
    }
    cp.seal_review(first).unwrap();
    let second = cp.begin_conversation_turn("two", "s").unwrap();
    cp.before_write(&f.path("created")).unwrap();
    f.write("created", "two");
    cp.settle_changes();
    cp.seal_review(second).unwrap();

    let both = [first, second];
    let clean = cp.preview_conversation_rollback("s", &both).unwrap();
    assert_eq!(clean.restored, ["kept"]);
    // The second turn alone would restore `created`; undoing its creation too deletes it.
    assert_eq!(clean.removed, ["created"]);
    assert_eq!(cp.preview_rollback(1).unwrap().restored, ["created"]);
    assert!(clean.edited_since.is_empty(), "{clean:?}");

    f.write("kept", "later user work");
    let edited = cp.preview_conversation_rollback("s", &both).unwrap();
    assert_eq!(edited.edited_since, ["kept"]);
    assert_eq!(f.read("kept").as_deref(), Some("later user work"));
    assert_eq!(cp.list().len(), 2);
    // Refusals are the same ones the rollback gives.
    assert!(cp.preview_conversation_rollback("other", &both).is_err());
    assert!(cp.preview_conversation_rollback("s", &[first]).is_err());

    cp.rollback_conversation("s", &both).unwrap();
    assert_eq!(f.read("kept").as_deref(), Some("original"));
    assert!(!f.path("created").exists());
}
