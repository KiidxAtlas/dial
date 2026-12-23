use super::*;

#[test]
fn extended_protocols_are_exactly_the_new_transports() {
    for p in [
        ApiProtocol::ChatCompletions,
        ApiProtocol::Responses,
        ApiProtocol::Anthropic,
        ApiProtocol::Gemini,
        ApiProtocol::Ollama,
    ] {
        assert_ne!(Wire::of(p), Wire::Transport, "{}", p.as_str());
    }
    for p in [
        ApiProtocol::Bedrock,
        ApiProtocol::Vertex,
        ApiProtocol::VertexAnthropic,
        ApiProtocol::AzureResponses,
        ApiProtocol::Copilot,
        ApiProtocol::GitlabDuo,
        ApiProtocol::FactoryDroid,
        ApiProtocol::DevinAgent,
        ApiProtocol::Cursor,
        ApiProtocol::GitlabDuoAgent,
        ApiProtocol::AgyAcp,
    ] {
        assert_eq!(Wire::of(p), Wire::Transport, "{}", p.as_str());
    }
}

#[test]
fn non_chat_model_kinds_are_rejected_before_any_request() {
    use llm::catalog::ModelKind;
    for kind in [
        ModelKind::Embedding,
        ModelKind::Rerank,
        ModelKind::Image,
        ModelKind::Audio,
    ] {
        let mut remote = backend(endpoint("https://must-not-connect.invalid")).with_metadata(
            llm::catalog::ModelMetadata {
                kind,
                ..Default::default()
            },
        );
        let error = remote
            .chat(None, &request(), 1, None)
            .unwrap_err()
            .to_string();
        assert!(error.contains("not a chat model"), "{error}");
        assert!(!error.contains("SECRET-PROMPT"));
    }
}

#[test]
fn url_normalization() {
    for (base, want) in [
        (
            "https://api.openai.com/v1",
            "https://api.openai.com/v1/chat/completions",
        ),
        (
            "https://api.openai.com/v1/",
            "https://api.openai.com/v1/chat/completions",
        ),
        (
            "https://openrouter.ai/api/v1",
            "https://openrouter.ai/api/v1/chat/completions",
        ),
        (
            "http://localhost:11434",
            "http://localhost:11434/v1/chat/completions",
        ),
        (
            "http://127.0.0.1:8000/",
            "http://127.0.0.1:8000/v1/chat/completions",
        ),
        (
            "https://example.com",
            "https://example.com/v1/chat/completions",
        ),
        (
            "https://g.example/v1beta/openai",
            "https://g.example/v1beta/openai/chat/completions",
        ),
        (
            "http://[::1]:9000/v1",
            "http://[::1]:9000/v1/chat/completions",
        ),
    ] {
        assert_eq!(endpoint_url(base, false).unwrap(), want, "{base}");
    }
}

#[test]
fn url_validation() {
    for bad in [
        "ftp://example.com/v1",
        "example.com/v1",
        "file:///etc/passwd",
        "https://user:pw@example.com/v1",
        "https://example.com/v1?key=abc",
        "",
        "https://",
    ] {
        let error = endpoint_url(bad, false).unwrap_err().to_string();
        assert!(!error.contains("pw@") && !error.contains("abc"), "{error}");
        assert!(
            endpoint_url(bad, true).is_err(),
            "{bad} must be rejected even when insecure is allowed"
        );
    }
}

#[test]
fn plain_http_only_for_local_hosts_unless_flagged() {
    for local in [
        "http://localhost:1/v1",
        "http://127.0.0.1:1",
        "http://192.168.1.20:8000/v1",
        "http://10.0.0.5/v1",
        "http://172.16.3.4/v1",
        "http://[::1]:1",
        "http://studio.local:1234/v1",
    ] {
        assert!(endpoint_url(local, false).is_ok(), "{local}");
    }
    for remote in [
        "http://api.example.com/v1",
        "http://8.8.8.8/v1",
        "http://172.32.0.1/v1",
    ] {
        let error = endpoint_url(remote, false).unwrap_err().to_string();
        assert!(error.contains("plain http"), "{error}");
        assert!(endpoint_url(remote, true).is_ok(), "{remote}");
    }
    assert!(endpoint_url("https://api.example.com/v1", false).is_ok());
}

