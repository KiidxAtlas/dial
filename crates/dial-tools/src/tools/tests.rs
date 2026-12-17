use super::testkit::*;
use super::*;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::symlink;

#[test]
fn tilde_expands_to_the_user_home_not_the_project() {
    let (_dir, ws) = workspace();
    if let Some(home) = crate::config::paths::home_dir() {
        assert_eq!(Path::new(ws.expand_path_prefixes("~").as_ref()), home);
        assert_eq!(
            Path::new(ws.expand_path_prefixes("~/notes").as_ref()),
            home.join("notes")
        );
    }
    assert_eq!(ws.expand_path_prefixes("~other/notes"), "~other/notes");
}

#[test]
fn unknown_tool_and_bad_args_are_errors_not_panics() {
    let (_dir, ws) = workspace();
    assert!(run(&ws, "nope", json!({})).is_error);
    assert!(run(&ws, "read", json!("text")).is_error);
    let out = run(&ws, "read", json!({"path": 5}));
    assert!(out.is_error && out.text.contains("must be a string"));
    assert!(run(&ws, "read", json!({})).text.contains("missing"));
}

#[cfg(unix)]
#[test]
fn paths_cannot_escape_workspace() {
    let (dir, ws) = workspace();
    let ws = ws.with_edit_mode(EditMode::Replace);
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("canary"), "secret").unwrap();
    fs::write(dir.path().join("inside.txt"), "hello\n").unwrap();
    symlink(outside.path().join("canary"), dir.path().join("file_link")).unwrap();
    symlink(outside.path(), dir.path().join("dir_link")).unwrap();
    symlink(dir.path().join("nowhere"), dir.path().join("dangling")).unwrap();
    symlink(outside.path().join("missing"), dir.path().join("escape")).unwrap();
    fs::create_dir(dir.path().join("sub")).unwrap();
    symlink(
        dir.path().join("inside.txt"),
        dir.path().join("sub/inner_link"),
    )
    .unwrap();

    let canary = outside.path().join("canary");
    let escapes = [
        "../x".to_string(),
        "sub/../../x".to_string(),
        canary.to_string_lossy().into_owned(),
        "file_link".to_string(),
        "dir_link/canary".to_string(),
        "dir_link/new.txt".to_string(),
        "dangling".to_string(),
        "escape".to_string(),
        "escape/child".to_string(),
    ];
    for path in &escapes {
        assert!(ws.resolve(path).is_err(), "resolved {path}");
        let read = run(&ws, "read", json!({"path": path}));
        assert!(
            read.is_error && !read.text.contains("secret"),
            "read {path}: {}",
            read.text
        );
        let write = run(&ws, "write", json!({"path": path, "content": "pwned"}));
        assert!(write.is_error, "write {path}");
        let edit = run(
            &ws,
            "edit",
            json!({"path": path, "old_string": "secret", "new_string": "x"}),
        );
        assert!(edit.is_error, "edit {path}");
    }
    assert_eq!(fs::read_to_string(&canary).unwrap(), "secret");
    assert!(!outside.path().join("new.txt").exists());
    assert!(!outside.path().join("missing").exists());
    assert!(!dir.path().join("nowhere").exists());

    // Symlinks that stay inside the workspace are fine.
    let ok = run(&ws, "read", json!({"path": "sub/inner_link"}));
    assert!(!ok.is_error && ok.text.contains("hello"), "{}", ok.text);
    // Absolute paths inside the workspace are fine too.
    let abs = dir.path().canonicalize().unwrap().join("inside.txt");
    assert!(!run(&ws, "read", json!({"path": abs})).is_error);
}

#[test]
fn home_workspace_sandbox_policies_keep_private_storage_excluded() {
    use crate::config::types::SandboxMode;
    let (dir, ws) = workspace();
    let user = dir.path().canonicalize().unwrap().join(".dial");
    let state = user.join("projects/home");
    fs::create_dir_all(&state).unwrap();
    for mode in [SandboxMode::Dev, SandboxMode::Strict] {
        let ws = apply_sandbox_config(
            ws.clone(),
            &SandboxConfig {
                mode,
                ..Default::default()
            },
            Some((&state, &user)),
        )
        .unwrap();
        assert!(ws.resolve(".dial/config.toml").is_err());
        assert!(ws.resolve("public.txt").is_ok());
        let denied = match ws.sandbox_policy() {
            sandbox::Policy::Dev { deny_read, .. } | sandbox::Policy::Strict { deny_read, .. } => {
                deny_read
            }
        };
        assert!(denied.contains(&user));
        assert!(denied.contains(&state));
    }
}

