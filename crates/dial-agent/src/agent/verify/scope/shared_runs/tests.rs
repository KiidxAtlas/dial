use super::*;
use std::process::Command;

fn git(root: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args(args)
        .current_dir(root)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

#[test]
fn sharing_never_substitutes_for_launch_options_or_shell_programs() {
    let mut call = ToolCall {
        id: "check".into(),
        name: "bash".into(),
        malformed_arguments: false,
        arguments: json!({"command":"cargo test -p app --lib", "cwd":"sub"}),
    };
    assert_eq!(plain_check(&call), Some("cargo test -p app --lib"));
    for command in [
        "echo cargo test",
        "cargo test && echo done",
        "cargo test\ntrue",
        "cargo test > log",
        "cargo test $FLAGS",
        "cargo clippy --fix",
        "make test clean",
        "cargo test ",
        "pytest --update-snapshots",
        "cargo testable",
    ] {
        call.arguments = json!({"command":command});
        assert_eq!(plain_check(&call), None, "{command}");
    }
    for option in [
        json!({"background":true}),
        json!({"pty":true}),
        json!({"session":"env"}),
        json!({"check":true}),
        json!({"timeout":3}),
        json!({"expected_exit_codes":[1]}),
        json!({"output":{"tail":4}}),
        json!({"trace":true}),
    ] {
        call.arguments = option;
        call.arguments["command"] = json!("cargo test");
        assert_eq!(plain_check(&call), None, "{}", call.arguments);
    }
}

#[test]
fn fingerprint_tracks_head_uncommitted_content_command_and_cwd() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    // The test tempdir may sit inside another repository; a fresh repository without commits
    // has no HEAD, so nothing is shareable yet.
    git(root, &["init", "-q"]);
    assert!(
        tree_fingerprint(root, "cargo test", "").is_none(),
        "no sharing without a HEAD commit"
    );
    std::fs::write(root.join("lib.rs"), "fn a() {}\n").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "init"]);
    let clean = tree_fingerprint(root, "cargo test", "").unwrap();
    assert_eq!(tree_fingerprint(root, "cargo test", "").unwrap(), clean);
    assert_ne!(tree_fingerprint(root, "cargo check", "").unwrap(), clean);
    assert_ne!(tree_fingerprint(root, "cargo test", "sub").unwrap(), clean);

    std::fs::write(root.join("lib.rs"), "fn a() { }\n").unwrap();
    let edited = tree_fingerprint(root, "cargo test", "").unwrap();
    assert_ne!(edited, clean, "an uncommitted edit changes the tree");
    std::fs::write(root.join("new.rs"), "fn b() {}\n").unwrap();
    let untracked = tree_fingerprint(root, "cargo test", "").unwrap();
    assert_ne!(untracked, edited, "an untracked file changes the tree");
    std::fs::write(root.join("new.rs"), "fn b() { }\n").unwrap();
    assert_ne!(tree_fingerprint(root, "cargo test", "").unwrap(), untracked);

    // Ignored build output never affects the identity.
    std::fs::write(root.join(".gitignore"), "target/\n").unwrap();
    let ignored = tree_fingerprint(root, "cargo test", "").unwrap();
    std::fs::create_dir(root.join("target")).unwrap();
    std::fs::write(root.join("target/out"), "artifact").unwrap();
    assert_eq!(tree_fingerprint(root, "cargo test", "").unwrap(), ignored);
}

#[test]
fn completion_labels_yield_exit_codes_only_for_normal_exits() {
    assert_eq!(completion_exit_code("exited (exit code 0)"), Some(0));
    assert_eq!(
        completion_exit_code("exited (exit code 101); boom"),
        Some(101)
    );
    assert_eq!(completion_exit_code("exited (killed by signal 9)"), None);
    assert_eq!(completion_exit_code("running"), None);
}

#[test]
fn shared_text_labels_the_result_as_a_peer_observation() {
    let entry = RunEntry {
        owner: "0".repeat(32),
        session_id: "abc".into(),
        command: "cargo test".into(),
        fingerprint: "f".into(),
        status: RunStatus::Failed,
        exit_code: Some(101),
        summary: "error[E0433]".into(),
        artifact: Some("artifact://log".into()),
        started_unix: 0,
        finished_unix: Some(now()),
    };
    let text = shared_result_text(&entry);
    for needle in [
        "not run here",
        "abc",
        "failed (exit code 101)",
        "artifact://log",
        "error[E0433]",
        "Run the same command again",
    ] {
        assert!(text.contains(needle), "{needle}: {text}");
    }
}

#[test]
fn adopted_checks_withdraw_after_edits_and_peer_delivery_rechecks_even_external_changes() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    std::fs::create_dir_all(root.join("sub")).unwrap();
    let layout = Layout::with_user_dir(&root, temp.path().join("private")).unwrap();
    let local = Participant::join(&layout, "local").unwrap();
    let peer = Participant::join(&layout, "other").unwrap();
    git(&root, &["init", "-q"]);
    let file = root.join("sub/lib.rs");
    std::fs::write(&file, "before").unwrap();
    git(&root, &["add", "."]);
    git(&root, &["commit", "-qm", "init"]);
    let run = |command: &str, job: Option<&str>| Pending {
        command: command.into(),
        cwd: "sub".into(),
        fingerprint: tree_fingerprint(&root, command, "sub").unwrap(),
        job: job.map(str::to_owned),
    };
    let adopted = run("cargo check", Some("local-check"));
    let joined = run("cargo test", None);
    local
        .begin_run("local", &adopted.command, &adopted.fingerprint)
        .unwrap();
    peer.begin_run("other", &joined.command, &joined.fingerprint)
        .unwrap();
    let mut state = State {
        jobs: vec![adopted],
        joined: vec![joined],
        ..Default::default()
    };
    assert!(state.poll(&local, &root, 1).is_empty());
    assert_eq!(peer.running_runs().unwrap().len(), 1);
    let joined = &state.joined[0];
    peer.finish_run(
        &joined.command,
        &joined.fingerprint,
        Some(RunResult {
            exit_code: 0,
            summary: "old-pass-marker",
            artifact: None,
            unchanged: true,
        }),
    )
    .unwrap();
    std::fs::write(&file, "after").unwrap();
    let notices = state.poll(&local, &root, 1);
    assert_eq!(notices.len(), 1);
    assert!(!notices[0].contains("old-pass-marker"));
    assert!(state.joined.is_empty());
    assert_eq!(state.poll(&local, &root, 2).len(), 1);
    assert!(peer.running_runs().unwrap().is_empty());
    std::fs::write(&file, "before").unwrap();
    assert!(state.poll(&local, &root, 3).is_empty());
    assert!(state.jobs.is_empty());
}
