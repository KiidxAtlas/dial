use super::*;
use crate::llm::fake;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::json;

struct TestUi {
    auths: parking_lot::Mutex<Vec<(String, Option<String>)>>,
}

impl TestUi {
    fn new() -> Self {
        Self {
            auths: parking_lot::Mutex::default(),
        }
    }
}

impl super::super::Interaction for TestUi {
    fn auth(&self, url: &str, instructions: Option<&str>) {
        self.auths
            .lock()
            .push((url.to_owned(), instructions.map(str::to_owned)));
    }
    fn progress(&self, _: &str) {}
    fn prompt(&self, _: &str, _: Option<&str>, _: bool) -> Result<String> {
        Ok(String::new())
    }
}

fn idle() -> Arc<AtomicBool> {
    Arc::new(AtomicBool::new(false))
}

fn fake_jwt(payload: &Value) -> String {
    let header = URL_SAFE_NO_PAD.encode(r#"{"alg":"RS256","typ":"JWT"}"#);
    let claims = URL_SAFE_NO_PAD.encode(payload.to_string());
    format!("{header}.{claims}.sig")
}

#[test]
fn flow_routes_xai_oauth_to_grok_cli_proxy_with_required_headers() {
    assert_eq!(FLOW.id, "xai-oauth");
    assert_eq!(FLOW.base_url, INFERENCE_BASE_URL);
    assert_eq!(FLOW.protocol, ApiProtocol::Responses);
    const { assert!(FLOW.subscription) };
    assert!(FLOW.refresh.is_some());

    let credentials = Credentials {
        access: "xai-access-token".into(),
        account_id: Some("usr_123".into()),
        ..Credentials::default()
    };
    let shaped = access(&credentials).unwrap();
    assert_eq!(shaped.token.as_str(), "xai-access-token");
    assert_eq!(shaped.base_url.as_deref(), Some(INFERENCE_BASE_URL));
    assert_eq!(shaped.account_id.as_deref(), Some("usr_123"));
    let header = |name: &str| {
        shaped
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    };
    assert_eq!(header(TOKEN_AUTH_HEADER), Some(TOKEN_AUTH_VALUE));
    assert_eq!(header(CLIENT_VERSION_HEADER), Some(CLIENT_VERSION));
    assert_eq!(header(CLIENT_IDENTIFIER_HEADER), Some(CLIENT_IDENTIFIER));
    assert_eq!(header("User-Agent"), Some(USER_AGENT));
}

#[test]
fn discovery_rejects_non_xai_or_insecure_endpoints_in_production() {
    for (url, expected_ok) in [
        ("https://auth.x.ai/oauth2/token", true),
        ("https://x.ai/oauth2/token", true),
        ("http://auth.x.ai/oauth2/token", false),
        ("https://evil.example/oauth2/token", false),
        ("https://notx.ai/oauth2/token", false),
    ] {
        assert_eq!(
            validate_endpoint(url, "token endpoint", true).is_ok(),
            expected_ok,
            "{url}"
        );
    }
}

#[test]
fn device_login_discovers_endpoints_polls_until_complete_and_identifies_account() {
    let jwt = fake_jwt(&json!({
        "sub": "sub-from-jwt",
        "email": "jwt@example.test",
        "exp": 4_102_444_800u64,
    }));
    // Pre-allocate a single server with dynamic URLs referencing itself via relative paths
    // would need its own address; use two servers: discovery points at the auth server.
    let auth_server = fake::serve(vec![
        fake::json(
            200,
            &json!({
                "device_code": "dev-code-1",
                "user_code": "ABCD-1234",
                "verification_uri_complete": "https://auth.x.ai/device?code=ABCD-1234",
                "interval": 1,
                "expires_in": 60,
            }),
        ),
        fake::json(400, &json!({"error": "authorization_pending"})),
        fake::json(
            200,
            &json!({
                "access_token": jwt,
                "refresh_token": "rt-initial",
                "expires_in": 3600,
            }),
        ),
        fake::json(
            200,
            &json!({
                "sub": "sub-from-userinfo",
                "email": "user@example.test",
            }),
        ),
    ]);
    let discovery_server = fake::serve(vec![fake::json(
        200,
        &json!({
            "device_authorization_endpoint": format!("{}/oauth2/device/code", auth_server.url),
            "token_endpoint": format!("{}/oauth2/token", auth_server.url),
            "userinfo_endpoint": format!("{}/oauth2/userinfo", auth_server.url),
        }),
    )]);

    let ui = TestUi::new();
    let login = Login {
        ui: &ui,
        cancel: idle(),
    };
    let credentials = login_at(&login, &discovery_server.url, None, false).unwrap();
    assert_eq!(credentials.access, jwt);
    assert_eq!(credentials.refresh, "rt-initial");
    assert_eq!(credentials.email.as_deref(), Some("user@example.test"));
    assert_eq!(credentials.account_id.as_deref(), Some("sub-from-userinfo"));
    assert_eq!(credentials.expires_at_ms, 4_102_444_800_000 - 60_000);

    let shown = ui.auths.lock();
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].0, "https://auth.x.ai/device?code=ABCD-1234");
    assert_eq!(shown[0].1.as_deref(), Some("Enter code ABCD-1234"));

    let requests: Vec<String> = auth_server
        .requests()
        .into_iter()
        .map(|raw| String::from_utf8(raw).unwrap())
        .collect();
    assert_eq!(requests.len(), 4);
    assert!(requests[0].starts_with("POST /oauth2/device/code HTTP/1.1"));
    assert!(requests[0].contains(&format!("client_id={CLIENT}")));
    assert!(requests[1].starts_with("POST /oauth2/token HTTP/1.1"));
    assert!(requests[1].contains("device_code=dev-code-1"));
    assert!(requests[2].starts_with("POST /oauth2/token HTTP/1.1"));
    assert!(requests[3].starts_with("GET /oauth2/userinfo HTTP/1.1"));
    assert!(requests[3].to_ascii_lowercase().contains(&format!(
        "authorization: bearer {}",
        jwt.to_ascii_lowercase()
    )));
}

