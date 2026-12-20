use super::*;
use crate::llm::errors::{self, ErrorClass};
use crate::llm::fake;
use serde_json::json;

fn request_with(
    base_url: &str,
    model: &str,
    token: &str,
    headers: &[(&str, &str)],
    messages: Vec<Value>,
) -> Result<Reply> {
    exchange(
        &Route {
            cwd: None,
            protocol: ApiProtocol::Copilot,
            base_url,
            model,
            auth: Some(token),
            account_id: None,
            headers,
            project_id: None,
            allow_insecure: true,
            session_id: None,
            request_id: None,
        },
        &Chat {
            messages,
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
}

/// Each test uses its own token so the process-wide identity cache never couples tests.
fn request(base_url: &str, token: &str) -> Result<Reply> {
    request_with(
        base_url,
        "gpt-4.1",
        token,
        &[("X-Fixture", "operator-header")],
        vec![json!({"role": "user", "content": "hello"})],
    )
}

fn chat_ok() -> fake::Script {
    fake::json(
        200,
        &json!({"choices": [{"finish_reason": "stop", "message": {"content": "hello back"}}]}),
    )
}

fn integration_ids(requests: &[Vec<u8>]) -> Vec<String> {
    requests
        .iter()
        .map(|raw| fake::header(raw, "Copilot-Integration-Id").unwrap_or_default())
        .collect()
}

#[test]
fn unsupported_model_retries_as_the_cli_then_adds_account_recovery_to_the_typed_failure() {
    let denied = || {
        fake::json(
            400,
            &json!({"error": {"message": "The requested model is not supported.", "code": "model_not_supported"}}),
        )
    };
    let server = fake::serve(vec![denied(), denied()]);
    let error = request(&server.url, "token-unsupported").unwrap_err();
    let diagnostic = error.to_string();
    for detail in ["Copilot", "gpt-4.1", "policy", "plan", "/models"] {
        assert!(diagnostic.contains(detail), "missing {detail:?}: {error:#}");
    }
    assert!(diagnostic.to_lowercase().contains("enable"), "{error:#}");
    let http = error.downcast_ref::<crate::llm::HttpError>().unwrap();
    assert_eq!(http.status, 400);
    assert_eq!(http.class, ErrorClass::Fatal);
    assert!(
        http.to_string()
            .contains("The requested model is not supported.")
    );
    assert_eq!(errors::classify(&error), ErrorClass::Fatal);
    assert!(!errors::classify(&error).is_retryable());
    let requests = server.requests();
    assert_eq!(
        integration_ids(&requests),
        [CHAT_INTEGRATION_ID, CLI_INTEGRATION_ID],
        "one identity retry, never a loop"
    );
}

#[test]
fn other_bad_requests_and_auth_failures_are_not_retried_or_given_model_policy_advice() {
    for (status, message, class) in [
        (400, "Invalid request parameter", ErrorClass::Fatal),
        (
            401,
            "The requested model is not supported.",
            ErrorClass::Auth,
        ),
    ] {
        let server = fake::serve(vec![fake::json(
            status,
            &json!({"error": {"message": message}}),
        )]);
        let error = request(&server.url, "token-other-failures").unwrap_err();
        let http = error.downcast_ref::<crate::llm::HttpError>().unwrap();
        assert_eq!(http.status, status);
        assert_eq!(http.class, class);
        assert_eq!(errors::classify(&error), class);
        assert!(http.to_string().contains(message));
        assert_eq!(error.to_string(), http.to_string());
        assert_eq!(server.requests().len(), 1);
    }
}

#[test]
fn denied_chat_identity_retries_once_as_the_cli_and_later_requests_start_there() {
    let token = "token-identity-cache";
    let forbidden = || fake::json(403, &json!({"error": {"message": "Forbidden"}}));
    let server = fake::serve(vec![forbidden(), chat_ok(), chat_ok()]);
    assert_eq!(request(&server.url, token).unwrap().text, "hello back");
    assert_eq!(request(&server.url, token).unwrap().text, "hello back");
    assert_eq!(
        integration_ids(&server.requests()),
        [CHAT_INTEGRATION_ID, CLI_INTEGRATION_ID, CLI_INTEGRATION_ID],
        "the learned identity is reused for the same credential and endpoint"
    );

    // An explicit identity is never second-guessed: the denial is returned as is.
    let server = fake::serve(vec![forbidden()]);
    let error = request_with(
        &server.url,
        "gpt-4.1",
        "token-explicit-identity",
        &[("copilot-integration-id", "custom-surface")],
        vec![json!({"role": "user", "content": "hello"})],
    )
    .unwrap_err();
    assert_eq!(
        error
            .downcast_ref::<crate::llm::HttpError>()
            .unwrap()
            .status,
        403
    );
    let requests = server.requests();
    assert_eq!(integration_ids(&requests), ["custom-surface"]);
    let head = String::from_utf8_lossy(&requests[0]).to_ascii_lowercase();
    assert_eq!(head.matches("copilot-integration-id:").count(), 1);
}

#[test]
fn successful_chat_keeps_the_selected_model_route_and_identity_headers() {
    let server = fake::serve(vec![chat_ok()]);
    assert_eq!(
        request(&server.url, "token-chat-route").unwrap().text,
        "hello back"
    );
    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    let raw = &requests[0];
    assert_eq!(fake::request_line(raw), "POST /chat/completions HTTP/1.1");
    assert_eq!(fake::body(raw)["model"], "gpt-4.1");
    assert_eq!(
        fake::header(raw, "Authorization").as_deref(),
        Some("Bearer token-chat-route")
    );
    assert_eq!(
        fake::header(raw, "X-Fixture").as_deref(),
        Some("operator-header")
    );
    for (name, value) in COPILOT_HEADERS {
        assert_eq!(fake::header(raw, name).as_deref(), Some(value), "{name}");
    }
    for (name, value) in [
        ("Copilot-Integration-Id", CHAT_INTEGRATION_ID),
        ("X-Initiator", "user"),
        ("X-Interaction-Type", "conversation-user"),
    ] {
        assert_eq!(fake::header(raw, name).as_deref(), Some(value), "{name}");
    }
    assert_eq!(fake::header(raw, "Copilot-Vision-Request"), None);
}

#[test]
fn claude_models_use_copilot_messages_with_bearer_auth_and_responses_models_use_responses() {
    let server = fake::serve(vec![fake::json(
        200,
        &json!({"content":[{"type":"text","text":"ok"}],"stop_reason":"end_turn"}),
    )]);
    let reply = request_with(
        &server.url,
        "claude-opus-4.5",
        "token-claude-route",
        &[],
        vec![json!({"role": "user", "content": "hello"})],
    )
    .unwrap();
    assert_eq!(reply.text, "ok");
    let requests = server.requests();
    let raw = &requests[0];
    assert_eq!(fake::request_line(raw), "POST /v1/messages HTTP/1.1");
    assert_eq!(fake::body(raw)["model"], "claude-opus-4.5");
    assert_eq!(
        fake::header(raw, "Authorization").as_deref(),
        Some("Bearer token-claude-route")
    );
    assert_eq!(fake::header(raw, "x-api-key"), None);
    assert_eq!(
        fake::header(raw, "Copilot-Integration-Id").as_deref(),
        Some(CHAT_INTEGRATION_ID)
    );

    let server = fake::serve(vec![fake::json(404, &json!({"error": {"message": "x"}}))]);
    request_with(
        &server.url,
        "gpt-5.5",
        "token-responses-route",
        &[],
        vec![json!({"role": "user", "content": "hello"})],
    )
    .unwrap_err();
    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(fake::request_line(&requests[0]), "POST /responses HTTP/1.1");
    assert_eq!(
        fake::header(&requests[0], "Authorization").as_deref(),
        Some("Bearer token-responses-route")
    );
    assert_eq!(
        fake::header(&requests[0], "X-GitHub-Api-Version").as_deref(),
        Some("2026-08-01")
    );
}

#[test]
fn model_ids_route_like_the_copilot_api_route_table() {
    for (model, wire) in [
        ("claude-opus-4.5", CopilotWire::Anthropic),
        ("claude-sonnet-4", CopilotWire::Anthropic),
        ("claude-haiku-4.5", CopilotWire::Anthropic),
        ("claude-fable-5.1", CopilotWire::Anthropic),
        ("claude-mythos-1", CopilotWire::Anthropic),
        ("gpt-5", CopilotWire::Responses),
        ("gpt-5-mini", CopilotWire::Responses),
        ("gpt-5.1-codex", CopilotWire::Responses),
        ("gpt-6-luna", CopilotWire::Responses),
        ("oswe-vscode-prime", CopilotWire::Responses),
        ("mai-code-1-flash-picker", CopilotWire::Responses),
        ("grok-4.5", CopilotWire::Responses),
        ("grok-4.6-1m", CopilotWire::Responses),
        ("grok-code-fast-1", CopilotWire::Completions),
        ("gpt-4.1", CopilotWire::Completions),
        ("gpt-4o", CopilotWire::Completions),
        ("gemini-2.5-pro", CopilotWire::Completions),
        ("claude-3.5-sonnet", CopilotWire::Completions),
    ] {
        assert_eq!(copilot_wire(model), wire, "{model}");
    }
    for (base, wire, url) in [
        (
            "https://api.githubcopilot.com/",
            CopilotWire::Completions,
            "https://api.githubcopilot.com/chat/completions",
        ),
        (
            "https://enterprise.example/chat/completions",
            CopilotWire::Completions,
            "https://enterprise.example/chat/completions",
        ),
        (
            "https://enterprise.example/chat/completions",
            CopilotWire::Anthropic,
            "https://enterprise.example/v1/messages",
        ),
        (
            "https://api.business.githubcopilot.com",
            CopilotWire::Responses,
            "https://api.business.githubcopilot.com/responses",
        ),
    ] {
        assert_eq!(copilot_url(base, wire), url, "{base} {wire:?}");
    }
}

#[test]
fn initiator_interaction_and_vision_headers_follow_the_conversation() {
    let image = json!({"type": "image_url", "image_url": {"url": "data:image/png;base64,AA=="}});
    let header = |headers: &[(&'static str, String)], name: &str| {
        headers
            .iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| value.clone())
    };
    for (label, overrides, messages, initiator, vision) in [
        ("empty", vec![], vec![], "user", false),
        (
            "user turn",
            vec![],
            vec![json!({"role": "user", "content": "hi"})],
            "user",
            false,
        ),
        (
            "tool result",
            vec![],
            vec![
                json!({"role": "user", "content": "hi"}),
                json!({"role": "tool", "tool_call_id": "c", "content": "x"}),
            ],
            "agent",
            false,
        ),
        (
            "assistant prefill",
            vec![],
            vec![json!({"role": "assistant", "content": "x"})],
            "agent",
            false,
        ),
        (
            "anthropic tool_result block",
            vec![],
            vec![json!({"role": "user", "content": [{"type": "tool_result"}]})],
            "agent",
            false,
        ),
        (
            "attribution",
            vec![],
            vec![json!({"role": "tool", "attribution": "User", "content": "x"})],
            "user",
            false,
        ),
        (
            "override",
            vec![("X-Initiator", "agent"), ("x-initiator", "bogus")],
            vec![json!({"role": "user", "content": "hi"})],
            "agent",
            false,
        ),
        (
            "earlier image",
            vec![],
            vec![
                json!({"role": "user", "content": [{"type": "text", "text": "see"}, image.clone()]}),
                json!({"role": "assistant", "content": "seen"}),
                json!({"role": "user", "content": "and now?"}),
            ],
            "user",
            true,
        ),
        (
            "tool image",
            vec![],
            vec![json!({"role": "tool", "tool_call_id": "c", "content": [image.clone()]})],
            "agent",
            true,
        ),
    ] {
        let headers = dynamic_headers(&overrides, &messages);
        assert_eq!(
            header(&headers, "X-Initiator").as_deref(),
            Some(initiator),
            "{label}"
        );
        assert_eq!(
            header(&headers, "X-Interaction-Type"),
            Some(format!("conversation-{initiator}")),
            "{label}"
        );
        assert_eq!(
            header(&headers, "Copilot-Vision-Request").as_deref(),
            vision.then_some("true"),
            "{label}"
        );
    }
}
