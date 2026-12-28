use super::*;

fn args(list: &[&str]) -> Vec<OsString> {
    list.iter().map(OsString::from).collect()
}

#[test]
fn no_options_uses_defaults() {
    assert_eq!(parse(args(&[])).unwrap(), Cli::default());
}

#[test]
fn reads_every_option_and_forwards_rpc_arguments() {
    let cli = parse(args(&[
        "--dial",
        "/opt/dial",
        "--preview=empty",
        "~/code/app",
        "--",
        "--model",
        "local",
    ]))
    .unwrap();
    assert_eq!(cli.dial, Some("/opt/dial".into()));
    assert_eq!(cli.preview, Some(Preview::Empty));
    assert_eq!(cli.workspace, Some("~/code/app".into()));
    assert_eq!(cli.rpc_args, args(&["--model", "local"]));
}

#[test]
fn rejects_unknown_options_missing_values_and_extra_paths() {
    assert!(parse(args(&["--nope"])).unwrap_err().contains("--nope"));
    assert!(parse(args(&["--dial"])).is_err());
    assert!(parse(args(&["a", "b"])).unwrap_err().contains('b'));
}

#[test]
fn removed_transports_do_not_silently_open_a_private_chat() {
    for flag in [
        "--shared",
        "--watch-shared",
        "--shared-session",
        "--qualify-shared-startup",
    ] {
        let error = parse(args(&[flag, "project"])).unwrap_err();
        assert_eq!(error, format!("unknown option `{flag}`"));
    }
}

#[test]
fn a_link_must_be_the_only_argument() {
    let cli = parse(args(&["dial://open?path=/work"])).unwrap();
    assert_eq!(cli.link.as_deref(), Some("dial://open?path=/work"));
    assert!(parse(args(&["dial://x", "--dial", "/tmp/evil"])).is_err());
    let forwarded = parse(args(&["--", "dial://x"])).unwrap();
    assert_eq!(
        (forwarded.link, forwarded.rpc_args),
        (None, args(&["dial://x"]))
    );
}
