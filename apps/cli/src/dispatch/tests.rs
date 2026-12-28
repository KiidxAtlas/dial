use super::*;
use clap::FromArgMatches;

fn invocation(argv: &[&str]) -> (Cli, clap::ArgMatches) {
    let matches = crate::args::help_command()
        .try_get_matches_from(argv)
        .unwrap();
    (Cli::from_arg_matches(&matches).unwrap(), matches)
}
#[test]
fn print_bootstrap_refuses_early_cli_handlers() {
    for argv in [
        &["dial", "completions", "bash"][..],
        &["dial", "--build-info"],
    ] {
        let (cli, matches) = invocation(argv);
        let error = real_main(cli, &matches, None).unwrap_err();
        assert_eq!(error.to_string(), "not a print launch", "{argv:?}");
    }
}

#[test]
fn removed_shared_selectors_fail_at_argument_parsing() {
    use clap::error::ErrorKind;
    for argv in [
        &["dial", "--shared", "message"][..],
        &["dial", "--print", "--shared"],
        &["dial", "rpc", "--serve"],
        &["dial", "rpc", "--attach"],
        &["dial", "rpc", "--watch"],
        &["dial", "rpc", "--send", "message"],
        &["dial", "rpc", "--shared-probe"],
        &["dial", "rpc", "--start-independent"],
        &["dial", "rpc", "--shared-worker"],
        &["dial", "rpc", "--independent-chat-worker"],
        &["dial", "watch", "--dashboard", "obsolete"],
    ] {
        let error = crate::args::help_command()
            .try_get_matches_from(argv)
            .unwrap_err();
        assert_eq!(
            error.kind(),
            ErrorKind::UnknownArgument,
            "{argv:?}: {error}"
        );
    }
    invocation(&["dial", "rpc", "--session-id", "exact-id"]);
}

#[test]
fn companion_sessions_choose_only_a_model_role_for_rpc_children() {
    let (rpc, _) = invocation(&["dial", "rpc"]);
    assert_eq!(
        companion_role(&rpc, false, Some("conversation")),
        Some(dial::config::schema::COMPANION_ROLE)
    );
    assert_eq!(companion_role(&rpc, false, Some("worker")), Some("task"));
    assert_eq!(companion_role(&rpc, false, None), None);
    assert_eq!(companion_role(&rpc, true, Some("conversation")), None);
    let (chat, _) = invocation(&["dial"]);
    assert_eq!(companion_role(&chat, false, Some("conversation")), None);
    // The tool policy is not part of the role: the parsed launch keeps its normal tools.
    assert!(!rpc.tool_flags.no_tools && rpc.tool_flags.tools.is_none());
}

#[test]
fn slash_command_mentions_get_a_session_note() {
    let noted = with_session_note("Run /understanding build to map it.\n");
    assert!(
        noted.ends_with("run inside an interactive `dial` session."),
        "{noted}"
    );
    // Paths are not commands.
    assert_eq!(
        with_session_note("Project: /Users/x/proj"),
        "Project: /Users/x/proj"
    );
    assert_eq!(
        with_session_note("Project: /home/x/proj"),
        "Project: /home/x/proj"
    );
}

#[test]
fn protocol_routes_refuse_chat_options_instead_of_dropping_them() {
    let check = |argv: &[&str]| {
        let (cli, matches) = invocation(argv);
        validate_protocol_invocation(&cli, &matches)
    };
    // Compatible invocations, including non-protocol modes that keep the chat path.
    for argv in [
        &["dial", "--mode", "rpc"][..],
        &["dial", "rpc", "--approval", "write"],
        &["dial", "--mode", "acp", "--output-format", "text"],
        &["dial", "acp"],
        &["dial", "--mode", "json", "hello"],
        &["dial", "--print", "hello"],
        // `--no-ui` is satisfied by either spelling of the RPC route.
        &["dial", "rpc", "--no-ui"],
        &["dial", "--no-ui", "rpc"],
        &["dial", "--mode", "rpc", "--no-ui"],
        &["dial", "--mode", "rpc-ui", "rpc", "--no-ui"],
    ] {
        assert!(check(argv).is_ok(), "{argv:?}");
    }
    // `--no-ui` still needs an RPC route.
    for argv in [
        &["dial", "--no-ui"][..],
        &["dial", "acp", "--no-ui"],
        &["dial", "--no-ui", "sessions"],
    ] {
        assert!(check(argv).is_err(), "{argv:?}");
    }
    // Chat, print and session options the protocol servers never read.
    for argv in [
        &["dial", "--mode", "rpc", "hello"][..],
        &["dial", "--print", "--mode", "rpc"],
        &["dial", "--mode", "rpc", "--output-format", "json"],
        &["dial", "--mode", "acp", "--allow", "read"],
        &["dial", "--mode", "rpc", "--output-schema", "s.json"],
        &["dial", "--mode", "rpc", "-o", "out.txt"],
        &["dial", "--mode", "rpc", "--image", "a.png"],
        &["dial", "--mode", "rpc", "--print-thoughts"],
        &["dial", "-c", "rpc"],
        &["dial", "--mode", "rpc", "--resume", "abc"],
        &["dial", "--mode", "rpc", "--no-session"],
        &["dial", "--mode", "rpc", "--fork", "abc"],
        &["dial", "--mode", "rpc", "--from-claude"],
        &["dial", "--mode", "rpc", "--from-codex", "x.jsonl"],
        &["dial", "--mode", "rpc", "--add-dir", "/tmp"],
        &["dial", "--add-dir", "/tmp", "acp"][..],
    ] {
        assert!(check(argv).is_err(), "{argv:?}");
    }
    // One protocol per invocation, and no protocol with an unrelated subcommand.
    for argv in [
        &["dial", "--mode", "acp", "rpc"][..],
        &["dial", "--mode", "rpc", "acp"],
        &["dial", "--mode", "json", "rpc"],
        &["dial", "--mode", "rpc", "sessions"],
    ] {
        assert!(check(argv).is_err(), "{argv:?}");
    }
    // The refusal quotes the `--mode` value as typed; `--mode RPC` is not a value.
    let error = check(&["dial", "--mode", "rpc-ui", "sessions"]).unwrap_err();
    assert!(error.to_string().starts_with("--mode rpc-ui "), "{error}");
}