#[test]
fn validate_checks_model_and_key() {
    assert!(validate(&endpoint("https://e.com/v1"), false).is_ok());
    let blank = ProviderKind::Endpoint {
        base_url: "https://e.com".into(),
        model: " ".into(),
        api_key: None,
    };
    assert!(validate(&blank, false).is_err());
    let bad_key = ProviderKind::Endpoint {
        base_url: "https://e.com".into(),
        model: "m".into(),
        api_key: Some("a b".into()),
    };
    let error = validate(&bad_key, false).unwrap_err().to_string();
    assert!(!error.contains("a b"));
    assert!(
        validate(
            &ProviderKind::Local {
                model_dir: String::new()
            },
            false
        )
        .is_err()
    );
}

#[test]
fn describe_and_debug_never_show_the_key_or_userinfo() {
    let kind = ProviderKind::Endpoint {
        base_url: "https://user:hunter2@example.com/v1?token=abc".into(),
        model: "m".into(),
        api_key: Some("sk-secret".into()),
    };
    let shown = format!("{kind:?} {}", backend(kind.clone()).describe());
    for secret in ["sk-secret", "hunter2", "token=abc"] {
        assert!(!shown.contains(secret), "{shown}");
    }
    assert!(shown.contains("example.com"));

    let anthropic = ProviderKind::AnthropicEndpoint {
        base_url: "https://api.anthropic.com/v1".into(),
        model: "claude-test".into(),
        api_key: Some("anth-secret".into()),
    };
    assert!(!format!("{anthropic:?}").contains("anth-secret"));
}

#[test]
fn capabilities_and_labels() {
    let local = backend(ProviderKind::Local {
        model_dir: "/models/SmolLM2".into(),
    });
    assert!(local.supports_adapters());
    assert_eq!(local.model_label(), SERVER_MODEL);
    assert!(local.describe().contains("SmolLM2"));
    let remote = backend(endpoint("https://e.com/v1"));
    assert!(!remote.supports_adapters());
    assert_eq!(remote.model_label(), "gpt-x");
}

#[test]
fn endpoint_rejects_adapters_and_bad_urls_without_network() {
    let mut remote = backend(endpoint("https://e.com/v1"));
    let error = remote
        .chat(Some(Path::new("/adapter")), &request(), 5, None)
        .unwrap_err()
        .to_string();
    assert!(error.contains("adapter"), "{error}");
    let mut insecure = backend(endpoint("http://api.example.com/v1"));
    let error = insecure
        .chat(None, &request(), 5, None)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("plain http") && !error.contains("sk-secret"),
        "{error}"
    );
}

#[test]
fn endpoint_chat_sends_key_model_and_path() {
    let server = fake::serve(vec![ok("pong")]);
    let mut remote = backend(endpoint(&format!("{}/v1", server.url)));
    let reply = remote.chat(None, &request(), 5, None).unwrap();
    assert_eq!(reply.text, "pong");
    let seen = server.requests().remove(0);
    assert_eq!(request_line(&seen), "POST /v1/chat/completions HTTP/1.1");
    assert_eq!(
        header(&seen, "authorization").as_deref(),
        Some("Bearer sk-secret")
    );
    assert_eq!(fake::body(&seen)["model"], "gpt-x");
}

