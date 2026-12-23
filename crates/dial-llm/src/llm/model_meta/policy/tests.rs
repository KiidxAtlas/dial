use super::*;

#[test]
fn local_fallback_scales_with_the_planned_window() {
    for (window, output) in [
        (4096, 1024),
        (8192, 2048),
        (16_384, 4096),
        (32_768, 8192),
        (65_536, 16_384),
        (131_072, 32_768),
        (262_144, 32_768),
    ] {
        assert_eq!(local_output_fallback(window), output, "window={window}");
    }
}

#[test]
fn route_only_changes_unstated_output_budgets() {
    use crate::llm::provider::{Backend, ProviderKind};
    let endpoint = |url: &str| ProviderKind::Endpoint {
        base_url: url.into(),
        model: "no-such-model".into(),
        api_key: None,
    };
    for (kind, expected) in [
        (
            ProviderKind::Local {
                model_dir: "no-such-model".into(),
            },
            16_384,
        ),
        (endpoint("http://127.0.0.1:9/v1"), 16_384),
        (endpoint("https://api.example.com/v1"), 8192),
    ] {
        let mut profile = ModelProfile::minimal("endpoint", "no-such-model");
        profile.context_window = Some(65_536);
        let backend = Backend::new(kind, Default::default(), 5).with_profile(profile);
        assert_eq!(backend.output_budget(0), expected);
        assert_eq!(backend.stated_output_limit(), None);
        assert_eq!(backend.output_budget(4321), 4321);
        let advertised = backend.with_metadata(ModelMetadata {
            max_output_tokens: Some(2048),
            ..Default::default()
        });
        assert_eq!(advertised.output_budget(0), 2048);
    }
}

#[test]
fn only_a_stated_output_maximum_is_reported_as_stated() {
    let unknown = ResolvedModel::resolve(
        "endpoint",
        "no-such-model",
        None,
        &ModelMetadata::default(),
        64_000,
    );
    assert_eq!(unknown.stated_max_output_tokens, None);
    assert_eq!(unknown.max_output_tokens, 8000, "context-derived fallback");

    let live = ModelMetadata {
        max_output_tokens: Some(128_000),
        ..Default::default()
    };
    let advertised = ResolvedModel::resolve("endpoint", "no-such-model", None, &live, 400_000);
    assert_eq!(advertised.stated_max_output_tokens, Some(128_000));
    assert_eq!(advertised.max_output_tokens, 128_000);

    let profile = ModelProfile {
        max_tokens: Some(16_000),
        ..Default::default()
    };
    let operator =
        ResolvedModel::resolve("endpoint", "no-such-model", Some(&profile), &live, 400_000);
    assert_eq!(
        operator.stated_max_output_tokens,
        Some(16_000),
        "profile wins"
    );
}

#[test]
fn chat_thinking_format_and_wire_rules_resolve_from_provider_policy() {
    // (provider, model, format): exact-model entries win over the provider format.
    for (provider, model, format) in [
        (
            "openrouter",
            "anthropic/claude-x",
            ThinkingFormat::Openrouter,
        ),
        ("zhipu-coding-plan", "glm-4.7", ThinkingFormat::Zai),
        ("zhipu-coding-plan", "glm-5.2", ThinkingFormat::ZaiEffort),
        ("moonshot", "kimi-k2.6", ThinkingFormat::ZaiEffort),
        ("moonshot", "kimi-k3", ThinkingFormat::Openai),
        (
            "alibaba-token-plan",
            "qwen3.8-max",
            ThinkingFormat::QwenEffort,
        ),
        ("nvidia", "meta/llama-x", ThinkingFormat::Openai),
        ("no-such-provider", "m", ThinkingFormat::Openai),
    ] {
        assert_eq!(
            thinking_format(provider, model),
            format,
            "{provider}/{model}"
        );
    }

    let defaults = ChatWire::default();
    assert!(defaults.stream_usage && defaults.replay_reasoning_content);
    assert!(!defaults.nine_char_tool_ids);
    let usage_without_stream_options = ChatWire {
        stream_usage: false,
        ..defaults
    };
    let mistral = ChatWire {
        replay_reasoning_content: false,
        nine_char_tool_ids: true,
        ..defaults
    };
    // (profiled provider, url, rules): an unprofiled request follows the host's built-in row.
    for (provider, url, rules) in [
        (
            Some("cerebras"),
            "http://127.0.0.1:9/v1",
            usage_without_stream_options,
        ),
        (
            None,
            "https://api.cerebras.ai/v1/chat/completions",
            usage_without_stream_options,
        ),
        // Featherless documents usage on the final streamed chunk and no `stream_options`.
        (
            Some("featherless"),
            "https://api.featherless.ai/v1",
            usage_without_stream_options,
        ),
        (
            None,
            "https://api.featherless.ai/v1/chat/completions",
            usage_without_stream_options,
        ),
        (None, "https://api.mistral.ai/v1/chat/completions", mistral),
        (Some("mistral"), "https://gateway.example/v1", mistral),
        (None, "https://api.openai.com/v1/chat/completions", defaults),
        (None, "https://unknown.example/v1", defaults),
    ] {
        assert_eq!(
            ChatWire::for_route(provider, url),
            rules,
            "{provider:?} {url}"
        );
    }
}

