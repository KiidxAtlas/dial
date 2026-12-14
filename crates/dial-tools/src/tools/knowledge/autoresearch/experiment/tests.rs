use super::*;
#[test]
fn parses_metrics() {
    assert_eq!(parse_metric("ASI score=3.25", "score"), Some(3.25));
    assert_eq!(parse_metric("{\"score\":4}", "score"), Some(4.0));
    assert_eq!(parse_metric("score=NaN", "score"), None);
    assert_eq!(
        parse_metric("epoch 2 val_bpb: 1.234 (best)", r"val_bpb:\s*([0-9.eE+-]+)"),
        Some(1.234)
    );
    assert_eq!(
        parse_metric("throughput: 42.5 tok/s", "throughput"),
        Some(42.5)
    );
    assert_eq!(parse_metric("[unclosed=1", "[unclosed"), Some(1.0));
}

#[test]
fn direction_is_max_or_min_only() {
    assert!(parse_direction("MAX").unwrap());
    assert!(!parse_direction(" min ").unwrap());
    assert!(parse_direction("maximize").is_err());
    assert!(parse_direction("").is_err());
}

fn git(root: &Path, args: &[&str]) {
    let status = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args([
            "-c",
            "user.name=Dial",
            "-c",
            "user.email=dial@example.invalid",
        ])
        .args(args)
        .status()
        .expect("git runs");
    assert!(status.success(), "git {args:?} failed");
}

#[test]
fn runs_refuse_a_dirty_tree_and_exit_returns_to_the_origin_branch() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    let state = dir.path().join("state");
    fs::create_dir(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    crate::tools::testkit::disable_inherited_git_filters(&root);
    fs::write(root.join("f.txt"), "1\n").unwrap();
    git(&root, &["add", "f.txt"]);
    git(&root, &["commit", "-q", "-m", "base"]);
    init(&root, &state, "speed", "echo metric=1", "metric", true).unwrap();
    assert_eq!(current(&state).unwrap().unwrap().origin, "main");
    fs::write(root.join("dirty.txt"), "x").unwrap();
    let error = run(&root, &state).unwrap_err().to_string();
    assert!(
        error.contains("uncommitted changes") && error.contains("git stash"),
        "{error}"
    );
    fs::remove_file(root.join("dirty.txt")).unwrap();
    assert!(exit(&root, &state).unwrap().starts_with("Returned to main"));
    assert_eq!(
        run_checked(&root, &["branch", "--show-current"], false)
            .unwrap()
            .trim(),
        "main"
    );
}

#[test]
fn shared_experiment_inspects_only_matching_saved_branch_without_initializing_state() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    let state = dir.path().join("state");
    fs::create_dir(&root).unwrap();
    assert_eq!(
        inspect_branch(&root, &state, Inspection::Status).unwrap(),
        "No stored autoresearch experiments."
    );
    assert!(!state.exists());
    git(&root, &["init", "-q", "-b", "main"]);
    crate::tools::testkit::disable_inherited_git_filters(&root);
    git(&root, &["commit", "--allow-empty", "-q", "-m", "base"]);
    let conn = db(&state).unwrap();
    conn.execute_batch(
        "INSERT INTO experiment(name,benchmark,metric,maximize,branch,notes) VALUES
        ('local','not executed','speed',1,'main','local note'),
        ('foreign','not executed','speed',1,'other','other note');
        INSERT INTO runs(experiment,metric,output,commit_id,kept,at) VALUES
        ('local',1,'private output','local-commit',1,0),
        ('foreign',9,'private output','other-commit',1,0);",
    )
    .unwrap();
    drop(conn);
    assert_eq!(
        inspect_branch(&root, &state, Inspection::Status).unwrap(),
        "local · speed (max) · main"
    );
    assert_eq!(
        inspect_branch(&root, &state, Inspection::Notes).unwrap(),
        "local note"
    );
    assert_eq!(
        inspect_branch(&root, &state, Inspection::Log).unwrap(),
        "#1 1 · local-commit · best"
    );
    git(&root, &["switch", "-q", "-c", "unrelated"]);
    assert_eq!(
        inspect_branch(&root, &state, Inspection::Notes).unwrap(),
        "No stored experiment for branch unrelated."
    );
}