#[test]
fn endpoint_streams_when_a_callback_is_given() {
    let chunk = |c: &str| {
        format!(
            "data: {}\n\n",
            json!({"choices": [{"delta": {"content": c}}]})
        )
    };
    let body = format!(
        "{}{}data: {}\n\ndata: [DONE]\n\n",
        chunk("a"),
        chunk("b"),
        json!({"choices": [{"delta": {}, "finish_reason": "stop"}]})
    );
    let server = fake::serve(vec![Script::Sse(body)]);
    let mut remote = backend(endpoint(&format!("{}/v1", server.url)));
    let mut seen = String::new();
    let mut on_text = |piece: &str| {
        seen.push_str(piece);
        true
    };
    let reply = remote
        .chat(None, &request(), 5, Some(&mut on_text))
        .unwrap();
    assert_eq!(reply.text, "ab");
    assert_eq!(seen, "ab");
    assert_eq!(fake::body(&server.requests()[0])["stream"], true);
    assert!(
        reply.first_output.is_some(),
        "streamed text stamps first output"
    );
    assert_eq!(
        reply.requested_effort, None,
        "no profile keeps the provider default"
    );
    let server = fake::serve(vec![ok("whole")]);
    let mut profile = llm::profiles::ModelProfile::minimal("lm-studio", "gpt-x");
    profile.capabilities.reasoning = llm::profiles::ReasoningApi::OpenaiEffort;
    profile.capabilities.reasoning_efforts = vec![llm::profiles::ReasoningEffort::Medium];
    profile.reasoning_effort = Some(llm::profiles::ReasoningEffort::Medium);
    let mut remote = backend(endpoint(&format!("{}/v1", server.url))).with_profile(profile);
    let reply = remote.chat(None, &request(), 5, None).unwrap();
    assert_eq!(
        reply.first_output, None,
        "an unstreamed reply has no first-output time"
    );
    assert_eq!(reply.requested_effort.as_deref(), Some("medium"));
}

#[test]
fn tool_free_auxiliary_requests_keep_an_array_tools_field_on_the_wire() {
    // Semantic find and other ranking calls offer no tools. Strict OpenAI-compatible servers reject a
    // missing or null `tools`, so the empty array must survive profile transforms. Constrained repair
    // is skipped when there is nothing to repair; a toolful request keeps its tools.
    let mut repair = llm::profiles::ModelProfile::minimal("lm-studio", "gpt-x");
    repair.tool_repair = true;
    let read =
        json!({"type":"function","function":{"name":"read_file","parameters":{"type":"object"}}});
    for (profile, tools) in [(None, vec![]), (Some(repair), vec![]), (None, vec![read])] {
        let toolful = !tools.is_empty();
        let server = fake::serve(vec![ok("ranked")]);
        let mut remote = backend(endpoint(&format!("{}/v1", server.url)));
        if let Some(profile) = profile {
            remote = remote.with_profile(profile);
        }
        let mut req = request();
        req.tools = tools;
        assert_eq!(remote.chat(None, &req, 5, None).unwrap().text, "ranked");
        let body = fake::body(&server.requests()[0]);
        if toolful {
            assert_eq!(body["tools"][0]["function"]["name"], "read_file", "{body}");
        } else {
            assert_eq!(body.get("tools"), Some(&json!([])), "{body}");
            assert!(body.get("response_format").is_none(), "{body}");
        }
    }
}

#[test]
fn unconfigured_route_refuses_requests_with_model_setup_guidance() {
    let mut skipped = backend(ProviderKind::Unconfigured {
        reason: String::new(),
    });
    assert_eq!(skipped.model_label(), UNCONFIGURED_MODEL);
    assert!(!skipped.local_inference());
    let error = skipped
        .chat(None, &request(), 1, None)
        .unwrap_err()
        .to_string();
    assert!(error.starts_with("No model is selected"), "{error}");
    assert!(error.contains("/model"), "{error}");

    let mut failed = backend(ProviderKind::Unconfigured {
        reason: "credentials expired".into(),
    });
    let error = failed
        .chat(None, &request(), 1, None)
        .unwrap_err()
        .to_string();
    assert!(error.contains("(credentials expired)"), "{error}");
    assert!(error.contains("/providers"), "{error}");
}
