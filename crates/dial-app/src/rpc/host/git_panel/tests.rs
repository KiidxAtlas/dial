use super::*;
use std::{fs, process::Command};

fn git_command(root: &Path) -> Command {
    let mut command = Command::new("git");
    command
        .current_dir(root)
        .env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .args(crate::tools::vcs::git::hooks_off_args())
        .args([
            "-c",
            "user.email=test@example.com",
            "-c",
            "user.name=Dial test",
            "-c",
            "commit.gpgSign=false",
        ]);
    command
}

fn git_in(root: &Path, args: &[&str]) -> String {
    let output = git_command(root).args(args).output().unwrap();
    assert!(
        output.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn init_fixture(root: &Path) {
    git_in(root, &["init", "-q", "-b", "main", "--template="]);
    git_in(root, &["config", "user.name", "Dial test"]);
    git_in(root, &["config", "user.email", "test@example.com"]);

    // The reviewed helpers intentionally inspect the operator's config, unlike git_in.
    // Shadow ambient drivers (e.g. LFS) in this repository without changing process env.
    let mut command = Command::new("git");
    crate::tools::exec::sandbox::inherit_allowed_env(&mut command);
    let config = command
        .current_dir(root)
        .args([
            "config",
            "--null",
            "--name-only",
            "--get-regexp",
            r"^(filter\..*\.(clean|smudge|process)|diff\..*\.textconv)$",
        ])
        .output()
        .unwrap();
    assert!(config.status.success() || config.status.code() == Some(1));
    for key in String::from_utf8(config.stdout)
        .unwrap()
        .split_terminator('\0')
    {
        git_in(root, &["config", "--local", "--replace-all", key, ""]);
    }
}

fn apply(root: &Path, patch: &str, reverse: bool, cancel: &AtomicBool) -> Result<(), String> {
    git::IndexVersion::capture(root, cancel)?
        .lock(cancel)?
        .apply_cached(patch, reverse, cancel)
}

#[test]
fn reviewed_git_writes_respect_native_index_lock_and_compare_index_and_parent() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let root = root.as_path();
    let cancel = AtomicBool::new(false);
    init_fixture(root);
    fs::write(root.join("tracked.txt"), "before\n").unwrap();
    git_in(root, &["add", "tracked.txt"]);
    git_in(root, &["commit", "-qm", "initial"]);
    fs::write(root.join("tracked.txt"), "reviewed\n").unwrap();
    let reviewed = patch(root, false, Some("tracked.txt"), &cancel).unwrap();
    apply(root, &reviewed, false, &cancel).unwrap();
    assert_eq!(git_in(root, &["show", ":tracked.txt"]), "reviewed\n");
    apply(root, &reviewed, true, &cancel).unwrap();
    assert_eq!(git_in(root, &["show", ":tracked.txt"]), "before\n");
    assert_eq!(
        fs::read_to_string(root.join("tracked.txt")).unwrap(),
        "reviewed\n"
    );
    apply(root, &reviewed, false, &cancel).unwrap();

    let snapshot = Snapshot::capture(root, false, &cancel).unwrap();
    let version = git::IndexVersion::capture(root, &cancel).unwrap();
    assert!(snapshot.diff.contains("+reviewed\n"));
    assert!(snapshot.matches(&Snapshot::capture(root, false, &cancel).unwrap()));
    fs::write(root.join("tracked.txt"), "after review\nsecond line\n").unwrap();
    git_in(root, &["add", "tracked.txt"]);
    assert!(!snapshot.matches(&Snapshot::capture(root, false, &cancel).unwrap()));
    let live = fs::read(root.join(".git/index")).unwrap();
    assert!(version.lock(&cancel).is_err());
    assert!(!root.join(".git/index.lock").exists());
    assert_eq!(fs::read(root.join(".git/index")).unwrap(), live);

    fs::write(root.join("tracked.txt"), "reviewed\n").unwrap();
    git_in(root, &["add", "tracked.txt"]);
    let snapshot = Snapshot::capture(root, false, &cancel).unwrap();
    let version = git::IndexVersion::capture(root, &cancel).unwrap();
    let lock = version.lock(&cancel).unwrap();
    assert!(version.lock(&cancel).is_err());
    fs::write(root.join("tracked.txt"), "after review\nsecond line\n").unwrap();
    let blocked = git_command(root)
        .args(["add", "tracked.txt"])
        .output()
        .unwrap();
    assert!(!blocked.status.success());
    assert!(String::from_utf8_lossy(&blocked.stderr).contains("index.lock"));
    let oid = lock
        .commit_tree(
            &snapshot.branch,
            &snapshot.parent,
            &snapshot.index,
            "fix: preserve reviewed index",
            None,
            &cancel,
        )
        .unwrap();
    assert_eq!(git_in(root, &["rev-parse", "HEAD"]).trim(), oid);
    assert_eq!(git_in(root, &["show", "HEAD:tracked.txt"]), "reviewed\n");
    assert_eq!(git_in(root, &["show", ":tracked.txt"]), "reviewed\n");
    assert!(!root.join(".git/index.lock").exists());
    assert!(
        version
            .lock(&cancel)
            .unwrap()
            .commit_tree(
                &snapshot.branch,
                &snapshot.parent,
                &snapshot.index,
                "stale",
                None,
                &cancel
            )
            .is_err()
    );
    assert_eq!(git_in(root, &["rev-parse", "HEAD"]).trim(), oid);
    git_in(root, &["update-index", "--split-index"]);
    git_in(root, &["config", "core.splitIndex", "false"]);
    let Err(error) = git::IndexVersion::capture(root, &cancel) else {
        panic!("captured a split index as a self-contained index")
    };
    assert!(error.contains("split indexes"));
}

#[test]
fn reviewed_git_capture_does_not_promote_intent_to_add() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let cancel = AtomicBool::new(false);
    init_fixture(&root);
    git_in(&root, &["commit", "-qm", "initial", "--allow-empty"]);
    fs::write(root.join("staged.txt"), "staged\n").unwrap();
    fs::write(root.join("unstaged.txt"), "unstaged\n").unwrap();
    git_in(&root, &["add", "staged.txt"]);
    git_in(&root, &["add", "--intent-to-add", "unstaged.txt"]);
    let before = fs::read(root.join(".git/index")).unwrap();

    let Err(error) = Snapshot::capture(&root, false, &cancel) else {
        panic!("capture accepted an intent-to-add entry as staged");
    };
    assert!(error.to_string().contains("intent-to-add"));
    assert_eq!(fs::read(root.join(".git/index")).unwrap(), before);
}

