use super::*;
#[test]
fn runtime_wire_map_fixtures_cover_every_wire() {
    assert_eq!(factory_wire("claude-opus-5-5"), FactoryWire::Anthropic);
    assert_eq!(factory_wire("gpt-6-luna"), FactoryWire::Responses);
    assert_eq!(factory_wire("gemini-3.1-pro-preview"), FactoryWire::Gemini);
    assert_eq!(factory_wire("kimi-k3"), FactoryWire::Completions);
    assert_eq!(
        factory_upstream("grok-4.7", FactoryWire::Responses, None).unwrap(),
        "xai"
    );
    assert_eq!(
        factory_upstream("glm-5.3", FactoryWire::Completions, Some("eu")).unwrap(),
        "mistral"
    );
    assert!(factory_upstream("kimi-k3", FactoryWire::Completions, Some("eu")).is_err());
}
#[test]
fn proxy_url_fixtures_match_factory_wire_paths() {
    assert_eq!(
        factory_wire_url("https://api.factory.ai", FactoryWire::Anthropic),
        "https://api.factory.ai/api/llm/a/v1/messages"
    );
    assert_eq!(
        factory_wire_url("https://api.eu.factory.ai", FactoryWire::Responses),
        "https://api.eu.factory.ai/api/llm/o/v1/responses"
    );
    assert_eq!(
        factory_wire_url("https://api.factory.ai", FactoryWire::Completions),
        "https://api.factory.ai/api/llm/o/v1/chat/completions"
    );
    assert_eq!(
        factory_wire_url("https://api.factory.ai", FactoryWire::Gemini),
        "https://api.factory.ai/api/llm/g/v1/generate"
    );
}
#[test]
fn request_ids_are_v4_uuids() {
    let id = new_request_id().unwrap();
    assert_eq!(id.len(), 36);
    assert_eq!(&id[14..15], "4");
}
#[test]
fn proxy_requests_send_the_oauth_token_as_a_bearer_credential() {
    use crate::llm::fake;
    let server = fake::serve(vec![fake::json(
        200,
        &json!({"choices": [{"finish_reason": "stop", "message": {"content": "ok"}}]}),
    )]);
    let reply = exchange(
        &Route {
            cwd: None,
            protocol: ApiProtocol::FactoryDroid,
            base_url: &server.url,
            model: "kimi-k3",
            auth: Some("factory-token"),
            account_id: None,
            headers: &[],
            project_id: None,
            allow_insecure: true,
            session_id: Some("session-1"),
            request_id: Some("request-1"),
        },
        &Chat {
            messages: vec![json!({"role": "user", "content": "hi"})],
            tools: vec![],
            temperature: 0.0,
            max_tokens: 16,
            seed: None,
        },
        5,
        &mut None,
        Arc::new(AtomicBool::new(false)),
        None,
        &mut |_| true,
    )
    .unwrap();
    assert_eq!(reply.text, "ok");
    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        fake::request_line(&requests[0]),
        "POST /api/llm/o/v1/chat/completions HTTP/1.1"
    );
    assert_eq!(
        fake::header(&requests[0], "Authorization").as_deref(),
        Some("Bearer factory-token")
    );
    assert_eq!(
        fake::header(&requests[0], "x-api-provider").as_deref(),
        Some("fireworks")
    );
}
