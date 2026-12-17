use super::*;

#[test]
fn git_command_sets_hardened_args_and_non_interactive_env() {
    let mut cmd = GitCommand::read_only(".");
    cmd.arg("status");
    let raw = cmd.into_command();
    assert_eq!(raw.get_program(), "git");
    let args: Vec<_> = raw.get_args().collect();
    assert!(args.windows(2).any(|w| w == ["-c", "core.fsmonitor=false"]));
    assert!(args.windows(2).any(|w| w == ["-c", "core.pager=cat"]));
    assert!(args.windows(2).any(|w| w == ["-c", "diff.external="]));
    assert_eq!(args.last().copied(), Some(OsStr::new("status")));

    let envs: Vec<_> = raw.get_envs().collect();
    assert!(envs.contains(&(OsStr::new("GIT_TERMINAL_PROMPT"), Some(OsStr::new("0")))));
    assert!(envs.contains(&(OsStr::new("GIT_OPTIONAL_LOCKS"), Some(OsStr::new("0")))));
}