#[test]
fn protected_storage_is_excluded_even_without_sandbox_or_gitignore() {
    let (dir, ws) = workspace();
    let private = dir.path().join("storage/private");
    fs::create_dir_all(&private).unwrap();
    fs::write(private.join("secret.txt"), "private-canary").unwrap();
    fs::write(dir.path().join("public.txt"), "public-canary").unwrap();
    let ws = apply_sandbox_config(
        ws,
        &SandboxConfig {
            mode: crate::config::types::SandboxMode::Off,
            ..Default::default()
        },
        Some((&private, &private)),
    )
    .unwrap();
    for path in [
        "storage/private",
        "storage/private/secret.txt",
        "storage/private/new.txt",
        "storage/private/../escape.txt",
    ] {
        assert!(ws.resolve(path).is_err(), "{path}");
        assert!(run(&ws, "read", json!({"path":path})).is_error);
        assert!(run(&ws, "write", json!({"path":path,"content":"changed"})).is_error);
    }
    assert!(ws.observe_delete(&ws.root().join("storage")).is_err());
    assert!(ws.observe_write(&ws.root().join("storage")).is_err());
    for (tool, args) in [
        ("read", json!({"path":"."})),
        ("glob", json!({"pattern":"**/*","gitignore":false})),
        ("grep", json!({"pattern":"canary","gitignore":false})),
    ] {
        let out = run(&ws, tool, args);
        assert!(!out.is_error, "{tool}: {}", out.text);
        assert!(
            !out.text.contains("secret.txt") && !out.text.contains("private-canary"),
            "{tool}: {}",
            out.text
        );
        assert!(out.text.contains("public.txt"), "{tool}: {}", out.text);
    }
    assert_eq!(
        fs::read_to_string(private.join("secret.txt")).unwrap(),
        "private-canary"
    );
}

#[cfg(unix)]
#[test]
fn protected_storage_rejects_symlink_aliases_and_missing_tails() {
    let (dir, ws) = workspace();
    let private = dir.path().join("private");
    fs::create_dir(&private).unwrap();
    fs::write(private.join("secret.txt"), "private-canary").unwrap();
    symlink(&private, dir.path().join("alias")).unwrap();
    symlink(private.join("secret.txt"), dir.path().join("file-alias")).unwrap();
    let ws = ws.with_protected_paths(&[dir.path().join("alias"), dir.path().join("future/state")]);
    for path in [
        "private/secret.txt",
        "alias/secret.txt",
        "alias/new.txt",
        "file-alias",
        "future/state/new.txt",
    ] {
        assert!(run(&ws, "read", json!({"path":path})).is_error, "{path}");
        assert!(
            run(&ws, "write", json!({"path":path,"content":"changed"})).is_error,
            "{path}"
        );
    }
    assert!(ws.resolve("future/public.txt").is_ok());
    assert_eq!(
        fs::read_to_string(private.join("secret.txt")).unwrap(),
        "private-canary"
    );
}

#[test]
fn protected_session_transcripts_point_to_session_search() {
    let (dir, ws) = workspace();
    let outside = tempfile::tempdir().unwrap();
    let state = fs::canonicalize(outside.path()).unwrap();
    let ws = ws.with_protected_paths(&[state.clone(), dir.path().join("state")]);
    let transcript = state.join("projects/p/sessions/20261031T000000Z_abc.jsonl");
    for path in [
        transcript.to_string_lossy().into_owned(),
        "state/sessions/x.jsonl".into(),
    ] {
        let error = ws.resolve(&path).unwrap_err();
        assert!(error.contains("session_search"), "{path}: {error}");
    }
    let error = ws
        .resolve(&state.join("config.toml").to_string_lossy())
        .unwrap_err();
    assert!(error.contains("enters protected Dial storage"), "{error}");
    assert!(!error.contains("session_search"), "{error}");
}

#[test]
fn system_temp_refusals_suggest_the_workspace_scratch_directory() {
    let (_dir, ws) = workspace();
    for path in ["/tmp/test_escape.txt", "/var/tmp/x"] {
        let error = ws.resolve(path).unwrap_err();
        assert!(error.contains("`.tmp/<name>`"), "{path}: {error}");
    }
    let error = ws.resolve("/etc/hosts").unwrap_err();
    assert!(!error.contains(".tmp/"), "{error}");
}