#[test]
fn clean_check_preserves_the_git_inspection_error() {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-q", "-b", "main"]);
    crate::tools::testkit::disable_inherited_git_filters(dir.path());
    // Filter drivers are disabled per read; a text-conversion driver is still refused.
    git(
        dir.path(),
        &["config", "diff.audit.textconv", "executable-filter"],
    );
    let cause = run_checked(dir.path(), &["status", "--porcelain"], false)
        .unwrap_err()
        .to_string();
    let error = ensure_clean(dir.path(), "benchmark")
        .unwrap_err()
        .to_string();
    assert!(error.contains(&cause), "cause: {cause}; error: {error}");
}

#[test]
fn policy_parses_caps_and_stops_on_patience_or_the_iteration_cap() {
    let policy = Policy::parse("").unwrap();
    assert_eq!(
        (policy.max_iterations, policy.patience),
        (Policy::DEFAULT_ITERATIONS, Policy::DEFAULT_PATIENCE)
    );
    let mut policy = Policy::parse("4 --patience 2").unwrap();
    assert_eq!((policy.max_iterations, policy.patience), (4, 2));
    assert!(Policy::parse("0").is_err());
    assert!(Policy::parse("--patience").is_err());
    assert!(Policy::parse("many").is_err());
    assert!(Policy::parse("101").is_err());

    assert_eq!(policy.next(), 1);
    assert_eq!(policy.record(Verdict::Reverted), None);
    // A kept run resets patience.
    assert_eq!(policy.record(Verdict::Kept), None);
    assert_eq!(policy.record(Verdict::NoChange), None);
    assert_eq!(policy.next(), 4);
    let stop = policy.record(Verdict::Crashed).unwrap();
    assert!(stop.contains("without improvement"), "{stop}");

    let mut capped = Policy::parse("2 --patience 5").unwrap();
    assert_eq!(capped.record(Verdict::Kept), None);
    assert!(capped.record(Verdict::Kept).unwrap().contains("cap of 2"));
}

#[test]
fn evaluate_keeps_improvements_and_reverts_everything_else() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    let state = dir.path().join("state");
    fs::create_dir(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    crate::tools::testkit::disable_inherited_git_filters(&root);
    git(&root, &["config", "user.name", "Dial"]);
    git(&root, &["config", "user.email", "dial@example.invalid"]);
    fs::write(root.join("score.txt"), "score=5\n").unwrap();
    git(&root, &["add", "score.txt"]);
    git(&root, &["commit", "-q", "-m", "base"]);
    init(&root, &state, "speed", "cat score.txt", "score", true).unwrap();
    // The embedded shell re-executes the current binary, which in a unit test is the test harness.
    let ws = crate::tools::Workspace::new(&root)
        .unwrap()
        .with_shell_backend(crate::config::types::ShellBackend::System);
    let baseline = ensure_baseline(&ws, &state).unwrap().unwrap();
    assert_eq!(baseline.metric, 5.0);
    assert!(ensure_baseline(&ws, &state).unwrap().is_none());

    // An improvement is committed and kept.
    let start = head(&root).unwrap();
    fs::write(root.join("score.txt"), "score=7\n").unwrap();
    let kept = evaluate(&ws, &state, &start, 1).unwrap();
    assert_eq!(kept.verdict, Verdict::Kept);
    assert_eq!(kept.metric, Some(7.0));
    assert_eq!(head(&root).unwrap(), kept.commit.clone().unwrap());
    assert_eq!(best(&state).unwrap(), Some(7.0));

    // A regression, including a new file, is reverted to the iteration's start.
    let start = head(&root).unwrap();
    fs::write(root.join("score.txt"), "score=6\n").unwrap();
    fs::write(root.join("extra.txt"), "x").unwrap();
    let reverted = evaluate(&ws, &state, &start, 2).unwrap();
    assert_eq!(reverted.verdict, Verdict::Reverted);
    assert_eq!(head(&root).unwrap(), start);
    assert_eq!(
        fs::read_to_string(root.join("score.txt")).unwrap(),
        "score=7\n"
    );
    assert!(!root.join("extra.txt").exists());

    // A broken benchmark output is a crash and is reverted too.
    fs::write(root.join("score.txt"), "no metric\n").unwrap();
    let crashed = evaluate(&ws, &state, &start, 3).unwrap();
    assert_eq!(crashed.verdict, Verdict::Crashed);
    assert!(crashed.detail.contains("metric"), "{}", crashed.detail);
    assert_eq!(head(&root).unwrap(), start);

    // Nothing changed: nothing is measured.
    let unchanged = evaluate(&ws, &state, &start, 4).unwrap();
    assert_eq!(unchanged.verdict, Verdict::NoChange);

    // Leaving the experiment branch stops the loop without touching the tree.
    git(&root, &["switch", "-q", "main"]);
    let error = evaluate(&ws, &state, &start, 5).unwrap_err().to_string();
    assert!(error.contains("not the experiment branch"), "{error}");

    git(&root, &["switch", "-q", "autoresearch/speed"]);
    let prompt = iteration_prompt(&state, 6, 10).unwrap();
    assert!(prompt.contains("iteration 6 of 10") && prompt.contains("maximize `score`"));
    assert!(prompt.contains("Best so far: 7"), "{prompt}");
}

