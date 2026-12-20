use super::*;
use crate::llm::fake;

#[test]
fn direct_access_fixture_parses_proxy_token_and_routing_headers() {
    let access = parse_direct_access(
        &json!({"token":"proxy-token","headers":{"x-gitlab-instance-id":"instance","n":1}}),
    )
    .unwrap();
    assert_eq!(access.token, "proxy-token");
    assert_eq!(
        access.headers,
        [("x-gitlab-instance-id".to_owned(), "instance".to_owned())]
    );
    assert!(access.expires > Instant::now() + Duration::from_secs(24 * 60));
    assert!(parse_direct_access(&json!({"headers":{}})).is_err());
    assert!(parse_direct_access(&json!({"token":"","headers":{}})).is_err());
    assert!(parse_direct_access(&json!({"token":"t"})).is_err());
}

#[test]
fn models_route_to_their_proxy_with_upstream_ids() {
    for (model, wire, upstream) in [
        ("duo-chat-opus-4-6", DuoWire::Anthropic, "claude-opus-4-6"),
        (
            "duo-chat-sonnet-4-5",
            DuoWire::Anthropic,
            "claude-sonnet-4-5-20250929",
        ),
        (
            "claude-haiku-4-5-20251001",
            DuoWire::Anthropic,
            "claude-haiku-4-5-20251001",
        ),
        ("duo-chat-gpt-5-codex", DuoWire::Responses, "gpt-5-codex"),
        (
            "duo-chat-gpt-5-2-codex",
            DuoWire::Responses,
            "gpt-5.2-codex",
        ),
        ("gpt-5-codex", DuoWire::Responses, "gpt-5-codex"),
        (
            "duo-chat-gpt-5-1",
            DuoWire::Completions,
            "gpt-5.1-2025-11-13",
        ),
        (
            "duo-chat-gpt-5-mini",
            DuoWire::Completions,
            "gpt-5-mini-2025-08-07",
        ),
        (
            "gpt-5.1-2025-11-13",
            DuoWire::Completions,
            "gpt-5.1-2025-11-13",
        ),
    ] {
        assert_eq!(duo_route(model), (wire, upstream), "{model}");
    }
}

#[test]
fn gateway_urls_keep_the_upstream_paths_the_proxies_allow() {
    for base in [
        "https://cloud.gitlab.com/ai/v1/proxy/anthropic",
        "https://cloud.gitlab.com/ai/v1/proxy/anthropic/",
        "https://cloud.gitlab.com/ai/v1/proxy/anthropic/messages",
        "https://cloud.gitlab.com/ai/v1/proxy/anthropic/v1/messages",
        "https://cloud.gitlab.com",
    ] {
        assert_eq!(
            gateway_url(base, DuoWire::Anthropic),
            "https://cloud.gitlab.com/ai/v1/proxy/anthropic/v1/messages",
            "{base}"
        );
        assert_eq!(
            gateway_url(base, DuoWire::Responses),
            "https://cloud.gitlab.com/ai/v1/proxy/openai/v1/responses",
            "{base}"
        );
        assert_eq!(
            gateway_url(base, DuoWire::Completions),
            "https://cloud.gitlab.com/ai/v1/proxy/openai/v1/chat/completions",
            "{base}"
        );
    }
}

fn run(fake: &fake::Fake, model: &str, token: &str) -> Result<Reply> {
    let base = format!("{}/ai/v1/proxy/anthropic", fake.url);
    exchange_at(
        &format!("{}/api/v4/ai/third_party_agents/direct_access", fake.url),
        &Route {
            cwd: None,
            protocol: ApiProtocol::GitlabDuo,
            base_url: &base,
            model,
            auth: Some(token),
            account_id: None,
            headers: &[],
            project_id: None,
            allow_insecure: true,
            session_id: None,
            request_id: None,
        },
        &Chat {
            messages: vec![json!({"role": "user", "content": "hi"})],
            tools: vec![],
            temperature: 0.0,
            max_tokens: 16,
            seed: None,
        },
        crate::llm::Limits {
            timeout_secs: 5,
            interrupt: Arc::new(AtomicBool::new(false)),
        },
        &mut None,
        None,
        &mut |_| true,
    )
}

#[test]
fn direct_access_is_cached_per_credential_and_each_route_uses_its_proxy() {
    let token = "glpat-duo-cache-fixture";
    let direct = fake::json(
        200,
        &json!({"token":"proxy-token","headers":{"X-Gitlab-Instance-Id":"instance"}}),
    );
    let anthropic = fake::json(
        200,
        &json!({"content":[{"type":"text","text":"claude"}],"stop_reason":"end_turn"}),
    );
    let chat = fake::json(
        200,
        &json!({"choices": [{"finish_reason": "stop", "message": {"content": "gpt"}}]}),
    );
    let server = fake::serve(vec![direct, anthropic, chat]);
    assert_eq!(
        run(&server, "duo-chat-sonnet-4-6", token).unwrap().text,
        "claude"
    );
    assert_eq!(run(&server, "duo-chat-gpt-5-1", token).unwrap().text, "gpt");
    let requests = server.requests();
    assert_eq!(
        requests.len(),
        3,
        "the second turn reuses the direct-access token"
    );

    assert_eq!(
        fake::request_line(&requests[0]),
        "POST /api/v4/ai/third_party_agents/direct_access HTTP/1.1"
    );
    assert_eq!(
        fake::header(&requests[0], "Authorization").as_deref(),
        Some("Bearer glpat-duo-cache-fixture")
    );

    let claude = &requests[1];
    assert_eq!(
        fake::request_line(claude),
        "POST /ai/v1/proxy/anthropic/v1/messages HTTP/1.1"
    );
    assert_eq!(fake::body(claude)["model"], "claude-sonnet-4-6");
    assert_eq!(
        fake::header(claude, "Authorization").as_deref(),
        Some("Bearer proxy-token")
    );
    assert_eq!(fake::header(claude, "x-api-key"), None);
    assert_eq!(
        fake::header(claude, "X-Gitlab-Instance-Id").as_deref(),
        Some("instance")
    );

    let gpt = &requests[2];
    assert_eq!(
        fake::request_line(gpt),
        "POST /ai/v1/proxy/openai/v1/chat/completions HTTP/1.1"
    );
    assert_eq!(fake::body(gpt)["model"], "gpt-5.1-2025-11-13");
    assert_eq!(
        fake::header(gpt, "Authorization").as_deref(),
        Some("Bearer proxy-token")
    );
    assert_eq!(
        fake::header(gpt, "X-Gitlab-Instance-Id").as_deref(),
        Some("instance")
    );
}

#[test]
fn a_refused_direct_access_token_is_not_reused() {
    let token = "glpat-duo-refused-fixture";
    let direct = || fake::json(200, &json!({"token":"proxy-token","headers":{}}));
    let server = fake::serve(vec![
        direct(),
        fake::json(401, &json!({"error": {"message": "expired"}})),
        direct(),
        fake::json(
            200,
            &json!({"choices": [{"finish_reason": "stop", "message": {"content": "ok"}}]}),
        ),
    ]);
    assert!(run(&server, "duo-chat-gpt-5-mini", token).is_err());
    assert_eq!(
        run(&server, "duo-chat-gpt-5-mini", token).unwrap().text,
        "ok"
    );
    let requests = server.requests();
    assert_eq!(
        fake::request_line(&requests[2]),
        "POST /api/v4/ai/third_party_agents/direct_access HTTP/1.1"
    );
}