#[cfg(unix)]
#[test]
fn reviewed_git_updates_do_not_run_index_or_reference_hooks() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let root = root.as_path();
    let cancel = AtomicBool::new(false);
    init_fixture(root);
    fs::write(root.join("tracked.txt"), "before\n").unwrap();
    git_in(root, &["add", "tracked.txt"]);
    git_in(root, &["commit", "-qm", "initial"]);
    fs::create_dir(root.join(".git/hooks")).unwrap();
    for name in ["post-index-change", "reference-transaction"] {
        let path = root.join(".git/hooks").join(name);
        fs::write(&path, "#!/bin/sh\ntouch hook-ran\nexit 1\n").unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    fs::write(root.join("tracked.txt"), "reviewed\n").unwrap();
    let reviewed = patch(root, false, Some("tracked.txt"), &cancel).unwrap();
    apply(root, &reviewed, false, &cancel).unwrap();
    let snapshot = Snapshot::capture(root, false, &cancel).unwrap();
    let version = git::IndexVersion::capture(root, &cancel).unwrap();
    version
        .lock(&cancel)
        .unwrap()
        .commit_tree(
            &snapshot.branch,
            &snapshot.parent,
            &snapshot.index,
            "fix: skip hooks",
            None,
            &cancel,
        )
        .unwrap();
    assert!(!root.join("hook-ran").exists());
    git_in(
        root,
        &["config", "filter.bad.clean", "touch filter-ran; cat"],
    );
    assert!(
        apply(root, &reviewed, false, &cancel)
            .unwrap_err()
            .contains("executable filters")
    );
    assert!(!root.join("filter-ran").exists());
}

