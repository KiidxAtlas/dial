use super::*;

#[test]
fn inspections_share_read_groups_and_mutations_keep_the_exclusive_boundary() {
    use crate::tools::integrations::ext::Concurrency;
    let git = Git::default();
    for action in READS {
        assert_eq!(
            git.concurrency(&json!({"action":action})),
            Concurrency::Shared,
            "{action}"
        );
    }
    for action in ["add", "commit", "push", "fetch", "unknown"] {
        assert_eq!(
            git.concurrency(&json!({"action":action})),
            Concurrency::Exclusive,
            "{action}"
        );
    }
}

fn repo() -> (tempfile::TempDir, Workspace) {
    let dir = tempfile::tempdir().unwrap();
    let sh = |args: &[&str]| {
        assert!(
            Command::new("git")
                .args(args)
                .current_dir(dir.path())
                .output()
                .unwrap()
                .status
                .success(),
            "{args:?}"
        )
    };
    sh(&["init", "-q", "-b", "main"]);
    sh(&["config", "user.name", "t"]);
    sh(&["config", "user.email", "t@t"]);
    sh(&["config", "commit.gpgsign", "false"]);
    crate::tools::testkit::disable_inherited_git_filters(dir.path());
    std::fs::write(dir.path().join("a.txt"), "one\n").unwrap();
    sh(&["add", "a.txt"]);
    sh(&["commit", "-q", "-m", "init", "--no-verify"]);
    let ws = Workspace::new(dir.path()).unwrap();
    (dir, ws)
}

fn call(ws: &Workspace, args: Value) -> ToolOutput {
    dispatch(ws, &args, false, &NEVER_CANCELLED).unwrap_or_else(ToolOutput::err)
}

#[test]
fn reviewed_index_contention_preserves_foreign_lock_and_honors_cancel() {
    let (_dir, ws) = repo();
    let root = ws.root();
    let version = reviewed::IndexVersion::capture(root, &NEVER_CANCELLED).unwrap();
    let path = root.join(".git/index.lock");
    std::fs::write(&path, b"other writer").unwrap();
    let Err(error) = version.lock(&NEVER_CANCELLED) else {
        panic!("foreign lock was acquired")
    };
    assert!(error.contains("do not delete"), "{error}");
    let Err(error) = version.lock(&AtomicBool::new(true)) else {
        panic!("cancel ignored")
    };
    assert!(error.contains("cancel"), "{error}");
    assert_eq!(std::fs::read(&path).unwrap(), b"other writer");
    std::fs::remove_file(&path).unwrap();
    drop(version.lock(&NEVER_CANCELLED).unwrap());
    assert!(!path.exists());
}

#[test]
fn status_paths_never_widens_the_requested_scope() {
    let (dir, ws) = repo();
    for name in ["a.txt", "file[1].txt", "file1.txt"] {
        std::fs::write(dir.path().join(name), "changed\n").unwrap();
    }
    let result = call(
        &ws,
        json!({"action":"status", "paths":["a.txt", "file[1].txt"]}),
    );
    assert!(!result.is_error, "{}", result.text);
    assert!(result.text.contains("a.txt") && result.text.contains("file[1].txt"));
    assert!(!result.text.contains("file1.txt"), "{}", result.text);
    for fields in [
        json!({"paths":[]}),
        json!({"paths":["a.txt", 3]}),
        json!({"paths":[""]}),
        json!({"path":"a.txt","paths":["file1.txt"]}),
    ] {
        let mut args = fields;
        args["action"] = json!("status");
        assert!(call(&ws, args.clone()).is_error, "{args}");
    }
}

#[test]
fn split_versions_follow_native_status_and_diff_scopes() {
    let (dir, ws) = repo();
    let write = |name: &str, contents: &str| {
        std::fs::write(dir.path().join(name), contents).unwrap();
    };
    write("a.txt", "staged version\n");
    write("outside.txt", "outside index\n");
    let staged = call(
        &ws,
        json!({"action":"add", "paths":["a.txt", "outside.txt"]}),
    );
    assert!(!staged.is_error, "{}", staged.text);
    write("a.txt", "unstaged version\n");
    write("outside.txt", "outside worktree\n");
    const NOTE: &str = "Staged and unstaged changes";

    // Force Git in a colocated layout; default jj routing and its refusal to show a staged
    // diff should not depend on whether a jj executable is installed.
    std::fs::create_dir(dir.path().join(".jj")).unwrap();
    let jj = call(&ws, json!({"action":"diff", "staged":true}));
    assert!(
        jj.is_error && jj.text.contains("jj has no staging area"),
        "{}",
        jj.text
    );

    for (mut args, primary_output, comparison) in [
        (
            json!({"action":"status", "paths":["a.txt"]}),
            "MM a.txt",
            "diff` compares index → worktree",
        ),
        (
            json!({"action":"diff", "path":"a.txt"}),
            "+unstaged version",
            "This diff compares index → worktree",
        ),
        (
            json!({"action":"diff", "paths":["a.txt"], "staged":true}),
            "+staged version",
            "This diff compares HEAD → index",
        ),
        (
            json!({"action":"diff", "path":"a.txt", "name_only":true}),
            "a.txt",
            "This diff compares index → worktree",
        ),
    ] {
        args["vcs"] = json!("git");
        assert!(!Git::default().needs_approval(&args));
        let result = call(&ws, args);
        assert!(!result.is_error, "{}", result.text);
        let (body, context) = result
            .text
            .split_once(NOTE)
            .unwrap_or_else(|| panic!("{}", result.text));
        assert!(body.contains(primary_output), "{body}");
        assert!(
            context.contains("1 path(s)")
                && context.contains("MM a.txt")
                && context.contains(comparison),
            "{context}"
        );
        assert!(!result.text.contains("outside.txt"), "{}", result.text);
    }
    let compared = call(
        &ws,
        json!({"action":"diff", "base":"HEAD", "path":"a.txt", "vcs":"git"}),
    );
    assert!(
        !compared.is_error && compared.text.contains("+unstaged version"),
        "{}",
        compared.text
    );
    assert!(!compared.text.contains(NOTE), "{}", compared.text);

    let staged_again = call(&ws, json!({"action":"add", "paths":["a.txt"]}));
    assert!(!staged_again.is_error, "{}", staged_again.text);
    let one_side = call(
        &ws,
        json!({"action":"diff", "staged":true, "path":"a.txt", "vcs":"git"}),
    );
    assert!(
        !one_side.is_error && one_side.text.contains("+unstaged version"),
        "{}",
        one_side.text
    );
    assert!(!one_side.text.contains(NOTE), "{}", one_side.text);
}

