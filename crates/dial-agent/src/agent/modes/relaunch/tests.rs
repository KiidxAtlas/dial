use super::*;

fn os(args: &[&str]) -> Vec<OsString> {
    args.iter().map(OsString::from).collect()
}

#[test]
fn relaunch_keeps_launch_flags_and_replaces_session_selectors() {
    for (launch, session, expected) in [
        (
            &["--model", "fast", "--no-session"][..],
            Some("abc123"),
            &["--model", "fast", "--no-session", "--resume", "abc123"][..],
        ),
        // The session is not on disk, so there is nothing to resume.
        (&["--model", "fast"], None, &["--model", "fast"]),
        // Existing selectors would conflict with the new one.
        (
            &["-c", "--model", "fast"],
            Some("x"),
            &["--model", "fast", "--resume", "x"],
        ),
        (
            &["--resume", "old", "--print"],
            Some("new"),
            &["--print", "--resume", "new"],
        ),
        (&["-r", "--print"], None, &["--print"]),
        (&["--session=old"], Some("new"), &["--resume", "new"]),
        (
            &["-rabc", "--print"],
            Some("new"),
            &["--print", "--resume", "new"],
        ),
    ] {
        assert_eq!(
            relaunch_args(&os(launch), session),
            os(expected),
            "{launch:?}"
        );
    }
}
