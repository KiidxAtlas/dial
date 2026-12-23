use super::*;

#[test]
fn snapcompact_wire_family_follows_declared_protocol_not_model_name() {
    use crate::config::snapcompact::SnapcompactFamily as Family;
    use crate::llm::model_config::ApiProtocol as Protocol;
    let endpoint = || ProviderKind::Endpoint {
        base_url: "https://example.test/v1".into(),
        model: "claude-opus-4-7".into(),
        api_key: None,
    };
    for (protocol, expected) in [
        (None, Family::OpenAi),
        (Some(Protocol::Anthropic), Family::Anthropic),
        (Some(Protocol::Bedrock), Family::Anthropic),
        (Some(Protocol::VertexAnthropic), Family::Anthropic),
        (Some(Protocol::Gemini), Family::Google),
        (Some(Protocol::Vertex), Family::Google),
        (Some(Protocol::Responses), Family::OpenAi),
        (Some(Protocol::AzureResponses), Family::OpenAi),
        (Some(Protocol::Ollama), Family::Unknown),
        (Some(Protocol::Cursor), Family::Unknown),
    ] {
        let backend = Backend::new(endpoint(), "python".into(), 10).with_protocol(protocol);
        assert_eq!(
            backend.compaction_snapcompact_family(),
            expected,
            "{protocol:?}"
        );
        assert_eq!(
            backend.compaction_anthropic_family(),
            expected == Family::Anthropic
        );
    }
    let local = Backend::new(
        ProviderKind::Local {
            model_dir: "gpt-5.5".into(),
        },
        "python".into(),
        10,
    );
    assert_eq!(local.compaction_snapcompact_family(), Family::Unknown);
}

#[test]
fn live_handoff_is_offered_only_to_stateless_remote_routes() {
    let cases = [
        (endpoint("https://example.com/v1"), None, true),
        (
            endpoint("https://example.com/v1"),
            Some(ApiProtocol::Responses),
            true,
        ),
        (
            endpoint("https://example.com/v1"),
            Some(ApiProtocol::Anthropic),
            false,
        ),
        (anthropic_endpoint("https://example.com"), None, true),
        (
            anthropic_endpoint("https://example.com"),
            Some(ApiProtocol::Gemini),
            false,
        ),
        (endpoint("http://127.0.0.1:8080/v1"), None, false),
        (
            ProviderKind::Local {
                model_dir: "m".into(),
            },
            None,
            false,
        ),
        (ProviderKind::Apple, None, false),
    ];
    for (kind, protocol, expected) in cases {
        let backend = backend(kind).with_protocol(protocol);
        assert_eq!(backend.supports_live_handoff(), expected, "{protocol:?}");
    }
}

#[test]
fn anthropic_handoff_forces_tool_choice_none_and_keeps_tool_wire() {
    let req = Chat {
        messages: vec![
            json!({"role":"system","content":"sys"}),
            json!({"role":"user","content":"hi"}),
        ],
        tools: vec![
            json!({"type":"function","function":{"name":"read","description":"r","parameters":{"type":"object","properties":{}}}}),
        ],
        temperature: 0.0,
        max_tokens: 64,
        seed: None,
    };
    for parallel in [None, Some(true), Some(false)] {
        let mut normal = llm::profiles::ModelProfile::minimal("anthropic", "claude-test");
        normal.capabilities.parallel_tool_calls = parallel;
        let plain = anthropic_request_body("claude-test", &req, false, Some(&normal)).unwrap();
        let mut forced = normal.clone();
        forced.force_tool_choice_none = true;
        let handoff = anthropic_request_body("claude-test", &req, false, Some(&forced)).unwrap();
        assert_eq!(
            handoff["tool_choice"],
            json!({"type":"none"}),
            "{parallel:?}"
        );
        assert_eq!(handoff["tools"], plain["tools"]);
        assert_eq!(handoff["system"], plain["system"]);
        assert_eq!(handoff["messages"], plain["messages"]);
    }
}