#[test]
fn read_and_write_flow() {
    let (dir, ws) = repo();
    std::fs::write(dir.path().join("a.txt"), "one\ntwo\n").unwrap();
    std::fs::write(dir.path().join("b.txt"), "new\n").unwrap();
    assert!(call(&ws, json!({"action":"status"})).text.contains("a.txt"));
    assert!(
        call(&ws, json!({"action":"diff","path":"a.txt"}))
            .text
            .contains("+two")
    );
    assert!(!call(&ws, json!({"action":"add","paths":["a.txt","b.txt"]})).is_error);
    assert!(
        call(&ws, json!({"action":"diff","staged":true}))
            .text
            .contains("+new")
    );
    assert!(!call(&ws, json!({"action":"unstage","paths":["b.txt"]})).is_error);
    let commit = call(&ws, json!({"action":"commit","message":"second"}));
    assert!(!commit.is_error, "{}", commit.text);
    assert!(
        call(&ws, json!({"action":"log","limit":5}))
            .text
            .contains("second")
    );
    assert!(
        call(&ws, json!({"action":"show","rev":"HEAD"}))
            .text
            .contains("second")
    );
    assert!(
        call(&ws, json!({"action":"status"})).text.contains("b.txt"),
        "unstaged file stays out of the commit"
    );
    assert!(!call(&ws, json!({"action":"branch_create","name":"feature/x"})).is_error);
    assert!(
        call(&ws, json!({"action":"branches"}))
            .text
            .contains("feature/x")
    );
    assert!(!call(&ws, json!({"action":"switch","name":"main"})).is_error);
}

#[test]
fn reflog_finds_abandoned_head_without_mutating_history() {
    let (dir, ws) = repo();
    for args in [
        vec!["checkout", "--detach", "HEAD"],
        vec!["commit", "--allow-empty", "--no-verify", "-m", "lost work"],
        vec!["checkout", "main"],
    ] {
        let output = Command::new("git")
            .args(["-c", "core.hooksPath=/dev/null"])
            .args(&args)
            .current_dir(dir.path())
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
    }
    let log_path = dir.path().join(".git/logs/HEAD");
    let before = std::fs::read(&log_path).unwrap();
    let history = call(&ws, json!({"action":"log"}));
    assert!(!history.is_error, "{}", history.text);
    assert!(!history.text.contains("lost work"), "{}", history.text);

    let reflog = call(&ws, json!({"action":"reflog"}));
    assert!(!reflog.is_error, "{}", reflog.text);
    assert!(reflog.text.contains("HEAD@{1}"), "{}", reflog.text);
    assert!(reflog.text.contains("commit: lost work"), "{}", reflog.text);
    let recovered = call(&ws, json!({"action":"show","rev":"HEAD@{1}"}));
    assert!(!recovered.is_error, "{}", recovered.text);
    assert!(recovered.text.contains("lost work"), "{}", recovered.text);

    let latest = call(&ws, json!({"action":"reflog","limit":1}));
    assert!(!latest.is_error, "{}", latest.text);
    assert_eq!(latest.text.lines().count(), 1, "{}", latest.text);
    assert!(latest.text.contains("HEAD@{0}"), "{}", latest.text);
    assert_eq!(std::fs::read(log_path).unwrap(), before);
    assert!(!Git::default().needs_approval(&json!({"action":"reflog"})));
}

#[test]
fn hostile_arguments_are_refused() {
    let (_dir, ws) = repo();
    for rev in ["--output=/tmp/x", "-p", "a..b", "x y", ""] {
        assert!(
            call(&ws, json!({"action":"show","rev":rev})).is_error,
            "{rev}"
        );
    }
    assert!(call(&ws, json!({"action":"add","paths":["../outside"]})).is_error);
    assert!(
        call(&ws, json!({"action":"add","paths":["--all"]})).is_error,
        "an option-looking path is treated as a path, which does not exist"
    );
    assert!(call(&ws, json!({"action":"push","remote":"--upload-pack=x"})).is_error);
    assert!(call(&ws, json!({"action":"reset"})).is_error);
    assert!(call(&ws, json!({"action":"commit","message":"  "})).is_error);
}

#[test]
fn hooks_run_by_default_and_bypass_is_reported() {
    let (dir, ws) = repo();
    let hook = dir.path().join(".git/hooks/pre-commit");
    std::fs::write(&hook, "#!/bin/sh\ntouch hook-ran\nexit 1\n").unwrap();
    crate::platform::fs::set_mode(&hook, 0o755).unwrap();
    std::fs::write(dir.path().join("c.txt"), "c\n").unwrap();
    assert!(!call(&ws, json!({"action":"add","paths":["c.txt"]})).is_error);
    let blocked = call(&ws, json!({"action":"commit","message":"x"}));
    assert!(
        blocked.is_error,
        "the failing pre-commit hook must block: {}",
        blocked.text
    );
    assert!(
        dir.path().join("hook-ran").exists(),
        "repository hook should run by default"
    );
    std::fs::remove_file(dir.path().join("hook-ran")).unwrap();
    let bypassed = dispatch(
        &ws,
        &json!({"action":"commit","message":"x"}),
        true,
        &NEVER_CANCELLED,
    )
    .unwrap();
    assert!(!bypassed.is_error, "{}", bypassed.text);
    assert!(
        bypassed.text.contains("git.bypass_hooks"),
        "{}",
        bypassed.text
    );
    assert!(
        !dir.path().join("hook-ran").exists(),
        "bypass must skip the hook"
    );
    // Reads never run hooks.
    assert!(!call(&ws, json!({"action":"status"})).is_error);
    assert!(!dir.path().join("hook-ran").exists());
    for (action, asks) in [
        ("status", false),
        ("diff", false),
        ("blame", false),
        ("pr_view", false),
        ("commit", true),
        ("push", true),
        ("add", true),
        ("pr_create", true),
    ] {
        assert_eq!(
            Git::default().needs_approval(&json!({"action":action})),
            asks,
            "{action}"
        );
    }
}

#[test]
fn large_output_drains_fully_and_spills_to_an_artifact() {
    let (dir, ws) = repo();
    let state = tempfile::tempdir().unwrap();
    let ws = ws.with_artifacts(crate::storage::artifact::ArtifactStore::new(state.path()).unwrap());
    // Far beyond the pipe buffer and the old 4×cap read limit that caused SIGPIPE failures.
    let big: String = (0..60_000).map(|i| format!("line {i}\n")).collect();
    std::fs::write(dir.path().join("big.txt"), &big).unwrap();
    assert!(!call(&ws, json!({"action":"add","paths":["big.txt"]})).is_error);
    let commit = dispatch(
        &ws,
        &json!({"action":"commit","message":"big"}),
        true,
        &NEVER_CANCELLED,
    )
    .unwrap();
    assert!(!commit.is_error, "{}", commit.text);
    let show = call(&ws, json!({"action":"show","rev":"HEAD"}));
    assert!(
        !show.is_error,
        "large output must not fail: {}",
        &show.text[show.text.len().saturating_sub(300)..]
    );
    assert!(show.text.len() < crate::tools::vcs::gh_common::MAX_OUTPUT + 1024);
    let uris = crate::storage::artifact::uris(&show.text);
    assert_eq!(
        uris.len(),
        1,
        "{}",
        &show.text[show.text.len().saturating_sub(300)..]
    );
    let probe: Value = serde_json::from_str(
        &ws.artifacts()
            .unwrap()
            .retrieve_bytes(uris[0], 0, 1)
            .unwrap(),
    )
    .unwrap();
    let total = probe["total_bytes"].as_u64().unwrap();
    assert!(
        total > big.len() as u64 + 60_000,
        "artifact must hold the complete output, got {total} bytes"
    );
}

