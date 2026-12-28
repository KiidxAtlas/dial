use super::*;

/// Set `path`'s modification time to `ago` before now, as for a file left alone that long.
fn age(path: &Path, ago: Duration) {
    let file = fs::File::options().write(true).open(path).unwrap();
    file.set_modified(SystemTime::now() - ago).unwrap();
}

/// A fingerprint no file has, to tell one kept from an earlier scan from one read again.
const MARKED: [u8; 32] = [0xA5; 32];

/// No other session changed anything.
fn everything_is_own(_: &[String]) -> BTreeSet<String> {
    BTreeSet::new()
}

#[test]
fn net_changes_include_plain_and_nested_workspaces_without_git_queries() {
    let root = tempfile::tempdir().unwrap();
    let nested = root.path().join("nested");
    fs::create_dir_all(nested.join(".git")).unwrap();
    fs::write(root.path().join(".gitignore"), "*.txt\n").unwrap();
    fs::write(root.path().join("delete.txt"), "gone").unwrap();
    fs::write(root.path().join("restored"), "same").unwrap();
    fs::write(nested.join("edit.txt"), "old").unwrap();
    let ws = Workspace::new(root.path()).unwrap();
    let before = Snapshot::capture(&ws, None);
    fs::remove_file(root.path().join("delete.txt")).unwrap();
    fs::write(root.path().join("new.txt"), "new").unwrap();
    fs::write(root.path().join("restored"), "temp").unwrap();
    fs::write(root.path().join("restored"), "same").unwrap();
    fs::write(nested.join("edit.txt"), "new").unwrap();
    fs::write(nested.join(".git/index"), "ignored").unwrap();
    let result = before.changes(
        &Snapshot::capture(&ws, None),
        ws.root(),
        &["restored".into()],
        &[],
        &everything_is_own,
    );
    assert_eq!(result.paths, ["delete.txt", "nested/edit.txt", "new.txt"]);
    assert_eq!(
        json!(result.line_counts),
        json!([
            {"path":"delete.txt","added":0,"removed":1},
            {"path":"nested/edit.txt","added":1,"removed":1},
            {"path":"new.txt","added":1,"removed":0}
        ])
    );
    assert_eq!(result.incomplete, None);
}

#[test]
fn incomplete_comparison_keeps_evidence_without_inventing_deletions() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("existing"), "existing").unwrap();
    let ws = Workspace::new(root.path()).unwrap();
    let before = Snapshot::capture(&ws, None);
    let mut after = Snapshot::capture(&ws, None);
    after.complete = false;
    after.files.clear();
    let result = before.changes(
        &after,
        ws.root(),
        &["checkpointed".into()],
        &[],
        &everything_is_own,
    );
    assert!(result.line_counts.is_empty());
    assert_eq!(result.paths, ["checkpointed"]);
    assert!(result.incomplete.is_some());
}

#[test]
fn repository_ignored_directories_are_skipped_but_ignored_files_still_count() {
    let root = tempfile::tempdir().unwrap();
    let generated = root.path().join("benchmarks/run-1");
    fs::create_dir_all(root.path().join(".git")).unwrap();
    fs::create_dir_all(&generated).unwrap();
    fs::write(root.path().join(".gitignore"), "/benchmarks/*\n*.log\n").unwrap();
    fs::write(root.path().join("benchmarks/README.md"), "kept").unwrap();
    fs::write(generated.join("output.bin"), "one").unwrap();
    fs::write(root.path().join("session.log"), "one").unwrap();
    let ws = Workspace::new(root.path()).unwrap();
    let before = Snapshot::capture(&ws, None);
    assert!(!before.files.keys().any(|path| path.starts_with(&generated)));
    fs::write(generated.join("output.bin"), "two").unwrap();
    fs::write(root.path().join("session.log"), "two").unwrap();
    fs::write(root.path().join("benchmarks/README.md"), "edited").unwrap();
    let result = before.changes(
        &Snapshot::capture(&ws, None),
        ws.root(),
        &[],
        &[],
        &everything_is_own,
    );
    assert_eq!(result.paths, ["benchmarks/README.md", "session.log"]);
    assert_eq!(result.incomplete, None);
}

