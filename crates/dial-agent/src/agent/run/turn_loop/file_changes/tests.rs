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