#[test]
fn blame_reports_line_authors() {
    let (_dir, ws) = repo();
    let blame = call(
        &ws,
        json!({"action":"blame","path":"a.txt","start":1,"end":1}),
    );
    assert!(!blame.is_error, "{}", blame.text);
    assert!(blame.text.contains("one"), "{}", blame.text);
    assert!(
        call(
            &ws,
            json!({"action":"blame","path":"a.txt","start":3,"end":1})
        )
        .is_error
    );
}

#[test]
fn parses_porcelain_worktree_blocks() {
    let text = "worktree /r\nHEAD aaa\nbranch refs/heads/main\n\nworktree /r-wt\nHEAD bbb\ndetached\nlocked reason\n\nworktree /bare\nbare\n";
    let trees = parse_worktrees(text);
    assert_eq!(trees.len(), 3);
    assert_eq!(trees[0].path, PathBuf::from("/r"));
    assert_eq!(trees[0].branch.as_deref(), Some("main"));
    assert_eq!(trees[0].head, "aaa");
    assert!(trees[1].detached && trees[1].locked);
    assert_eq!(trees[1].branch, None);
    assert!(trees[2].bare);
}

#[test]
fn worktree_add_list_remove_round_trip() {
    let (_dir, ws) = repo();
    let holder = tempfile::tempdir().unwrap();
    let wt = holder.path().join("wt");
    worktree_add(ws.root(), &wt, "feat/x", "HEAD").unwrap();
    let trees = worktree_list(ws.root()).unwrap();
    assert_eq!(trees.len(), 2);
    assert_eq!(trees[0].branch.as_deref(), Some("main"));
    assert!(trees.iter().any(|t| t.branch.as_deref() == Some("feat/x")));
    worktree_remove(ws.root(), &wt, false).unwrap();
    assert_eq!(worktree_list(ws.root()).unwrap().len(), 1);
    assert!(!wt.exists());
}

#[test]
fn new_worktrees_go_beside_the_checkout_even_for_a_submodule() {
    let (source, _ws) = repo();
    let holder = tempfile::tempdir().unwrap();
    let outer = holder.path().canonicalize().unwrap().join("outer");
    std::fs::create_dir(&outer).unwrap();
    let source = source.path().to_string_lossy().into_owned();
    for args in [
        vec!["init", "-q"],
        vec![
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "--quiet",
            "add",
            source.as_str(),
            "part",
        ],
    ] {
        let status = Command::new("git")
            .args(&args)
            .current_dir(&outer)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }
    let part = outer.join("part");
    let first = outer.join("part-pr-1");
    assert_eq!(worktree_beside(&part, "pr-1").unwrap(), first);
    assert_eq!(free_worktree_beside(&part, "pr-1").unwrap(), first);

    worktree_add(&part, &first, "pr-1", "HEAD").unwrap();
    assert_eq!(
        free_worktree_beside(&part, "pr-1").unwrap(),
        outer.join("part-pr-1-2")
    );
    // A deleted folder that Git still has registered cannot be reused.
    std::fs::remove_dir_all(&first).unwrap();
    assert_eq!(
        free_worktree_beside(&part, "pr-1").unwrap(),
        outer.join("part-pr-1-2")
    );
}

#[test]
fn worktree_remove_refuses_dirty_without_force() {
    let (_dir, ws) = repo();
    let holder = tempfile::tempdir().unwrap();
    let wt = holder.path().join("dirty");
    worktree_add(ws.root(), &wt, "dirty", "HEAD").unwrap();
    std::fs::write(wt.join("a.txt"), "changed\n").unwrap();
    assert!(worktree_remove(ws.root(), &wt, false).is_err());
    worktree_remove(ws.root(), &wt, true).unwrap();
    assert!(!wt.exists());
}

#[test]
fn shared_worktrees_leave_source_edits_and_refuse_all_destination_changes() {
    let (_dir, ws) = repo();
    let holder = tempfile::tempdir().unwrap();
    let worktree = holder.path().join("target with space");
    std::fs::create_dir(&worktree).unwrap();
    std::fs::write(ws.root().join("a.txt"), "source edit\n").unwrap();
    std::fs::write(ws.root().join(".git/info/exclude"), "ignored.tmp\n").unwrap();
    worktree_add_clean(ws.root(), &worktree, "new/branch").unwrap();
    assert_eq!(
        std::fs::read_to_string(worktree.join("a.txt")).unwrap(),
        "one\n"
    );
    for (name, restored) in [
        ("a.txt", Some("one\n")),
        ("untracked.txt", None),
        ("ignored.tmp", None),
    ] {
        let file = worktree.join(name);
        std::fs::write(&file, "destination edit\n").unwrap();
        assert!(
            worktree_remove_clean(ws.root(), &worktree).is_err(),
            "{name}"
        );
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "destination edit\n"
        );
        match restored {
            Some(text) => std::fs::write(&file, text).unwrap(),
            None => std::fs::remove_file(&file).unwrap(),
        }
    }
    worktree_remove_clean(ws.root(), &worktree).unwrap();
    assert!(!worktree.exists());
    assert_eq!(
        std::fs::read_to_string(ws.root().join("a.txt")).unwrap(),
        "source edit\n"
    );
    assert!(
        run_checked(
            ws.root(),
            &["show-ref", "--verify", "refs/heads/new/branch"],
            false
        )
        .is_ok()
    );
}

#[test]
fn shared_worktree_mutation_refuses_executable_checkout_filters() {
    let (_dir, ws) = repo();
    let holder = tempfile::tempdir().unwrap();
    run_checked(
        ws.root(),
        &["config", "filter.fixture.smudge", "must-not-run"],
        true,
    )
    .unwrap();
    let error =
        worktree_add_clean(ws.root(), &holder.path().join("target"), "no-filters").unwrap_err();
    assert!(error.contains("Git conversion filters are configured"));
    assert_eq!(worktree_list(ws.root()).unwrap().len(), 1);
    assert!(
        run_checked(
            ws.root(),
            &["show-ref", "--verify", "refs/heads/no-filters"],
            false
        )
        .is_err()
    );
}

#[test]
fn guarded_carry_preserves_raw_tracked_bytes_and_skips_ignored_files() {
    let (_dir, ws) = repo();
    let holder = tempfile::tempdir().unwrap();
    let target = holder.path().canonicalize().unwrap().join("carried");
    let raw = b"not UTF-8 \xff\n";
    std::fs::write(ws.root().join("a.txt"), raw).unwrap();
    // Explicitly include the fixture scratch tree even if the developer's Git excludes it.
    let scratch_name = crate::workspace_copy::SCRATCH_DIR;
    std::fs::write(
        ws.root().join(".gitignore"),
        format!("ignored.bin\n!/{scratch_name}/\n!/{scratch_name}/**\n"),
    )
    .unwrap();
    std::fs::write(ws.root().join("ignored.bin"), "ignored").unwrap();
    let scratch = ws.root().join(crate::workspace_copy::SCRATCH_DIR);
    let leases = scratch.join("cargo-target/.leases");
    std::fs::create_dir_all(&leases).unwrap();
    std::fs::File::create(leases.join("owner"))
        .unwrap()
        .set_len(MAX_CAPTURE as u64 + 1)
        .unwrap();
    std::fs::write(scratch.join("ordinary.txt"), "ordinary untracked content").unwrap();
    assert!(worktree_add_guarded_carry(ws.root(), &target, "carried").unwrap());
    assert_eq!(std::fs::read(target.join("a.txt")).unwrap(), raw);
    assert_eq!(std::fs::read(ws.root().join("a.txt")).unwrap(), raw);
    assert!(target.join(".gitignore").is_file());
    assert!(!target.join("ignored.bin").exists());
    let target_scratch = target.join(crate::workspace_copy::SCRATCH_DIR);
    assert!(!target_scratch.join("cargo-target").exists());
    assert_eq!(
        std::fs::read_to_string(target_scratch.join("ordinary.txt")).unwrap(),
        "ordinary untracked content"
    );
    assert!(ws.root().join("ignored.bin").is_file());
}

