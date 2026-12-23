use super::*;
#[test]
fn deployment_scoped_v1_endpoint_and_query_encoding() {
    assert_eq!(
        url("https://resource.openai.azure.com/openai/v1", None).unwrap(),
        "https://resource.openai.azure.com/openai/v1/responses?api-version=v1"
    );
    assert_eq!(percent_encode("2025-01-01 preview"), "2025-01-01%20preview");
}

#[test]
fn base_url_forms_resolve_to_one_responses_path() {
    let expected = "https://resource.openai.azure.com/openai/v1/responses?api-version=v1";
    for base in [
        "https://resource.openai.azure.com",
        "https://resource.openai.azure.com/",
        "https://resource.openai.azure.com/openai",
        "https://resource.openai.azure.com/openai/",
        "https://resource.openai.azure.com/openai/v1/",
    ] {
        assert_eq!(url(base, None).unwrap(), expected, "{base}");
    }
    assert_eq!(
        url(
            "https://resource.openai.azure.com/openai",
            Some("2025-04-01-preview".into())
        )
        .unwrap(),
        "https://resource.openai.azure.com/openai/v1/responses?api-version=2025-04-01-preview"
    );
}

#[test]
fn environment_fallbacks_fill_only_missing_settings() {
    let env = |pairs: &'static [(&'static str, &'static str)]| {
        move |name: &str| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (*value).to_owned())
        }
    };
    let full = env(&[
        (
            "AZURE_OPENAI_BASE_URL",
            "https://env.openai.azure.com/openai/v1",
        ),
        ("AZURE_OPENAI_RESOURCE_NAME", "named"),
        ("AZURE_OPENAI_API_KEY", "env-key"),
    ]);
    // Configured values win.
    assert_eq!(
        base("https://set.openai.azure.com", &full).unwrap(),
        "https://set.openai.azure.com"
    );
    assert_eq!(credential_fallback(Some("set-key"), &[], &full), None);
    assert_eq!(
        credential_fallback(None, &[("Authorization", "Bearer entra")], &full),
        None
    );
    // Missing values fall back in SDK order.
    assert_eq!(
        base("", &full).unwrap(),
        "https://env.openai.azure.com/openai/v1"
    );
    assert_eq!(
        base(" ", &env(&[("AZURE_OPENAI_RESOURCE_NAME", "named")])).unwrap(),
        "https://named.openai.azure.com/openai/v1"
    );
    assert_eq!(
        credential_fallback(None, &[], &full).as_deref(),
        Some("env-key")
    );
    assert!(base("", &env(&[])).is_err());
    assert!(
        base(
            "",
            &env(&[("AZURE_OPENAI_RESOURCE_NAME", "evil.example/x")])
        )
        .is_err()
    );
    assert_eq!(credential_fallback(None, &[], &env(&[])), None);
}

#[test]
fn environment_supplies_only_an_empty_azure_base() {
    use crate::llm::model_config::ApiProtocol;
    let env = |name: &str| (name == "AZURE_OPENAI_RESOURCE_NAME").then(|| "named".to_owned());
    let none = |_: &str| None;
    for (label, protocol, configured, expected) in [
        (
            "empty azure",
            ApiProtocol::AzureResponses,
            "",
            Some("https://named.openai.azure.com/openai/v1"),
        ),
        (
            "blank azure",
            ApiProtocol::AzureResponses,
            "  ",
            Some("https://named.openai.azure.com/openai/v1"),
        ),
        (
            "configured azure",
            ApiProtocol::AzureResponses,
            "https://set.openai.azure.com",
            None,
        ),
        ("other protocol", ApiProtocol::Responses, "", None),
    ] {
        assert_eq!(
            fallback_base_url(protocol, configured, &env).map(Result::unwrap),
            expected.map(str::to_owned),
            "{label}"
        );
    }
    let missing = fallback_base_url(ApiProtocol::AzureResponses, "", &none)
        .expect("azure without a base consults the environment")
        .unwrap_err()
        .to_string();
    assert!(missing.contains("AZURE_OPENAI_RESOURCE_NAME"), "{missing}");
}