#[test]
fn shared_experiment_notes_pin_the_branch_and_refuse_stale_or_cancelled_replacement() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    let state = dir.path().join("state");
    fs::create_dir(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    crate::tools::testkit::disable_inherited_git_filters(&root);
    git(&root, &["commit", "--allow-empty", "-q", "-m", "base"]);
    let cancel = AtomicBool::new(false);
    let replace = |notes: &str| {
        ReviewedPlan::preview(
            &root,
            &state,
            ReviewedChange::ReplaceNotes {
                notes: notes.into(),
            },
            &cancel,
        )
    };
    assert!(replace("missing").is_err());
    assert!(!state.exists());
    init(&root, &state, "first", "not executed", "speed", true).unwrap();
    update_notes(&state, "old").unwrap();
    init(&root, &state, "second", "not executed", "speed", true).unwrap();
    update_notes(&state, "unrelated").unwrap();
    git(&root, &["switch", "-q", "autoresearch/first"]);
    assert!(replace(&"é".repeat(2049)).is_err());

    let plan = replace("reviewed").unwrap();
    assert_eq!(
        inspect_branch(&root, &state, Inspection::Notes).unwrap(),
        "old"
    );
    cancel.store(true, Ordering::SeqCst);
    assert!(plan.apply(&root, &state, &cancel).is_err());
    cancel.store(false, Ordering::SeqCst);
    assert_eq!(
        inspect_branch(&root, &state, Inspection::Notes).unwrap(),
        "old"
    );

    let plan = replace("stale").unwrap();
    replace("intervening")
        .unwrap()
        .apply(&root, &state, &cancel)
        .unwrap();
    assert!(plan.apply(&root, &state, &cancel).is_err());
    assert_eq!(
        inspect_branch(&root, &state, Inspection::Notes).unwrap(),
        "intervening"
    );

    let plan = replace("wrong branch").unwrap();
    git(&root, &["switch", "-q", "autoresearch/second"]);
    assert!(plan.apply(&root, &state, &cancel).is_err());
    assert_eq!(
        inspect_branch(&root, &state, Inspection::Notes).unwrap(),
        "unrelated"
    );
}

#[test]
fn shared_experiment_exit_rechecks_cleanliness_and_leaves_experiment_history() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    let state = dir.path().join("state");
    fs::create_dir(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    crate::tools::testkit::disable_inherited_git_filters(&root);
    git(&root, &["commit", "--allow-empty", "-q", "-m", "base"]);
    init(&root, &state, "speed", "not executed", "speed", true).unwrap();
    update_notes(&state, "kept").unwrap();
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let preview = || ReviewedPlan::preview(&root, &state, ReviewedChange::Exit, &cancel);
    let nested = root.join("nested");
    fs::create_dir(&nested).unwrap();
    assert!(ReviewedPlan::preview(&nested, &state, ReviewedChange::Exit, &cancel).is_err());
    let plan = preview().unwrap();
    fs::write(root.join("dirty"), "keep me").unwrap();
    assert!(plan.apply(&root, &state, &cancel).is_err());
    assert_eq!(fs::read_to_string(root.join("dirty")).unwrap(), "keep me");
    assert_eq!(current_branch(&root).unwrap(), "autoresearch/speed");
    fs::remove_file(root.join("dirty")).unwrap();

    let plan = preview().unwrap();
    git(&root, &["switch", "-q", "main"]);
    git(
        &root,
        &["commit", "--allow-empty", "-q", "-m", "origin advanced"],
    );
    git(&root, &["switch", "-q", "autoresearch/speed"]);
    assert!(plan.apply(&root, &state, &cancel).is_err());
    assert_eq!(current_branch(&root).unwrap(), "autoresearch/speed");

    preview().unwrap().apply(&root, &state, &cancel).unwrap();
    assert_eq!(current_branch(&root).unwrap(), "main");
    git(&root, &["switch", "-q", "autoresearch/speed"]);
    assert_eq!(
        inspect_branch(&root, &state, Inspection::Notes).unwrap(),
        "kept"
    );
}