#[cfg(unix)]
#[test]
fn guarded_carry_refuses_untracked_links_and_filters_before_creating_a_branch() {
    let (_dir, ws) = repo();
    let holder = tempfile::tempdir().unwrap();
    let target = holder.path().canonicalize().unwrap().join("not-created");
    let outside = holder.path().join("outside");
    let link = ws.root().join("untracked-link");
    std::fs::write(&outside, "outside content").unwrap();
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    let error = worktree_add_guarded_carry(ws.root(), &target, "refused").unwrap_err();
    assert!(
        error.contains("cannot safely carry untracked path untracked-link"),
        "{error}"
    );
    assert_eq!(std::fs::read_link(&link).unwrap(), outside);
    std::fs::remove_file(link).unwrap();
    run_checked(
        ws.root(),
        &["config", "filter.fixture.smudge", "must-not-run"],
        true,
    )
    .unwrap();
    let error = worktree_add_guarded_carry(ws.root(), &target, "refused").unwrap_err();
    assert!(
        error.contains("Git conversion filters are configured"),
        "{error}"
    );
    assert!(!target.exists());
    assert_eq!(worktree_list(ws.root()).unwrap().len(), 1);
    assert!(
        run_checked(
            ws.root(),
            &["show-ref", "--verify", "refs/heads/refused"],
            false
        )
        .is_err()
    );
}

#[test]
fn worktree_add_keep_changes_carries_tracked_and_untracked_edits() {
    let (_dir, ws) = repo();
    std::fs::write(ws.root().join("a.txt"), "edited\n").unwrap();
    std::fs::write(ws.root().join("new.txt"), "fresh\n").unwrap();
    let holder = tempfile::tempdir().unwrap();
    let wt = holder.path().join("kept");
    assert!(worktree_add_keep_changes(ws.root(), &wt, "kept").unwrap());
    assert_eq!(
        std::fs::read_to_string(wt.join("a.txt")).unwrap(),
        "edited\n"
    );
    assert_eq!(
        std::fs::read_to_string(wt.join("new.txt")).unwrap(),
        "fresh\n"
    );
    assert_eq!(
        std::fs::read_to_string(ws.root().join("a.txt")).unwrap(),
        "edited\n"
    );
}

#[cfg(any(unix, windows))]
#[test]
fn worktree_add_keep_changes_keeps_untracked_symlinks_as_links() {
    let (_dir, ws) = repo();
    let outside = tempfile::tempdir().unwrap();
    let target = outside.path().join("secret.txt");
    std::fs::write(&target, "outside\n").unwrap();
    let file = ws.root().join("file-link");
    let dir = ws.root().join("dir-link");
    // A dangling directory link tests that Windows uses the stored type, not target metadata.
    let missing = outside.path().join("missing-dir");
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&target, &file).unwrap();
        std::os::unix::fs::symlink(&missing, &dir).unwrap();
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::{symlink_dir, symlink_file};
        if let Err(error) = symlink_file(&target, &file) {
            // Windows needs Developer Mode or SeCreateSymbolicLinkPrivilege to make the fixture.
            assert_eq!(error.raw_os_error(), Some(1314), "{error}");
            eprintln!("worktree symlink fixture unavailable: {error}");
            return;
        }
        symlink_dir(&missing, &dir).unwrap();
        run_checked(ws.root(), &["config", "core.symlinks", "true"], true).unwrap();
    }
    let holder = tempfile::tempdir().unwrap();
    let wt = holder.path().join("links");
    assert!(worktree_add_keep_changes(ws.root(), &wt, "links").unwrap());
    for source in [file, dir] {
        let copied = wt.join(source.file_name().unwrap());
        let original_kind = std::fs::symlink_metadata(&source).unwrap().file_type();
        let copied_kind = std::fs::symlink_metadata(&copied).unwrap().file_type();
        assert_eq!(copied_kind, original_kind, "{}", copied.display());
        assert_eq!(
            std::fs::read_link(copied).unwrap(),
            std::fs::read_link(source).unwrap()
        );
    }
}

#[test]
fn clean_source_checkout_reverts_tracked_edits_and_removes_untracked_files() {
    let (_dir, ws) = repo();
    std::fs::write(ws.root().join("a.txt"), "edited\n").unwrap();
    std::fs::write(ws.root().join("new.txt"), "fresh\n").unwrap();
    clean_source_checkout(ws.root()).unwrap();
    assert_eq!(
        std::fs::read_to_string(ws.root().join("a.txt")).unwrap(),
        "one\n"
    );
    assert!(!ws.root().join("new.txt").exists());
}