#[test]
fn compaction_handoff_profile_is_bounded_and_copies_only_the_cache_namespace() {
    let anthropic = backend(anthropic_endpoint("https://example.com"));
    let profile = anthropic.compaction_handoff_profile(128);
    assert!(profile.force_tool_choice_none);
    assert_eq!(profile.provider, "anthropic");
    assert_eq!(profile.max_tokens, Some(128));
    let mut main = backend(endpoint("https://example.com/v1"));
    main.prompt_cache_key = Some("namespace-hash".into());
    let mut side = backend(endpoint("https://example.com/v1")).with_session_id("sess-1");
    side.copy_cache_namespace_from(&main);
    assert_eq!(side.prompt_cache_key(), Some("namespace-hash"));
    assert_eq!(side.session_id(), Some("sess-1"));
}

#[test]
fn documented_native_compaction_needs_a_first_party_route_and_a_documented_model() {
    use crate::config::compaction::NativeCompactionCapability::{Anthropic, ResponsesV1};
    let route = |base_url: &str, model: &str| {
        backend(ProviderKind::AnthropicEndpoint {
            base_url: base_url.into(),
            model: model.into(),
            api_key: Some("anth-secret".into()),
        })
    };
    let first_party = route("https://api.anthropic.com/v1", "claude-opus-5-5");
    assert_eq!(first_party.documented_native_compaction(), Some(Anthropic));
    assert_eq!(
        first_party.native_compaction_capability(None, false),
        Some(Anthropic)
    );
    // A declared native_models map is authoritative, matched or not.
    assert_eq!(first_party.native_compaction_capability(None, true), None);
    assert_eq!(
        first_party.native_compaction_capability(Some(ResponsesV1), false),
        Some(ResponsesV1)
    );
    for (base_url, model) in [
        ("https://api.anthropic.com/v1", "claude-opus-4-5"),
        ("https://proxy.example.com/v1", "claude-opus-5-5"),
    ] {
        assert_eq!(route(base_url, model).documented_native_compaction(), None);
    }
    let mut openai_responses = backend(ProviderKind::Endpoint {
        base_url: "https://api.openai.com/v1".into(),
        model: "gpt-5.4".into(),
        api_key: Some("sk-test".into()),
    });
    assert_eq!(openai_responses.documented_native_compaction(), None);
    openai_responses.protocol = Some(llm::model_config::ApiProtocol::Responses);
    assert_eq!(
        openai_responses.documented_native_compaction(),
        Some(ResponsesV1)
    );
    let mut openai_proxy = backend(ProviderKind::Endpoint {
        base_url: "https://proxy.example.com/v1".into(),
        model: "gpt-5.4".into(),
        api_key: Some("sk-test".into()),
    });
    openai_proxy.protocol = Some(llm::model_config::ApiProtocol::Responses);
    assert_eq!(openai_proxy.documented_native_compaction(), None);
    let chatgpt = backend(ProviderKind::ChatGpt {
        user_dir: std::path::PathBuf::from("/tmp/dial-test"),
        model: "gpt-5.4".into(),
    });
    assert_eq!(
        chatgpt.documented_native_compaction(),
        Some(crate::config::compaction::NativeCompactionCapability::ResponsesV2)
    );
}

#[test]
fn explicit_protocol_overrides_endpoint_kind_for_native_state() {
    use crate::config::compaction::NativeCompactionCapability::{Anthropic, ResponsesV1};
    use llm::model_config::ApiProtocol as Protocol;
    for (kind, protocol, supported, rejected) in [
        (
            anthropic_endpoint("https://api.openai.com/v1"),
            Protocol::Responses,
            ResponsesV1,
            Anthropic,
        ),
        (
            endpoint("https://api.anthropic.com/v1"),
            Protocol::Anthropic,
            Anthropic,
            ResponsesV1,
        ),
    ] {
        let route = backend(kind).with_protocol(Some(protocol));
        assert!(route.supports_native_compaction(Some(supported), false));
        assert!(!route.supports_native_compaction(Some(rejected), false));
    }
}