#[test]
fn refresh_rotates_token_preserves_identity_and_refuses_empty_refresh_token() {
    let empty = Credentials {
        access: "env-token".into(),
        refresh: String::new(),
        ..Credentials::default()
    };
    let err = refresh_at(&empty, "http://127.0.0.1:1", false, &idle()).unwrap_err();
    assert!(
        err.to_string().contains("no refresh token"),
        "unexpected error: {err:#}"
    );

    let auth_server = fake::serve(vec![
        fake::json(
            200,
            &json!({
                "access_token": "opaque-refreshed-token",
                "expires_in": 7200,
            }),
        ),
        fake::json(500, &json!({"error": "userinfo unavailable"})),
    ]);
    let discovery_server = fake::serve(vec![fake::json(
        200,
        &json!({
            "token_endpoint": format!("{}/oauth2/token", auth_server.url),
            "userinfo_endpoint": format!("{}/oauth2/userinfo", auth_server.url),
        }),
    )]);

    let existing = Credentials {
        access: "old-token".into(),
        refresh: "rt-keep".into(),
        email: Some("kept@example.test".into()),
        account_id: Some("acc-keep".into()),
        ..Credentials::default()
    };
    let refreshed = refresh_at(&existing, &discovery_server.url, false, &idle()).unwrap();
    assert_eq!(refreshed.access, "opaque-refreshed-token");
    assert_eq!(
        refreshed.refresh, "rt-keep",
        "server omitting refresh_token keeps the existing one"
    );
    assert_eq!(
        refreshed.email.as_deref(),
        Some("kept@example.test"),
        "failed userinfo preserves prior email"
    );
    assert_eq!(
        refreshed.account_id.as_deref(),
        Some("acc-keep"),
        "failed userinfo preserves prior account id"
    );
    assert!(refreshed.expires_at_ms > util::now_ms());

    let requests: Vec<String> = auth_server
        .requests()
        .into_iter()
        .map(|raw| String::from_utf8(raw).unwrap())
        .collect();
    assert_eq!(requests.len(), 2);
    assert!(requests[0].contains("grant_type=refresh_token"));
    assert!(requests[0].contains("refresh_token=rt-keep"));
}