#[test]
fn jj_file_escapes_as_a_jj_string_literal() {
    assert_eq!(jj_file("src/a.rs"), r#"file:"src/a.rs""#);
    assert_eq!(
        jj_file("we\"ird\\na\u{e9}me.rs"),
        "file:\"we\\\"ird\\\\na\u{e9}me.rs\""
    );
    assert_eq!(jj_file("a\tb\n\u{1b}\u{1}"), r#"file:"a\tb\n\e\x01""#);
}

#[test]
fn large_status_reports_counts_samples_and_retains_every_path() {
    let (dir, ws) = repo();
    let state = tempfile::tempdir().unwrap();
    let ws = ws.with_artifacts(crate::storage::artifact::ArtifactStore::new(state.path()).unwrap());
    std::fs::write(dir.path().join("a.txt"), "changed\n").unwrap();
    std::fs::create_dir(dir.path().join("new")).unwrap();
    for i in 0..120 {
        std::fs::write(dir.path().join(format!("new/{i:03}.txt")), "new\n").unwrap();
    }
    let output = call(&ws, json!({"action":"status"}));
    assert!(!output.is_error, "{}", output.text);
    assert!(
        output.text.contains("Status: 121 entries"),
        "{}",
        output.text
    );
    assert!(output.text.contains("\" M\"=1"), "{}", output.text);
    assert!(output.text.contains("\"??\"=120"), "{}", output.text);
    assert!(output.text.contains("Sample paths (first 20)"));
    assert!(!output.text.contains("new/119.txt"));
    assert!(output.text.len() < 4096);
    let uris = crate::storage::artifact::uris(&output.text);
    assert_eq!(uris.len(), 1);
    let retained = ws.artifacts().unwrap().retrieve(uris[0], 1, 500).unwrap();
    assert!(retained.contains("new/119.txt"), "{retained}");
    for i in 0..120 {
        assert!(
            retained.contains(&format!("?? new/{i:03}.txt")),
            "missing retained path {i}: {retained}"
        );
    }
    let scoped = call(&ws, json!({"action":"status", "path":"new/119.txt"}));
    assert!(!scoped.is_error, "{}", scoped.text);
    assert!(scoped.text.contains("?? new/119.txt"));
    assert!(!scoped.text.contains("a.txt"));
    assert!(!scoped.text.contains("new/000.txt"));
    assert!(call(&ws, json!({"action":"status", "path":"../outside"})).is_error);
}

#[test]
fn status_without_artifacts_keeps_complete_evidence_inline() {
    let (_dir, ws) = repo();
    let text = format!(
        "## main\n{}",
        (0..500)
            .map(|i| format!("?? path-{i:03}.txt\n"))
            .collect::<String>()
    );
    let output = status_output(&ws, &text);
    assert!(output.contains(&text));
    assert!(output.contains("no artifact store"));
    assert!(output.contains("complete status returned inline"));
    assert!(!output.contains("Sample only"));
}

#[test]
fn status_sample_bounds_individual_paths_without_splitting_utf8() {
    let (_dir, ws) = repo();
    let state = tempfile::tempdir().unwrap();
    let ws = ws.with_artifacts(crate::storage::artifact::ArtifactStore::new(state.path()).unwrap());
    let text = format!("## main\n?? {}\n", "界".repeat(5000));
    let output = status_output(&ws, &text);
    assert!(output.contains("Status: 1 entries"));
    assert!(output.contains("[path shortened]"));
    assert!(!output.contains('\u{fffd}'));
    assert!(output.len() < 2048);
}

#[test]
fn failed_status_retention_keeps_complete_evidence_inline() {
    let (_dir, ws) = repo();
    let state = tempfile::tempdir().unwrap();
    let root = state.path().join("artifacts");
    let store = crate::storage::artifact::ArtifactStore::new(&root).unwrap();
    std::fs::remove_dir(&root).unwrap();
    std::fs::write(&root, "blocked").unwrap();
    let ws = ws.with_artifacts(store);
    let text = format!(
        "## main\n{}",
        (0..500)
            .map(|i| format!("?? path-{i:03}.txt\n"))
            .collect::<String>()
    );
    let output = status_output(&ws, &text);
    assert!(output.contains(&text));
    assert!(output.contains("could not be retained"));
    assert!(!output.contains("Sample only"));
}

#[test]
fn capped_status_artifact_keeps_complete_evidence_inline() {
    let (_dir, ws) = repo();
    let state = tempfile::tempdir().unwrap();
    let store = crate::storage::artifact::ArtifactStore::new(state.path())
        .unwrap()
        .with_limits(&crate::storage::artifact::ArtifactConfig {
            max_bytes: 1024,
            head_bytes: 512,
        });
    let ws = ws.with_artifacts(store);
    let text = format!(
        "## main\n{}",
        (0..500)
            .map(|i| format!("?? path-{i:03}.txt\n"))
            .collect::<String>()
    );
    let output = status_output(&ws, &text);
    assert!(output.contains(&text));
    assert!(output.contains("artifact retention was incomplete"));
    assert!(!output.contains("Sample only"));
}

#[test]
fn host_worktree_reads_disable_executable_filters_without_running_them() {
    for (key, attributes) in [
        ("filter.audit.clean", false),
        ("filter.audit.clean", true),
        ("filter.audit.process", true),
        ("filter.audit.smudge", true),
    ] {
        let (dir, ws) = repo();
        let canary = dir.path().join("filter-ran");
        assert!(
            Command::new("git")
                .args(["config", key, "touch filter-ran; cat"])
                .current_dir(dir.path())
                .status()
                .unwrap()
                .success()
        );
        // `required` would make Git fail when the driver is unavailable; the override clears it.
        assert!(
            Command::new("git")
                .args(["config", "filter.audit.required", "true"])
                .current_dir(dir.path())
                .status()
                .unwrap()
                .success()
        );
        if attributes {
            std::fs::write(dir.path().join(".gitattributes"), "* filter=audit\n").unwrap();
        }
        std::fs::write(dir.path().join("a.txt"), "changed\n").unwrap();
        for action in ["status", "diff"] {
            let result = call(&ws, json!({"action":action}));
            assert!(!result.is_error, "{key} {action}: {}", result.text);
            assert!(
                result.text.contains("a.txt")
                    && result
                        .text
                        .contains("filter drivers not run on this read: audit"),
                "{key} {action}: {}",
                result.text
            );
            // The note names the driver, never the configured command text.
            assert!(!result.text.contains("touch filter-ran"), "{}", result.text);
            assert!(!canary.exists(), "{key} executed during {action}");
            assert!(run_checked(ws.root(), &[action], false).is_ok());
            assert!(!canary.exists());
        }
    }
}

#[test]
fn history_and_ref_reads_disable_filters_through_the_shared_guard() {
    let (dir, ws) = repo();
    let canary = dir.path().join("filter-ran");
    for key in [
        "filter.audit.clean",
        "filter.audit.smudge",
        "filter.audit.process",
    ] {
        assert!(
            Command::new("git")
                .args(["config", key, "touch filter-ran; cat"])
                .current_dir(dir.path())
                .status()
                .unwrap()
                .success()
        );
    }
    std::fs::write(dir.path().join(".gitattributes"), "* filter=audit\n").unwrap();
    for args in [
        json!({"action":"log","limit":1}),
        json!({"action":"reflog","limit":1}),
        json!({"action":"branches"}),
        json!({"action":"show","rev":"HEAD"}),
    ] {
        let result = call(&ws, args.clone());
        assert!(!result.is_error, "{args}: {}", result.text);
        assert!(
            result
                .text
                .contains("filter drivers not run on this read: audit"),
            "{args}: {}",
            result.text
        );
        assert!(!canary.exists(), "{args} executed a filter");
    }
}

#[test]
fn filter_driver_names_are_parsed_and_unsafe_names_are_refused() {
    assert_eq!(filter_driver("filter.lfs.clean").as_deref(), Some("lfs"));
    assert_eq!(filter_driver("filter.a.b.process").as_deref(), Some("a.b"));
    assert_eq!(filter_driver("diff.lfs.textconv"), None);
    assert_eq!(filter_driver("filter.x=y.clean"), None);
    assert_eq!(filter_driver("filter..clean"), None);
    assert_eq!(
        disabled_filter_args(&["lfs".into()]),
        [
            "-c",
            "filter.lfs.clean=",
            "-c",
            "filter.lfs.smudge=",
            "-c",
            "filter.lfs.process=",
            "-c",
            "filter.lfs.required=false"
        ]
    );
}

#[test]
fn host_diff_and_show_refuse_text_conversion_without_running_it() {
    let (dir, ws) = repo();
    assert!(
        Command::new("git")
            .args(["config", "diff.audit.textconv", "touch textconv-ran; cat"])
            .current_dir(dir.path())
            .status()
            .unwrap()
            .success()
    );
    std::fs::write(dir.path().join(".gitattributes"), "a.txt diff=audit\n").unwrap();
    std::fs::write(dir.path().join("a.txt"), "changed\n").unwrap();
    for args in [vec!["diff"], vec!["show", "HEAD", "--", "a.txt"]] {
        assert!(run_checked(ws.root(), &args, false).is_err(), "{args:?}");
        assert!(!dir.path().join("textconv-ran").exists(), "{args:?}");
    }
}

#[cfg(unix)]
#[test]
fn host_diff_disables_repository_external_driver_without_running_it() {
    let (dir, ws) = repo();
    let driver = dir.path().join(".git/audit-external-diff");
    let marker = dir.path().join(".git/external-diff-ran");
    std::fs::write(
        &driver,
        "#!/bin/sh\nprintf called > \"$(dirname \"$0\")/external-diff-ran\"\n",
    )
    .unwrap();
    crate::platform::fs::set_mode(&driver, 0o755).unwrap();
    assert!(
        Command::new("git")
            .args(["config", "diff.external"])
            .arg(&driver)
            .current_dir(dir.path())
            .output()
            .unwrap()
            .status
            .success()
    );
    std::fs::write(dir.path().join("a.txt"), "modified\n").unwrap();
    assert!(
        Command::new("git")
            .args(["diff", "--", "a.txt"])
            .current_dir(dir.path())
            .output()
            .unwrap()
            .status
            .success()
    );
    assert_eq!(std::fs::read_to_string(&marker).unwrap(), "called");
    std::fs::remove_file(&marker).unwrap();
    let output = run_checked(ws.root(), &["diff", "--", "a.txt"], false).unwrap();
    assert!(output.contains("+modified"), "{output}");
    assert!(!marker.exists(), "host diff executed the external driver");
}

#[cfg(unix)]
#[test]
fn host_history_reads_never_execute_repository_signature_verifiers() {
    let (dir, ws) = repo();
    let git = |args: &[&str]| {
        let output = Command::new("git")
            .args(args)
            .current_dir(dir.path())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    };
    let tree = git(&["rev-parse", "HEAD^{tree}"]);
    // Git only needs an armored signature header to dispatch to the configured verifier.
    // This deliberately invalid signature needs neither a real key nor a GPG installation.
    let commit = format!(
        "tree {}\nauthor Test <test@example.invalid> 1700000000 +0000\ncommitter Test <test@example.invalid> 1700000000 +0000\ngpgsig -----BEGIN PGP SIGNATURE-----\n \n ZmFrZQ==\n -----END PGP SIGNATURE-----\n\naudit signed history\n",
        tree.trim()
    );
    let object = dir.path().join(".git/audit-commit");
    std::fs::write(&object, commit).unwrap();
    let oid = git(&[
        "hash-object",
        "-t",
        "commit",
        "-w",
        object.to_str().unwrap(),
    ]);
    git(&["update-ref", "HEAD", oid.trim()]);
    let verifier = dir.path().join(".git/audit-gpg");
    let marker = dir.path().join(".git/signature-verifier-ran");
    std::fs::write(
        &verifier,
        "#!/bin/sh\ncat >/dev/null\nprintf called > \"$(dirname \"$0\")/signature-verifier-ran\"\nexit 1\n",
    )
    .unwrap();
    crate::platform::fs::set_mode(&verifier, 0o755).unwrap();
    git(&["config", "gpg.format", "openpgp"]);
    git(&["config", "gpg.program", verifier.to_str().unwrap()]);
    git(&["config", "log.showSignature", "true"]);

    for args in [&["log", "-1"][..], &["show", "HEAD"][..]] {
        let reference = git(args);
        assert!(
            reference.contains("audit signed history"),
            "{args:?}: {reference}"
        );
        assert_eq!(
            std::fs::read_to_string(&marker).unwrap(),
            "called",
            "unguarded {args:?} must exercise the verifier"
        );
        std::fs::remove_file(&marker).unwrap();
        let guarded = run_checked(ws.root(), args, false).unwrap();
        assert!(
            guarded.contains("audit signed history"),
            "{args:?}: {guarded}"
        );
        assert!(!marker.exists(), "guarded {args:?} executed the verifier");
    }
}

#[test]
fn invalid_git_configuration_fails_closed_on_host_reads() {
    let (dir, ws) = repo();
    std::fs::write(dir.path().join(".git/config"), "[invalid\n").unwrap();
    let result = call(&ws, json!({"action":"status"}));
    assert!(
        result.is_error && result.text.contains("could not be inspected safely"),
        "{}",
        result.text
    );
}

#[test]
fn included_textconv_config_is_refused_and_included_filters_are_disabled() {
    for (key, config, attributes) in [
        (
            "filter.included.clean",
            "[filter \"included\"]\nclean = touch included-ran; cat\n",
            "* filter=included\n",
        ),
        (
            "diff.included.textconv",
            "[diff \"included\"]\ntextconv = touch included-ran; cat\n",
            "* diff=included\n",
        ),
    ] {
        let (dir, ws) = repo();
        let included = dir.path().join("inherited-config");
        std::fs::write(&included, config).unwrap();
        assert!(
            Command::new("git")
                .args(["config", "include.path"])
                .arg(&included)
                .current_dir(dir.path())
                .status()
                .unwrap()
                .success(),
            "{key}"
        );
        std::fs::write(dir.path().join(".gitattributes"), attributes).unwrap();
        std::fs::write(dir.path().join("a.txt"), "modified\n").unwrap();
        // Included filter drivers are disabled for the read; textconv configuration is refused.
        let status = call(&ws, json!({"action":"status"}));
        assert_eq!(
            status.is_error,
            key.starts_with("diff."),
            "{key}: {}",
            status.text
        );
        // `show` reads objects only: a filter driver never runs for it, so only textconv
        // configuration refuses it. The canary below proves no driver executed either way.
        let show = run_checked(ws.root(), &["show", "HEAD"], false);
        assert_eq!(show.is_err(), key.starts_with("diff."), "{key}: {show:?}");
        assert!(!dir.path().join("included-ran").exists(), "{key}");
        assert!(
            Command::new("git")
                .args(["config", key, ""])
                .current_dir(dir.path())
                .status()
                .unwrap()
                .success(),
            "{key}"
        );
        let out = call(&ws, json!({"action":"status"}));
        assert!(
            !out.is_error && out.text.contains("a.txt"),
            "{key}: {}",
            out.text
        );
        let args = &["show", "HEAD", "--", "a.txt"];
        let history = run_checked(ws.root(), args, false).unwrap();
        assert!(history.contains("init"), "{key}: {history}");
        let history = run_read(ws.root(), args, &[], LOCAL_TIMEOUT).unwrap();
        assert!(history.contains("init"), "{key}: {history}");
        assert!(!dir.path().join("included-ran").exists(), "{key}");
    }
}

#[test]
fn global_filter_activated_by_untracked_attributes_is_never_run_by_inspection() {
    let (dir, _ws) = repo();
    let global = dir.path().join("global-config");
    let included = dir.path().join("included-global-config");
    std::fs::write(
        &included,
        "[filter \"global-audit\"]\nclean = touch global-filter-ran; cat\n",
    )
    .unwrap();
    // macOS temp paths reach Git through a symlink (/var -> /private/var); match either spelling so
    // the positive control does not depend on how this Git version resolves the include pattern.
    let mut roots = vec![dir.path().to_path_buf()];
    if let Ok(real) = dir.path().canonicalize()
        && real != dir.path()
        && !real.to_string_lossy().starts_with(r"\\?\")
    {
        roots.push(real);
    }
    for root in &roots {
        let root = root.to_string_lossy().replace('\\', "/");
        assert!(
            Command::new("git")
                .args(["config", "--file"])
                .arg(&global)
                .arg("--add")
                .arg(format!("includeIf.gitdir:{root}/.path"))
                .arg(&included)
                .current_dir(dir.path())
                .output()
                .unwrap()
                .status
                .success()
        );
    }
    std::fs::write(dir.path().join(".gitattributes"), "* filter=global-audit\n").unwrap();
    std::fs::write(dir.path().join("a.txt"), "modified\n").unwrap();
    // Establish that this is an execution risk, not merely an unused config entry.
    let diff = Command::new("git")
        .args(["diff", "--no-textconv"])
        .env("GIT_CONFIG_GLOBAL", &global)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert!(
        diff.status.success(),
        "{}",
        String::from_utf8_lossy(&diff.stderr)
    );
    let canary = dir.path().join("global-filter-ran");
    if !canary.exists() {
        let effective = Command::new("git")
            .args([
                "config",
                "--show-origin",
                "--get-regexp",
                "filter|includeif",
            ])
            .env("GIT_CONFIG_GLOBAL", &global)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .current_dir(dir.path())
            .output()
            .unwrap();
        let version = Command::new("git").arg("--version").output().unwrap();
        panic!(
            "positive control: the global filter did not run; {} roots {roots:?}; effective config:\n{}{}",
            String::from_utf8_lossy(&version.stdout).trim(),
            String::from_utf8_lossy(&effective.stdout),
            String::from_utf8_lossy(&effective.stderr)
        );
    }
    std::fs::remove_file(&canary).unwrap();
    let mut query = filter_config_query(dir.path(), FILTER_OR_TEXTCONV_CONFIG);
    query
        .env("GIT_CONFIG_GLOBAL", &global)
        .env("GIT_CONFIG_NOSYSTEM", "1");
    let active = inspect_filter_config(query, &NEVER_CANCELLED).unwrap();
    assert!(
        active.iter().any(|key| key.starts_with("filter.")),
        "{active:?}"
    );
    assert!(!canary.exists());
    // The same global include does not activate for a different repository root.
    let (other, _) = repo();
    let mut query = filter_config_query(other.path(), FILTER_OR_TEXTCONV_CONFIG);
    query
        .env("GIT_CONFIG_GLOBAL", &global)
        .env("GIT_CONFIG_NOSYSTEM", "1");
    assert!(
        inspect_filter_config(query, &NEVER_CANCELLED)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_worker_snapshot_never_ingests_build_output_or_dependencies() {
    let dir = tempfile::tempdir().unwrap();
    for path in [
        "src/main.rs",
        "target/debug/huge.rlib",
        "dist/app.js",
        "web/node_modules/pkg/index.js",
        "pkg/build/out.o",
        "py/__pycache__/m.pyc",
        ".cache/blob",
    ] {
        let full = dir.path().join(path);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(full, "x").unwrap();
    }
    initialize_private_snapshot(dir.path()).unwrap();
    let listed = std::process::Command::new("git")
        .args(["ls-files"])
        .env("GIT_DIR", dir.path().join(".git"))
        .env("GIT_WORK_TREE", dir.path())
        .output()
        .unwrap();
    let files = String::from_utf8(listed.stdout).unwrap();
    assert_eq!(files.trim(), "src/main.rs", "{files}");
}

#[test]
fn cwd_targets_subrepositories_and_confines_paths() {
    let parent = tempfile::tempdir().unwrap();
    for name in ["repo-a", "repo-b"] {
        let dir = parent.path().join(name);
        std::fs::create_dir(&dir).unwrap();
        let sh = |args: &[&str]| {
            assert!(
                Command::new("git")
                    .args(args)
                    .current_dir(&dir)
                    .output()
                    .unwrap()
                    .status
                    .success(),
                "{name}: {args:?}"
            )
        };
        sh(&["init", "-q", "-b", "main"]);
        sh(&["config", "user.name", "t"]);
        sh(&["config", "user.email", "t@t"]);
        sh(&["config", "commit.gpgsign", "false"]);
        crate::tools::testkit::disable_inherited_git_filters(&dir);
        std::fs::write(dir.join("file.txt"), format!("{name}-v1\n")).unwrap();
        sh(&["add", "file.txt"]);
        sh(&["commit", "-q", "-m", &format!("init {name}"), "--no-verify"]);
    }
    let ws = Workspace::new(parent.path()).unwrap();
    std::fs::write(parent.path().join("repo-a/file.txt"), "repo-a-v2\n").unwrap();
    std::fs::write(parent.path().join("repo-b/file.txt"), "repo-b-v2\n").unwrap();

    // Repo-relative and workspace-relative paths both work under `cwd`.
    let status_a = call(&ws, json!({"action":"status","cwd":"repo-a"}));
    assert!(!status_a.is_error, "{}", status_a.text);
    assert!(status_a.text.contains("file.txt"), "{}", status_a.text);

    let diff_rel = call(
        &ws,
        json!({"action":"diff","cwd":"repo-a","path":"file.txt"}),
    );
    assert!(!diff_rel.is_error, "{}", diff_rel.text);
    assert!(diff_rel.text.contains("+repo-a-v2"), "{}", diff_rel.text);

    let diff_ws = call(
        &ws,
        json!({"action":"diff","cwd":"repo-b","path":"repo-b/file.txt"}),
    );
    assert!(!diff_ws.is_error, "{}", diff_ws.text);
    assert!(diff_ws.text.contains("+repo-b-v2"), "{}", diff_ws.text);

    let log_a = call(&ws, json!({"action":"log","cwd":"repo-a","limit":5}));
    assert!(!log_a.is_error, "{}", log_a.text);
    assert!(log_a.text.contains("init repo-a"), "{}", log_a.text);

    // Staging + commit in subrepo works without touching sibling repo.
    let add_a = call(
        &ws,
        json!({"action":"add","cwd":"repo-a","paths":["file.txt"]}),
    );
    assert!(!add_a.is_error, "{}", add_a.text);
    let commit_a = call(
        &ws,
        json!({"action":"commit","cwd":"repo-a","message":"update a"}),
    );
    assert!(!commit_a.is_error, "{}", commit_a.text);
    let status_b = call(&ws, json!({"action":"status","cwd":"repo-b"}));
    assert!(status_b.text.contains("file.txt"), "{}", status_b.text);

    // Escape attempts and non-directories are refused.
    assert!(call(&ws, json!({"action":"status","cwd":"../outside"})).is_error);
    assert!(call(&ws, json!({"action":"status","cwd":"repo-a/file.txt"})).is_error);
    assert!(
        call(
            &ws,
            json!({"action":"diff","cwd":"repo-a","path":"../repo-b/file.txt"})
        )
        .is_error
    );
}

#[test]
fn extended_read_actions_and_diff_log_options_work() {
    let (dir, ws) = repo();
    let sh = |args: &[&str]| {
        let status = Command::new("git")
            .args(args)
            .current_dir(dir.path())
            .status()
            .unwrap();
        assert!(status.success(), "{args:?}");
    };
    std::fs::write(dir.path().join("a.txt"), "v1\n").unwrap();
    sh(&["add", "a.txt"]);
    sh(&["commit", "-q", "-m", "feat: alpha", "--no-verify"]);
    sh(&["tag", "v0.1.0"]);
    std::fs::write(dir.path().join("a.txt"), "v2\n").unwrap();
    sh(&["add", "a.txt"]);
    sh(&["commit", "-q", "-m", "fix: beta", "--no-verify"]);
    sh(&["tag", "v0.2.0"]);
    sh(&[
        "remote",
        "add",
        "origin",
        "https://example.invalid/repo.git",
    ]);

    // diff with base..head, stat, and name_only
    let stat = call(
        &ws,
        json!({"action":"diff","base":"v0.1.0","head":"v0.2.0","stat":true}),
    );
    assert!(!stat.is_error, "{}", stat.text);
    assert!(
        stat.text.contains("a.txt") && stat.text.contains("1 file changed"),
        "{}",
        stat.text
    );
    let names = call(
        &ws,
        json!({"action":"diff","base":"v0.1.0","head":"v0.2.0","name_only":true}),
    );
    assert_eq!(names.text.trim(), "a.txt");
    assert!(call(&ws, json!({"action":"diff","head":"HEAD"})).is_error);
    assert!(
        call(
            &ws,
            json!({"action":"diff","staged":true,"base":"v0.1.0","head":"v0.2.0"})
        )
        .is_error
    );

    // log with rev range, grep, author, stat
    let filtered = call(
        &ws,
        json!({"action":"log","rev":"v0.1.0..v0.2.0","grep":"beta","stat":true}),
    );
    assert!(!filtered.is_error, "{}", filtered.text);
    assert!(
        filtered.text.contains("fix: beta") && !filtered.text.contains("feat: alpha"),
        "{}",
        filtered.text
    );
    assert!(filtered.text.contains("a.txt"), "{}", filtered.text);

    // stash_list and stash_show
    std::fs::write(dir.path().join("a.txt"), "stashed\n").unwrap();
    sh(&["stash", "push", "-q", "-m", "wip-check"]);
    let stashes = call(&ws, json!({"action":"stash_list"}));
    assert!(!stashes.is_error, "{}", stashes.text);
    assert!(
        stashes.text.contains("stash@{0}") && stashes.text.contains("wip-check"),
        "{}",
        stashes.text
    );
    let stash_show = call(&ws, json!({"action":"stash_show","stat":true}));
    assert!(!stash_show.is_error, "{}", stash_show.text);
    assert!(stash_show.text.contains("a.txt"), "{}", stash_show.text);

    // tags, remotes, rev_parse (HEAD, single ref, and merge-base)
    let tags = call(&ws, json!({"action":"tags","limit":5}));
    assert!(!tags.is_error, "{}", tags.text);
    assert!(
        tags.text.contains("v0.2.0") && tags.text.contains("v0.1.0"),
        "{}",
        tags.text
    );
    let remotes = call(&ws, json!({"action":"remotes"}));
    assert!(!remotes.is_error, "{}", remotes.text);
    assert!(
        remotes.text.contains("origin") && remotes.text.contains("example.invalid"),
        "{}",
        remotes.text
    );
    let head = call(&ws, json!({"action":"rev_parse"}));
    assert!(!head.is_error, "{}", head.text);
    assert!(head.text.lines().count() >= 2, "{}", head.text);
    let mb = call(
        &ws,
        json!({"action":"rev_parse","base":"v0.1.0","head":"v0.2.0"}),
    );
    assert!(!mb.is_error, "{}", mb.text);
    assert_eq!(mb.text.trim().len(), 40, "{}", mb.text);

    // All new read actions run without approval.
    let tool = Git::default();
    for action in ["stash_list", "stash_show", "tags", "remotes", "rev_parse"] {
        assert!(!tool.needs_approval(&json!({"action": action})), "{action}");
    }
}

#[test]
fn git_show_blob_singular_path_and_action_contract() {
    let (dir, ws) = repo();
    let sh = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(dir.path())
            .output()
            .unwrap();
        assert!(out.status.success(), "{:?}", out);
    };
    std::fs::write(dir.path().join("hello.txt"), "hello world\n").unwrap();
    // Singular `path` works on `add` as well as `paths`.
    let added = call(&ws, json!({"action": "add", "path": "hello.txt"}));
    assert!(!added.is_error, "{}", added.text);
    sh(&["commit", "-q", "-m", "add hello"]);

    // `show` accepts `<ref>:<path>` for blob inspection.
    let blob = call(&ws, json!({"action": "show", "rev": "HEAD:hello.txt"}));
    assert!(!blob.is_error, "{}", blob.text);
    assert!(blob.text.contains("hello world"), "{}", blob.text);

    // Parent-dir escape in `<ref>:<path>` stays refused.
    let escape = call(&ws, json!({"action": "show", "rev": "HEAD:../secret"}));
    assert!(escape.is_error);

    // Missing required argument through Tool::call appends per-action contract.
    let config = crate::config::types::Config::default();
    let ctx = ToolContext {
        workspace: &ws,
        config: &config,
        mutation_authorizer: None,
        confirm: None,
    };
    let missing = Git::default().call(&ctx, &json!({"action": "commit"}));
    assert!(missing.is_error);
    assert!(
        missing
            .text
            .contains("Contract for git(action=\"commit\"): required: message"),
        "{}",
        missing.text
    );
}

#[test]
fn scope_and_filter_arguments_are_honored_or_refused_never_dropped() {
    let (dir, ws) = repo();
    for name in ["one.txt", "two.txt"] {
        std::fs::write(dir.path().join(name), "text\n").unwrap();
    }
    assert!(!call(&ws, json!({"action":"add","paths":["one.txt","two.txt"]})).is_error);
    for action in ["diff", "log", "status"] {
        let both = call(
            &ws,
            json!({"action":action,"vcs":"git","path":"one.txt","paths":["two.txt"]}),
        );
        assert!(
            both.is_error && both.text.contains("not both"),
            "{action}: {}",
            both.text
        );
    }
    let scoped = call(
        &ws,
        json!({"action":"commit","vcs":"git","message":"one","paths":["one.txt"]}),
    );
    assert!(
        scoped.is_error && scoped.text.contains("staged"),
        "{}",
        scoped.text
    );
    let staged = call(
        &ws,
        json!({"action":"diff","vcs":"git","staged":true,"name_only":true,"paths":["one.txt","two.txt"]}),
    );
    assert!(
        staged.text.contains("one.txt") && staged.text.contains("two.txt"),
        "the refused commit left both files staged: {}",
        staged.text
    );
    // Refused before `jj` starts, so this holds without jj installed.
    for field in ["grep", "author"] {
        let filtered = call(&ws, json!({"action":"log","vcs":"jj",field:"x"}));
        assert!(
            filtered.is_error && filtered.text.contains(&format!("`{field}`")),
            "{}",
            filtered.text
        );
    }
}

#[test]
fn recovery_contracts_list_every_argument_the_action_requires() {
    for (action, args) in [
        ("pr_create", json!({"action":"pr_create","title":"t"})),
        ("pr_view", json!({"action":"pr_view"})),
        ("pr_checks", json!({"action":"pr_checks"})),
        ("issue_view", json!({"action":"issue_view"})),
    ] {
        let (_dir, ws) = repo();
        let error = call(&ws, args).text;
        let contract = GIT_CONTRACTS.iter().find(|c| c.action == action).unwrap();
        assert!(
            contract.required.iter().any(|field| error.contains(field)),
            "{action}: {error}"
        );
    }
}
