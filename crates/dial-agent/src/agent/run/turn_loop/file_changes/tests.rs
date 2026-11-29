use super::*;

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
    let before = Snapshot::capture(&ws);
    fs::remove_file(root.path().join("delete.txt")).unwrap();
    fs::write(root.path().join("new.txt"), "new").unwrap();
    fs::write(root.path().join("restored"), "temp").unwrap();
    fs::write(root.path().join("restored"), "same").unwrap();
    fs::write(nested.join("edit.txt"), "new").unwrap();
    fs::write(nested.join(".git/index"), "ignored").unwrap();
    let result = before.changes(Snapshot::capture(&ws), ws.root(), &["restored".into()]);
    assert_eq!(result.paths, ["delete.txt", "nested/edit.txt", "new.txt"]);
    assert_eq!(result.incomplete, None);
}

#[test]
fn incomplete_comparison_keeps_evidence_without_inventing_deletions() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("existing"), "existing").unwrap();
    let ws = Workspace::new(root.path()).unwrap();
    let before = Snapshot::capture(&ws);
    let mut after = Snapshot::capture(&ws);
    after.complete = false;
    after.files.clear();
    let result = before.changes(after, ws.root(), &["checkpointed".into()]);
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
    let before = Snapshot::capture(&ws);
    assert!(!before.files.keys().any(|path| path.starts_with(&generated)));
    fs::write(generated.join("output.bin"), "two").unwrap();
    fs::write(root.path().join("session.log"), "two").unwrap();
    fs::write(root.path().join("benchmarks/README.md"), "edited").unwrap();
    let result = before.changes(Snapshot::capture(&ws), ws.root(), &[]);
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
    let before = Snapshot::capture(&ws);
    fs::write(app.join("generated/output.bin"), "two").unwrap();
    fs::write(app.join("source.rs"), "two").unwrap();
    let result = before.changes(Snapshot::capture(&ws), ws.root(), &[]);
    assert_eq!(result.paths, ["source.rs"]);
    assert_eq!(result.incomplete, None);
}