#[test]
fn a_workspace_below_the_repository_root_uses_the_repository_ignore_rules() {
    let repo = tempfile::tempdir().unwrap();
    let app = repo.path().join("app");
    fs::create_dir_all(repo.path().join(".git")).unwrap();
    fs::create_dir_all(app.join("generated")).unwrap();
    fs::write(repo.path().join(".gitignore"), "generated/\n").unwrap();
    fs::write(app.join("generated/output.bin"), "one").unwrap();
    fs::write(app.join("source.rs"), "one").unwrap();
    let ws = Workspace::new(&app).unwrap();
    let before = Snapshot::capture(&ws, None);
    fs::write(app.join("generated/output.bin"), "two").unwrap();
    fs::write(app.join("source.rs"), "two").unwrap();
    let result = before.changes(
        &Snapshot::capture(&ws, None),
        ws.root(),
        &[],
        &[],
        &everything_is_own,
    );
    assert_eq!(result.paths, ["source.rs"]);
    assert_eq!(result.incomplete, None);
}

#[test]
fn a_later_scan_reads_only_files_changed_or_modified_too_recently_to_trust() {
    let root = tempfile::tempdir().unwrap();
    for name in ["settled", "recent", "edited"] {
        fs::write(root.path().join(name), "one").unwrap();
    }
    age(&root.path().join("settled"), Duration::from_secs(60));
    age(&root.path().join("edited"), Duration::from_secs(60));
    let ws = Workspace::new(root.path()).unwrap();
    let mut first = Snapshot::capture(&ws, None);
    let path = |name: &str| ws.root().join(name);
    assert!(first.files[&path("settled")].stamp.is_some());
    assert!(first.files[&path("recent")].stamp.is_none());
    for tracked in first.files.values_mut() {
        tracked.fingerprint.0 = MARKED;
    }
    // The same length, and a modification time as old as before: only the contents and the
    // moment of the write tell this file from the one first read.
    fs::write(path("edited"), "two").unwrap();
    age(&path("edited"), Duration::from_secs(30));

    let second = Snapshot::capture(&ws, Some(&first));
    assert_eq!(second.files[&path("settled")].fingerprint.0, MARKED);
    assert_ne!(second.files[&path("recent")].fingerprint.0, MARKED);
    assert_ne!(second.files[&path("edited")].fingerprint.0, MARKED);
    assert!(second.files[&path("settled")].stamp.is_some());
    assert!(second.complete);
}

#[test]
fn a_scan_with_an_earlier_snapshot_reports_the_same_changes_as_one_without() {
    let root = tempfile::tempdir().unwrap();
    for name in ["kept", "edited", "deleted", "mode"] {
        fs::write(root.path().join(name), "one").unwrap();
        age(&root.path().join(name), Duration::from_secs(60));
    }
    let ws = Workspace::new(root.path()).unwrap();
    let before = Snapshot::capture(&ws, None);
    assert!(before.files.values().all(|tracked| tracked.stamp.is_some()));
    fs::write(root.path().join("edited"), "two").unwrap();
    fs::write(root.path().join("created"), "new").unwrap();
    fs::remove_file(root.path().join("deleted")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(root.path().join("mode"), fs::Permissions::from_mode(0o755)).unwrap();
    }
    let expected: &[&str] = if cfg!(unix) {
        &["created", "deleted", "edited", "mode"]
    } else {
        &["created", "deleted", "edited"]
    };
    let reread = before.changes(
        &Snapshot::capture(&ws, None),
        ws.root(),
        &[],
        &[],
        &everything_is_own,
    );
    let reused = before.changes(
        &Snapshot::capture(&ws, Some(&before)),
        ws.root(),
        &[],
        &[],
        &everything_is_own,
    );
    assert_eq!(reread.line_counts, reused.line_counts);
    assert_eq!(reread.paths, expected);
    assert_eq!(reused.paths, expected);
    assert_eq!(reused.incomplete, None);
}

/// A program can set a modification time back, but not the status change time.
#[cfg(unix)]
#[test]
fn a_rewrite_that_restores_the_modification_time_is_still_read_again() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("file");
    fs::write(&file, "one").unwrap();
    age(&file, Duration::from_secs(60));
    let modified = fs::metadata(&file).unwrap().modified().unwrap();
    let ws = Workspace::new(root.path()).unwrap();
    let before = Snapshot::capture(&ws, None);
    assert!(before.files.values().all(|tracked| tracked.stamp.is_some()));
    // Status change times can be as coarse as a clock tick; let one pass.
    std::thread::sleep(Duration::from_millis(20));
    fs::write(&file, "two").unwrap();
    let handle = fs::File::options().write(true).open(&file).unwrap();
    handle.set_modified(modified).unwrap();
    drop(handle);
    assert_eq!(fs::metadata(&file).unwrap().modified().unwrap(), modified);
    let result = before.changes(
        &Snapshot::capture(&ws, Some(&before)),
        ws.root(),
        &[],
        &[],
        &everything_is_own,
    );
    assert_eq!(result.paths, ["file"]);
}