#[test]
fn native_mutations_refuse_git_metadata_but_allow_inspection() {
    let (dir, ws) = workspace();
    let ws = ws.with_edit_mode(EditMode::Replace);
    fs::create_dir_all(dir.path().join(".git/hooks")).unwrap();
    fs::write(dir.path().join(".git/config"), "original\n").unwrap();
    assert!(!run(&ws, "read", json!({"path":".git/config"})).is_error);
    for path in [".git/config", ".git/hooks/pre-commit", "nested/.git/config"] {
        let out = run(&ws, "write", json!({"path":path,"content":"host code"}));
        assert!(
            out.is_error && out.text.contains("protected Git metadata"),
            "{path}: {}",
            out.text
        );
    }
    let out = run(
        &ws,
        "edit",
        json!({"path":".git/config","old_string":"original","new_string":"host code"}),
    );
    assert!(
        out.is_error && out.text.contains("protected Git metadata"),
        "{}",
        out.text
    );
    assert_eq!(
        fs::read_to_string(dir.path().join(".git/config")).unwrap(),
        "original\n"
    );
    assert!(ws.observe_delete(ws.root()).is_err());
}

/// An absolute path that reaches the workspace only through another spelling of its root (a
/// symlinked parent here; `C:\...` against a verbatim `\\?\C:\...` root on Windows) is accepted by
/// path resolution, so the targets it declares for authorization must lie under that root too.
#[cfg(unix)]
#[test]
fn absolute_write_through_an_alias_of_the_root_is_authorized() {
    let (dir, ws) = workspace();
    let aliases = tempfile::tempdir().unwrap();
    let alias = aliases.path().join("alias");
    symlink(dir.path(), &alias).unwrap();
    let config = crate::config::types::Config::default();
    let authorize = testkit::authorize_in_workspace(&ws, "write");
    let ctx = integrations::ext::ToolContext {
        workspace: &ws,
        config: &config,
        mutation_authorizer: Some(&authorize),
        confirm: None,
    };
    let path = alias.join("note.txt");
    let out = write_with_context(
        &ctx,
        &json!({"path": path.to_string_lossy(), "content": "hello\n"}),
        None,
        &std::sync::atomic::AtomicBool::new(false),
    );
    assert!(!out.is_error, "{}", out.text);
    assert_eq!(
        fs::read_to_string(dir.path().join("note.txt")).unwrap(),
        "hello\n"
    );
}

#[cfg(unix)]
#[test]
fn native_mutations_protect_linked_worktree_metadata_and_aliases() {
    let (dir, ws) = workspace();
    let common = dir.path().join("repository-data");
    let gitdir = common.join("worktrees/linked");
    fs::create_dir_all(&gitdir).unwrap();
    fs::write(gitdir.join("commondir"), "../..\n").unwrap();
    fs::write(
        dir.path().join(".git"),
        "gitdir: repository-data/worktrees/linked\n",
    )
    .unwrap();
    symlink(&common, dir.path().join("alias")).unwrap();
    assert!(!run(&ws, "read", json!({"path":".git"})).is_error);
    for path in [
        "repository-data/config",
        "repository-data/worktrees/linked/config",
        "alias/hooks/pre-commit",
        ".git",
    ] {
        let out = run(&ws, "write", json!({"path":path,"content":"host code"}));
        assert!(
            out.is_error && out.text.contains("protected Git metadata"),
            "{path}: {}",
            out.text
        );
    }
}

#[cfg(unix)]
#[test]
fn recovery_identity_obeys_workspace_confinement_and_size_bound() {
    let (dir, ws) = workspace();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("secret"), "not observable").unwrap();
    fs::write(dir.path().join("file"), "inside").unwrap();
    symlink(outside.path().join("secret"), dir.path().join("escape")).unwrap();
    let file = ws.root().join("file");
    assert!(ws.file_identity(&file).is_some());
    assert!(ws.file_identity(&ws.root().join("escape")).is_none());
    assert!(ws.file_identity(ws.root()).is_none());
    fs::write(&file, vec![b'x'; 16 * 1024 * 1024 + 1]).unwrap();
    assert!(ws.file_identity(&file).is_none());
}

#[test]
fn dev_sandbox_denies_present_credential_files_and_token_directories() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    for file in [
        ".git-credentials",
        ".netrc",
        ".npmrc",
        ".config/gh/hosts.yml",
    ] {
        let path = home.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "token").unwrap();
    }
    let denied = dev_home_secrets(home);
    for path in [
        ".ssh",
        ".aws",
        ".git-credentials",
        ".netrc",
        ".npmrc",
        ".config/gh",
    ] {
        assert!(
            denied.contains(&home.join(path)),
            "missing fixture denial: {path}"
        );
    }
    // Absent credential files are not listed (Linux cannot mask them inside a writable home).
    assert!(!denied.contains(&home.join(".pypirc")));
}