#[test]
fn reviewed_git_untracked_stage_is_literal_and_refuses_unreviewable_targets() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let cancel = AtomicBool::new(false);
    init_fixture(&root);
    fs::create_dir_all(root.join(".git/info")).unwrap();
    fs::write(root.join(".git/info/exclude"), "ignored\n").unwrap();
    fs::create_dir(root.join("dir")).unwrap();
    for (path, text) in [
        ("file [a].txt", &b"raw\r\nno trailing newline"[..]),
        ("ignored", b"ignored"),
        ("dir/file", b"nested"),
        ("binary", b"a\0b"),
    ] {
        fs::write(root.join(path), text).unwrap();
    }
    for path in ["ignored", "dir", "binary", ".git/config"] {
        assert!(
            IndexEdit::capture(&root, path, false, &cancel).is_err(),
            "{path}"
        );
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("ignored", root.join("link")).unwrap();
        assert!(IndexEdit::capture(&root, "link", false, &cancel).is_err());
    }
    let path = "file [a].txt";
    let version = git::IndexVersion::capture(&root, &cancel).unwrap();
    let edit = IndexEdit::capture(&root, path, false, &cancel).unwrap();
    assert!(!root.join(".git/index").exists());
    assert!(IndexEdit::capture(&root, path, true, &cancel).is_err());
    let IndexEdit::Untracked(file) = edit else {
        panic!("expected untracked file")
    };
    let refreshed_text = "changed\r\nafter review";
    fs::write(root.join(path), refreshed_text).unwrap();
    let IndexEdit::Untracked(refreshed) = IndexEdit::capture(&root, path, false, &cancel).unwrap()
    else {
        panic!("expected untracked file")
    };
    assert!(file != refreshed);
    version
        .lock(&cancel)
        .unwrap()
        .stage_untracked(&refreshed, &cancel)
        .unwrap();
    assert_eq!(git_in(&root, &["show", ":file [a].txt"]), refreshed_text);
    assert_eq!(git_in(&root, &["ls-files"]), "file [a].txt\n");
}

#[test]
fn reviewed_git_amend_preserves_author_and_ordered_parents_without_touching_index() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let cancel = AtomicBool::new(false);
    init_fixture(&root);
    fs::write(root.join("file"), "base\n").unwrap();
    git_in(&root, &["add", "file"]);
    git_in(&root, &["commit", "-qm", "first"]);
    let first = git_in(&root, &["rev-parse", "HEAD"]);
    let second = git_in(&root, &["commit-tree", "HEAD^{tree}", "-m", "second"]);
    let merge = git_in(
        &root,
        &[
            "-c",
            "user.name=Original author",
            "commit-tree",
            "HEAD^{tree}",
            "-p",
            first.trim(),
            "-p",
            second.trim(),
            "-m",
            "merge",
        ],
    );
    git_in(&root, &["update-ref", "refs/heads/main", merge.trim()]);
    let identity_format = ["show", "-s", "--format=%P|%an|%ae|%aI"];
    let original_identity = git_in(&root, &identity_format);
    for (stage, message) in [
        (true, "replace tree and message"),
        (false, "replace message only"),
    ] {
        if stage {
            fs::write(root.join("file"), "staged\n").unwrap();
            git_in(&root, &["add", "file"]);
        }
        let version = git::IndexVersion::capture(&root, &cancel).unwrap();
        let snapshot = Snapshot::capture(&root, true, &cancel).unwrap();
        assert_eq!(!snapshot.diff.is_empty(), stage);
        let original = git::Amend::capture(&root, &snapshot.parent, &cancel).unwrap();
        let before = fs::read(root.join(".git/index")).unwrap();
        let tip = version
            .lock(&cancel)
            .unwrap()
            .commit_tree(
                &snapshot.branch,
                &snapshot.parent,
                &snapshot.index,
                message,
                Some(&original),
                &cancel,
            )
            .unwrap();
        assert_ne!(tip, snapshot.parent);
        assert_eq!(git_in(&root, &identity_format), original_identity);
        assert_eq!(git_in(&root, &["show", "HEAD:file"]), "staged\n");
        assert_eq!(
            git_in(&root, &["show", "-s", "--format=%s"]).trim_end(),
            message
        );
        assert_eq!(fs::read(root.join(".git/index")).unwrap(), before);
    }
}
