use super::*;
use crate::llm::Chat;
use crate::llm::model_config::ApiProtocol;

fn route<'a>(base_url: &'a str, auth: Option<&'a str>) -> Route<'a> {
    Route {
        protocol: ApiProtocol::Vertex,
        base_url,
        model: "gemini-2.5-pro",
        auth,
        account_id: None,
        headers: &[],
        project_id: None,
        allow_insecure: false,
        cwd: None,
        approval: None,
        session_id: None,
        request_id: None,
    }
}
/// Fixed `(name, value)` environment for one table row.
type Vars = &'static [(&'static str, &'static str)];
fn env_of(pairs: Vars) -> impl Fn(&str) -> Option<String> {
    move |name| {
        pairs
            .iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| (*value).to_owned())
    }
}
fn no_adc() -> Result<String> {
    bail!("no ADC")
}

#[test]
fn location_and_project_resolution_follow_host_then_environment() {
    let cases: &[(&str, Vars, &str, &str)] = &[
        // The global host is always locations/global, even when a region is configured.
        (
            "https://aiplatform.googleapis.com",
            &[("GOOGLE_CLOUD_LOCATION", "europe-west4")],
            "global",
            "https://aiplatform.googleapis.com/v1/projects/p/locations/global/",
        ),
        (
            "https://aiplatform.googleapis.com/",
            &[],
            "global",
            "https://aiplatform.googleapis.com/v1/projects/p/locations/global/",
        ),
        (
            "https://us-east5-aiplatform.googleapis.com",
            &[("GOOGLE_CLOUD_LOCATION", "europe-west4")],
            "us-east5",
            "https://us-east5-aiplatform.googleapis.com/v1/projects/p/locations/us-east5/",
        ),
        // Multi-region hosts keep their `.rep` host and serve locations `us` / `eu`.
        (
            "https://aiplatform.us.rep.googleapis.com/",
            &[("GOOGLE_CLOUD_LOCATION", "europe-west4")],
            "us",
            "https://aiplatform.us.rep.googleapis.com/v1/projects/p/locations/us/",
        ),
        (
            "https://aiplatform.eu.rep.googleapis.com",
            &[],
            "eu",
            "https://aiplatform.eu.rep.googleapis.com/v1/projects/p/locations/eu/",
        ),
        (
            "",
            &[("GOOGLE_CLOUD_LOCATION", "eu")],
            "eu",
            "https://aiplatform.eu.rep.googleapis.com/v1/projects/p/locations/eu/",
        ),
        (
            "",
            &[("GOOGLE_VERTEX_LOCATION", "us")],
            "us",
            "https://aiplatform.us.rep.googleapis.com/v1/projects/p/locations/us/",
        ),
        // An unknown `.rep` multi-region is not a Vertex host; the environment decides.
        (
            "https://aiplatform.asia.rep.googleapis.com",
            &[],
            "us-central1",
            "https://us-central1-aiplatform.googleapis.com/v1/projects/p/locations/us-central1/",
        ),
        (
            "",
            &[
                ("GOOGLE_VERTEX_LOCATION", "asia-east1"),
                ("GOOGLE_CLOUD_LOCATION", "europe-west4"),
            ],
            "asia-east1",
            "https://asia-east1-aiplatform.googleapis.com/v1/projects/p/locations/asia-east1/",
        ),
        (
            "",
            &[("VERTEX_LOCATION", "global")],
            "global",
            "https://aiplatform.googleapis.com/v1/projects/p/locations/global/",
        ),
        (
            "",
            &[],
            "us-central1",
            "https://us-central1-aiplatform.googleapis.com/v1/projects/p/locations/us-central1/",
        ),
    ];
    for (base_url, env, loc, prefix) in cases {
        let env = env_of(env);
        assert_eq!(location(base_url, &env), *loc, "{base_url}");
        let mut route = route(base_url, None);
        route.project_id = Some("p");
        let url = vertex_url(&route, &env, no_adc, "google", "streamGenerateContent").unwrap();
        assert!(url.starts_with(prefix), "{url}");
        assert!(url.ends_with("/publishers/google/models/gemini-2.5-pro:streamGenerateContent"));
    }
    let projects: &[(Option<&str>, Vars, Option<&str>)] = &[
        (
            Some("grant"),
            &[("GOOGLE_CLOUD_PROJECT", "env")],
            Some("grant"),
        ),
        (None, &[("GOOGLE_CLOUD_PROJECT", "env")], Some("env")),
        (None, &[("GCP_PROJECT", "gcp")], Some("gcp")),
        (None, &[("GCLOUD_PROJECT", "gcloud")], Some("gcloud")),
        (None, &[], None),
    ];
    for (grant, env, expected) in projects {
        let env = env_of(env);
        let resolved = project(*grant, &env, no_adc).ok();
        assert_eq!(resolved.as_deref(), *expected);
    }
    assert_eq!(
        project(None, &env_of(&[]), || Ok("adc".into())).unwrap(),
        "adc"
    );
}