#[test]
fn wire_model_ids_rewrite_only_bare_catalog_ids() {
    // (mode, catalog id, wire id)
    for (mode, model, wire) in [
        (WireModelId::Raw, "kimi-k2.6", "kimi-k2.6"),
        (
            WireModelId::Fireworks,
            "kimi-k2.6",
            "accounts/fireworks/models/kimi-k2p6",
        ),
        (
            WireModelId::Fireworks,
            "qwen3.8-2.4t-a95b",
            "accounts/fireworks/models/qwen3p8-2p4t-a95b",
        ),
        (
            WireModelId::Fireworks,
            "deepseek-v4-flash",
            "accounts/fireworks/models/deepseek-v4-flash",
        ),
        (
            WireModelId::Fireworks,
            "kimi-k3-fast",
            "accounts/fireworks/routers/kimi-k3-fast",
        ),
        (
            WireModelId::Fireworks,
            "accounts/fireworks/models/kimi-k2p6",
            "accounts/fireworks/models/kimi-k2p6",
        ),
        (
            WireModelId::Fireworks,
            "accounts/me/deployments/abc",
            "accounts/me/deployments/abc",
        ),
        (WireModelId::ClinePass, "kimi-k3", "cline-pass/kimi-k3"),
        (
            WireModelId::ClinePass,
            "cline-pass/kimi-k3",
            "cline-pass/kimi-k3",
        ),
        (
            WireModelId::ClinePass,
            "nvidia/nemotron-3.5-lightning-free",
            "nvidia/nemotron-3.5-lightning-free",
        ),
        (WireModelId::ClinePass, "", ""),
    ] {
        assert_eq!(mode.apply(model), wire, "{mode:?} {model}");
    }

    let defaults = ChatWire::default();
    let fireworks = ChatWire {
        wire_model_id: WireModelId::Fireworks,
        ..defaults
    };
    // (profiled provider, url, rules): Fire Pass shares the Fireworks host and its router ids.
    for (provider, url, rules) in [
        (Some("fireworks"), "https://gateway.example/v1", fireworks),
        (
            None,
            "https://api.fireworks.ai/inference/v1/chat/completions",
            fireworks,
        ),
        (
            Some("firepass"),
            "https://api.fireworks.ai/inference/v1/chat/completions",
            fireworks,
        ),
        (
            Some("cline-pass"),
            "https://api.cline.bot/api/v1",
            ChatWire {
                wire_model_id: WireModelId::ClinePass,
                ..defaults
            },
        ),
        (
            None,
            "https://zenmux.ai/api/v1/chat/completions",
            ChatWire {
                output_limit: OutputLimit::MaxCompletionTokens,
                ..defaults
            },
        ),
        (Some("factory-droid"), "https://api.factory.ai", defaults),
        (None, "https://api.groq.com/openai/v1", defaults),
    ] {
        assert_eq!(
            ChatWire::for_route(provider, url),
            rules,
            "{provider:?} {url}"
        );
    }
}
