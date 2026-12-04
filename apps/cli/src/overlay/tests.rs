use super::*;
use clap::Parser;
use dial::config::paths::Layout;
use dial::config::types::Config;

#[test]
fn explicit_endpoint_replaces_saved_route_and_keeps_an_explicit_provider() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let layout = Layout::with_user_dir(project.path(), home.path().to_path_buf()).unwrap();
    std::fs::write(home.path().join("config.toml"), "provider='chatgpt'\nmodel='claude-sonnet-4-6'\n[endpoint]\nbase_url='https://chatgpt.com/backend-api'\nprotocol='responses'\n").unwrap();
    for (args, provider) in [
        (
            vec!["dial", "--endpoint", "https://proxy.example/v1"],
            "endpoint",
        ),
        (
            vec![
                "dial",
                "--provider",
                "anthropic",
                "--endpoint",
                "https://proxy.example/v1",
            ],
            "anthropic",
        ),
    ] {
        let cli = Cli::try_parse_from(args).unwrap();
        let loaded = Config::load(&layout, Some(overlay(&cli).unwrap())).unwrap();
        let selected = dial::cli::model_flags::apply(loaded, &cli.model_flags).unwrap();
        assert_eq!(selected.provider.as_deref(), Some(provider));
        let endpoint = selected.endpoint.unwrap();
        assert_eq!(endpoint.base_url, "https://proxy.example/v1");
        assert!(endpoint.account_id.is_none());
        assert!(endpoint.headers.is_none());
        assert_ne!(endpoint.api_key_env.as_deref(), Some("OLD_ROUTE_KEY"));
        assert_ne!(
            endpoint.protocol,
            Some(dial::llm::model_config::ApiProtocol::Responses)
        );
    }
}

#[test]
fn approval_flags_resolve_to_one_policy_and_conflicts_quote_what_was_typed() {
    let approval = |argv: &[&str]| cli_approval(&Cli::try_parse_from(argv).unwrap());
    for (argv, policy) in [
        (&["dial"][..], None),
        (&["dial", "-y"], Some("auto")),
        (&["dial", "-y", "--approval", "auto"], Some("auto")),
        (&["dial", "-y", "--approval-mode", "yolo"], Some("auto")),
        (&["dial", "--approval", "write"], Some("write")),
        (&["dial", "--approval-mode", "always-ask"], Some("ask")),
    ] {
        assert_eq!(approval(argv).unwrap().as_deref(), policy, "{argv:?}");
    }
    // The refusal names the flag and the value the user typed: `ask` is not an
    // `--approval-mode` value, `always-ask` is.
    for (argv, quoted) in [
        (
            &["dial", "-y", "--approval-mode", "always-ask"][..],
            "--approval-mode always-ask;",
        ),
        (
            &["dial", "-y", "--approval", "readonly"],
            "--approval readonly;",
        ),
    ] {
        let error = approval(argv).unwrap_err().to_string();
        assert!(error.contains(quoted), "{argv:?}: {error}");
    }
    assert!(approval(&["dial", "--approval", "ask", "--approval-mode", "write"]).is_err());
}