#[test]
fn replay_scope_survives_token_refresh_but_not_a_credential_or_project_change() {
    let env = env_of(&[]);
    let url = "https://aiplatform.googleapis.com/v1/projects/p/locations/global/publishers/google/models/gemini-2.5-pro:streamGenerateContent?alt=sse";
    let scope = |route: &Route<'_>, token: &'static str, source: &'static str, url: &str| {
        let bearer = bearer(route, &env, || Ok((token.into(), source.into())), || None).unwrap();
        assert!(
            bearer
                .headers
                .iter()
                .any(|(k, v)| k == "Authorization" && v == &format!("Bearer {token}"))
        );
        assert!(!bearer.account.contains(token));
        let headers: Vec<(&str, &str)> = bearer
            .headers
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        super::super::gemini::replay_scope(
            &Endpoint {
                url,
                auth: None,
                model: "gemini-2.5-pro",
                headers: &headers,
            },
            Some(&bearer.account),
        )
    };
    let adc = route("https://aiplatform.googleapis.com", None);
    let first = scope(&adc, "ya29.first", "file:/adc.json:authorized_user", url);
    assert_eq!(
        first,
        scope(
            &adc,
            "ya29.refreshed",
            "file:/adc.json:authorized_user",
            url
        ),
        "a token refresh keeps thoughtSignature/functionCall history"
    );
    assert_ne!(first, scope(&adc, "ya29.first", "metadata", url));
    assert_ne!(
        first,
        scope(
            &adc,
            "ya29.first",
            "file:/adc.json:authorized_user",
            &url.replace("projects/p/", "projects/q/")
        )
    );
    // A configured or OAuth bearer is labelled by its source, never by its value.
    let configured = route("https://aiplatform.googleapis.com", Some("ya29.one"));
    let rotated = route("https://aiplatform.googleapis.com", Some("ya29.two"));
    assert_eq!(
        scope(&configured, "ya29.one", "unused", url),
        scope(&rotated, "ya29.two", "unused", url)
    );
    let mut oauth = route("https://aiplatform.googleapis.com", Some("ya29.one"));
    oauth.account_id = Some("acct");
    assert_ne!(
        scope(&oauth, "ya29.one", "unused", url),
        scope(&configured, "ya29.one", "unused", url)
    );
}

#[test]
fn priority_tier_is_a_vertex_header_and_other_tiers_send_nothing() {
    for (tier, expected) in [("priority", true), ("flex", false), ("none", false)] {
        let mut profile = ModelProfile::minimal("google-vertex", "gemini-2.5-pro");
        profile.request_tiers.service_tier = tier.into();
        let mut headers = Vec::new();
        priority_header(&mut headers, Some(&profile));
        assert_eq!(
            headers == [(SHARED_REQUEST_TYPE.to_owned(), "priority".to_owned())],
            expected,
            "{tier}: {headers:?}"
        );
    }
    let mut headers = Vec::new();
    priority_header(&mut headers, None);
    assert!(headers.is_empty());
}

#[test]
fn express_keys_use_the_project_less_global_path_and_are_refused_for_claude() {
    for (auth, express) in [
        (Some("AIzaSyExample"), true),
        (Some("AQ.Ab8Example"), true),
        (Some("ya29.access-token"), false),
        (None, false),
    ] {
        assert_eq!(express_key(&route("", auth)).is_some(), express, "{auth:?}");
    }
    // Express mode always uses the global host, whatever Vertex host is configured.
    for base_url in [
        "",
        "https://us-central1-aiplatform.googleapis.com/",
        "https://aiplatform.eu.rep.googleapis.com",
    ] {
        assert_eq!(
            express_url(&route(base_url, Some("AIzaSyExample"))),
            "https://aiplatform.googleapis.com/v1/publishers/google/models/gemini-2.5-pro:streamGenerateContent?alt=sse",
            "{base_url}"
        );
    }
    let mut claude = route("", Some("AIzaSyExample"));
    claude.protocol = ApiProtocol::VertexAnthropic;
    let error = exchange_anthropic(
        &claude,
        Exchange::test(
            &Chat {
                messages: vec![json!({"role":"user","content":"hi"})],
                tools: vec![],
                temperature: 0.0,
                max_tokens: 16,
                seed: None,
            },
            1,
            &mut None,
            &mut |_| true,
        ),
    )
    .unwrap_err();
    assert!(error.to_string().contains("express-mode"), "{error}");
}

#[test]
fn claude_uses_raw_predict_unless_streaming() {
    assert_eq!(anthropic_method(true), "streamRawPredict");
    assert_eq!(anthropic_method(false), "rawPredict");
}