#[test]
fn the_byte_budget_is_charged_for_files_taken_from_an_earlier_scan() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("file");
    fs::write(&file, "four").unwrap();
    age(&file, Duration::from_secs(60));
    let started = SystemTime::now();
    let first = track(&file, None, started, &mut 4, &mut 4).unwrap();
    assert!(first.stamp.is_some());
    let mut remaining = 10;
    let again = track(&file, Some(&first), started, &mut remaining, &mut 3).unwrap();
    assert!(again.content.is_none());
    assert_eq!(again.fingerprint, first.fingerprint);
    assert_eq!(remaining, 6);
    assert!(track(&file, Some(&first), started, &mut 3, &mut 4).is_err());
}

#[test]
fn checkpoint_counts_require_matching_turn_boundaries() {
    let root = tempfile::tempdir().unwrap();
    let ws = Workspace::new(root.path()).unwrap();
    let path = ws.root().join("file");
    fs::write(&path, "old\nsame\n").unwrap();
    let mut before = Snapshot::capture(&ws, None);
    before.files.get_mut(&path).unwrap().content = None;
    fs::write(&path, "intermediate").unwrap();
    fs::write(&path, "same\nnew\nmore").unwrap();
    fs::write(ws.root().join("bin"), [0, 1]).unwrap();
    let after = Snapshot::capture(&ws, Some(&before));
    let mut version = TurnVersion {
        path: "file".into(),
        in_project: true,
        before: Some(b"old\nsame\n".to_vec()),
        after: Some(b"same\nnew\nmore".to_vec()),
    };
    let counts = |v: &TurnVersion| {
        before
            .changes(
                &after,
                ws.root(),
                &[],
                std::slice::from_ref(v),
                &everything_is_own,
            )
            .line_counts
    };
    assert_eq!(
        json!(counts(&version)),
        json!([
            {"path":"bin","binary":true}, {"path":"file","added":2,"removed":1}
        ])
    );
    version.before = Some(b"intermediate".to_vec());
    assert!(counts(&version)[1]["overlap"].is_string());
    version.before = Some(b"old\nsame\n".to_vec());
    version.after = None;
    assert!(counts(&version)[1]["overlap"].is_string());
}

#[test]
fn paths_of_other_sessions_are_left_out_with_their_line_counts() {
    let root = tempfile::tempdir().unwrap();
    let ws = Workspace::new(root.path()).unwrap();
    let before = Snapshot::capture(&ws, None);
    fs::write(root.path().join("mine"), "one").unwrap();
    fs::write(root.path().join("theirs"), "two").unwrap();
    let result = before.changes(
        &Snapshot::capture(&ws, None),
        ws.root(),
        &["mine".into()],
        &[],
        &|paths| {
            assert_eq!(paths, ["mine", "theirs"]);
            BTreeSet::from(["theirs".to_owned()])
        },
    );
    assert_eq!(result.paths, ["mine"]);
    assert_eq!(
        json!(result.line_counts),
        json!([{"path":"mine","added":1,"removed":0}])
    );
    assert_eq!(result.incomplete, None);
}

#[test]
fn a_settled_baseline_excludes_writes_made_after_it_and_a_failed_scan_is_incomplete() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("kept.txt"), "old").unwrap();
    let ws = Workspace::new(root.path()).unwrap();
    let first = Baseline::start(&ws, None).settle();
    fs::write(root.path().join("kept.txt"), "new").unwrap();
    fs::write(root.path().join("made.txt"), "made").unwrap();
    let after = Snapshot::capture(&ws, Some(&first));
    let result = first.changes(&after, ws.root(), &[], &[], &everything_is_own);
    assert_eq!(result.paths, ["kept.txt", "made.txt"]);
    assert_eq!(result.incomplete, None);

    // The next turn starts from what the last one ended with.
    let next = Baseline::start(&ws, Some(Baseline::Ready(after))).settle();
    let now = Snapshot::capture(&ws, None);
    let result = next.changes(&now, ws.root(), &[], &[], &everything_is_own);
    assert!(result.paths.is_empty(), "{:?}", result.paths);

    let failed = Baseline::Scanning(std::thread::spawn(|| -> Snapshot {
        std::panic::resume_unwind(Box::new("scan failed"))
    }))
    .settle();
    let result = failed.changes(&now, ws.root(), &[], &[], &everything_is_own);
    assert!(result.paths.is_empty(), "nothing is invented as created");
    assert!(result.incomplete.is_some());
}
