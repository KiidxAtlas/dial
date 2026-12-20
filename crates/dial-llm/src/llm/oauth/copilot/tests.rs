use super::*;
use serde_json::json;

#[test]
fn enterprise_input_normalizes_to_a_private_host_and_public_hosts_mean_github_com() {
    for (input, expected) in [
        ("", None),
        ("   ", None),
        ("github.com", None),
        ("https://github.com/", None),
        ("api.github.com", None),
        ("company.ghe.com", Some("company.ghe.com")),
        ("https://Company.GHE.com/login?x=1", Some("company.ghe.com")),
        ("git.example.com:8443", Some("git.example.com")),
    ] {
        assert_eq!(
            enterprise_domain(input).unwrap().as_deref(),
            expected,
            "{input:?}"
        );
    }
    for invalid in ["not a host", "https://", "localhost", "bad_host.example"] {
        assert!(enterprise_domain(invalid).is_err(), "{invalid:?}");
    }
}

#[test]
fn access_routes_to_the_advertised_endpoint_then_the_enterprise_host() {
    let credentials = |enterprise: Option<&str>, endpoint: Option<&str>| Credentials {
        access: "gho_token".into(),
        enterprise_url: enterprise.map(str::to_owned),
        api_endpoint: endpoint.map(str::to_owned),
        ..Credentials::default()
    };
    let identity = |access: &Access| {
        access
            .headers
            .iter()
            .find(|(name, _)| name == "Copilot-Integration-Id")
            .map(|(_, value)| value.clone())
    };

    let public = access(&credentials(None, None)).unwrap();
    assert_eq!(public.base_url, None, "the catalog default stays selected");
    assert_eq!(identity(&public), None);

    let business = access(&credentials(
        None,
        Some("https://api.business.githubcopilot.com/"),
    ))
    .unwrap();
    assert_eq!(
        business.base_url.as_deref(),
        Some("https://api.business.githubcopilot.com")
    );
    assert_eq!(identity(&business), None);

    let enterprise = access(&credentials(Some("company.ghe.com"), None)).unwrap();
    assert_eq!(
        enterprise.base_url.as_deref(),
        Some("https://copilot-api.company.ghe.com")
    );
    assert_eq!(
        identity(&enterprise).as_deref(),
        Some(super::super::super::copilot::CLI_INTEGRATION_ID)
    );

    let discovered = access(&credentials(
        Some("company.ghe.com"),
        Some("https://copilot-api.company.ghe.com"),
    ))
    .unwrap();
    assert_eq!(
        discovered.base_url.as_deref(),
        Some("https://copilot-api.company.ghe.com")
    );

    let insecure = access(&credentials(None, Some("http://evil.example"))).unwrap();
    assert_eq!(insecure.base_url, None, "a non-HTTPS endpoint is ignored");
}

#[test]
fn endpoint_discovery_reads_endpoints_api_and_api_hosts_follow_the_domain() {
    assert_eq!(
        advertised_api_endpoint(
            &json!({"endpoints": {"api": "https://api.individual.githubcopilot.com"}})
        )
        .as_deref(),
        Some("https://api.individual.githubcopilot.com")
    );
    assert_eq!(advertised_api_endpoint(&json!({"endpoints": {}})), None);
    assert_eq!(
        advertised_api_endpoint(&json!({"endpoints": {"api": "https://user@host/x"}})),
        None
    );
    assert_eq!(github_api_base(None), "https://api.github.com");
    assert_eq!(
        github_api_base(Some("company.ghe.com")),
        "https://api.company.ghe.com"
    );
    assert_eq!(
        enterprise_api_base("copilot-api.company.ghe.com"),
        "https://copilot-api.company.ghe.com"
    );
}
