use super::*;

#[test]
fn every_value_source_belongs_to_a_real_argument() {
    let root = crate::args::command();
    for (path, id) in [
        ("", "model"),
        ("", "resume"),
        ("commit", "model"),
        ("models find", "pattern"),
        ("share", "id"),
        ("watch", "session"),
        ("attach", "session"),
        ("sessions show", "id"),
        ("sessions resume", "id"),
        ("sessions delete", "id"),
        ("sessions export", "id"),
        ("config get", "key"),
        ("config set", "key"),
        ("config reset", "key"),
        ("ps show", "pid"),
        ("ps logs", "pid"),
        ("ps stop", "pid"),
        ("ps kill", "pid"),
        ("ps restart", "pid"),
        ("skills enable", "name"),
        ("skills disable", "name"),
        ("schedule remove", "id"),
        ("login", "provider"),
        ("auth login", "provider"),
        ("auth logout", "provider"),
        ("auth accounts", "provider"),
        ("doctor", "fix"),
    ] {
        let command = path.split_whitespace().fold(&root, |command, name| {
            command
                .find_subcommand(name)
                .unwrap_or_else(|| panic!("no command {path}"))
        });
        assert!(
            command.get_arguments().any(|arg| arg.get_id() == id),
            "{path} {id}"
        );
        assert!(source(path, id).is_some(), "{path} {id}");
    }
    completing_command().debug_assert();
}

#[test]
fn a_setting_completes_from_its_prefix() {
    let words = ["dial", "config", "get", "ui.them"]
        .map(Into::into)
        .to_vec();
    let found = clap_complete::engine::complete(&mut completing_command(), words, 3, None).unwrap();
    let found: Vec<_> = found
        .iter()
        .map(|c| c.get_value().to_string_lossy().into_owned())
        .collect();
    assert!(found.contains(&"ui.theme".to_owned()), "{found:?}");
    assert!(found.iter().all(|c| c.starts_with("ui.them")), "{found:?}");
}

#[test]
fn each_shell_has_a_script_and_setup_edits_only_known_files() {
    let home = Path::new("/home/me");
    let none = |_: &str| None;
    for shell in [
        Target::Bash,
        Target::Elvish,
        Target::Fish,
        Target::Powershell,
        Target::Zsh,
    ] {
        assert!(script(shell).unwrap().contains(VARIABLE), "{shell:?}");
        assert!(setup(shell, home, &none).0.contains(shell.name()));
    }
    let zdotdir = |name: &str| (name == "ZDOTDIR").then(|| "/z".to_owned());
    assert_eq!(
        setup(Target::Zsh, home, &zdotdir).1,
        Some(Path::new("/z").join(".zshrc"))
    );
    assert_eq!(setup(Target::Powershell, home, &none).1, None);
    assert_eq!(Target::from_shell("/bin/zsh"), Some(Target::Zsh));
    assert_eq!(Target::from_shell("/bin/dash"), None);
}

#[test]
fn appending_keeps_the_existing_startup_file() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("fish/dial.fish");
    append_line(&file, "one").unwrap();
    append_line(&file, "two").unwrap();
    let text = std::fs::read_to_string(&file).unwrap();
    assert_eq!(text, "\n# Dial completion\none\n\n# Dial completion\ntwo\n");
}

#[test]
fn man_pages_cover_visible_commands_without_escape_codes() {
    let dir = tempfile::tempdir().unwrap();
    man(Some(dir.path())).unwrap();
    for name in ["dial.1", "dial-sessions.1", "dial-commit.1"] {
        let page = std::fs::read_to_string(dir.path().join(name)).unwrap();
        assert!(!page.contains('\u{1b}'), "{name}");
    }
}