#[test]
fn subcommands_refuse_unused_root_launch_options() {
    for (argv, command, flags) in [
        (
            &[
                "dial",
                "--continue",
                "--print",
                "--output-format",
                "text",
                "sessions",
            ][..],
            "sessions",
            &["--continue", "--print", "--output-format"][..],
        ),
        (
            &["dial", "--session=last", "doctor"],
            "doctor",
            &["--resume"],
        ),
        (
            &["dial", "sessions", "--print-thoughts"],
            "sessions",
            &["--print-thoughts"],
        ),
        (&["dial", "stats", "--mode", "json"], "stats", &["--mode"]),
        (
            &["dial", "--tools", "read", "--goal", "check this", "config"],
            "config",
            &["--tools", "--goal"],
        ),
        (
            &[
                "dial",
                "review",
                "--max-time",
                "2s",
                "--append-system-prompt",
                "text",
            ],
            "review",
            &["--max-time", "--append-system-prompt"],
        ),
        (
            &["dial", "--no-tools", "private"],
            "private",
            &["--no-tools"],
        ),
        (
            &["dial", "-o", "out.txt", "review"],
            "review",
            &["--output-last-message"],
        ),
        (
            &["dial", "--no-session", "dev", "weights", "status"],
            "dev weights status",
            &["--no-session"],
        ),
    ] {
        let (cli, matches) = invocation(argv);
        let error = validate_subcommand_invocation(&cli, &matches)
            .unwrap_err()
            .to_string();
        assert!(error.contains(&format!("`dial {command}`")), "{error}");
        for flag in flags {
            assert!(error.contains(flag), "{flag} missing from {error}");
        }
    }
}

#[test]
fn subcommands_preserve_globals_and_consumed_options() {
    for argv in [
        &["dial", "-C", ".", "sessions", "--all"][..],
        &["dial", "setup", "-m", "local-model"],
        &["dial", "-y", "doctor", "--fix", "bun"],
        &[
            "dial",
            "--allow",
            "read",
            "--output-format",
            "json",
            "review",
            "-o",
            "answer.txt",
        ],
        &[
            "dial",
            "review",
            "--mode",
            "json",
            "--output-format",
            "text",
        ],
        &["dial", "sessions", "pack", "id", "-o", "session.zip"],
        &[
            "dial", "schedule", "add", "hello", "--allow", "read", "--every", "5m",
        ],
        &[
            "dial",
            "--no-lsp",
            "dev",
            "benchmark",
            "suite.toml",
            "--checkpoint",
            "state",
            "--resume",
        ],
        &["dial", "-p", "dev", "weights", "improve", "explain this"],
        &["dial", "--no-session", "weights", "improve", "explain this"],
    ] {
        let (cli, matches) = invocation(argv);
        assert!(
            validate_protocol_invocation(&cli, &matches).is_ok(),
            "{argv:?}"
        );
        assert!(
            validate_subcommand_invocation(&cli, &matches).is_ok(),
            "{argv:?}"
        );
    }
}

#[test]
fn a_bare_group_lists_and_never_drops_a_misplaced_json_flag() {
    let chosen = |action: Option<&'static str>, json| {
        let mut ran = None;
        or_default(
            action.as_ref(),
            json,
            |json| if json { "list json" } else { "list" },
            |action| {
                ran = Some(*action);
                Ok(())
            },
        )
        .map(|()| ran.unwrap())
        .ok()
    };
    assert_eq!(chosen(None, false), Some("list"));
    assert_eq!(chosen(None, true), Some("list json"));
    assert_eq!(chosen(Some("add"), false), Some("add"));
    assert_eq!(chosen(Some("add"), true), None);
}
