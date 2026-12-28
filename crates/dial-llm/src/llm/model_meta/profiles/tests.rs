use super::*;

#[test]
fn tool_dialect_requires_a_private_chat_route_and_compatible_profile() {
    use crate::llm::{Chat, profiled_chat_body, tool_dialect::ToolDialect};
    let mut p = ModelProfile::minimal("llama-cpp", "model");
    assert!(!toml::to_string(&p).unwrap().contains("tool_dialect"));
    p.tool_dialect = Some(ToolDialect::Qwen3Coder);
    let saved = toml::to_string(&p).unwrap();
    assert!(saved.contains("tool_dialect = \"qwen3-coder\""));
    assert_eq!(
        toml::from_str::<ModelProfile>(&saved).unwrap().tool_dialect,
        p.tool_dialect
    );
    let req = Chat {
        messages: vec![],
        tools: vec![],
        temperature: 0.0,
        seed: None,
        max_tokens: 64,
    };
    assert!(
        profiled_chat_body("https://example.com/v1", "model", &req, 5, false, Some(&p))
            .unwrap_err()
            .to_string()
            .contains("private")
    );
    p.capabilities.strict_tools = true;
    assert!(p.validate().is_err());
    p.capabilities.strict_tools = false;
    // Only the built-in local Chat Completions ids qualify: a profile carries no URL, so a custom
    // provider id cannot be shown to be private here.
    for provider in ["openai", "apple", "ollama", "lan-vllm"] {
        p.provider = provider.into();
        let error = p.validate().unwrap_err().to_string();
        assert!(error.contains(provider), "{error}");
    }
    for provider in [
        "mlx",
        "lm-studio",
        "mlx-serve",
        "llama-cpp",
        "docker-model-runner",
        "osaurus",
        "koboldcpp",
        "xinference",
        "muse-inference",
    ] {
        p.provider = provider.into();
        p.validate()
            .unwrap_or_else(|error| panic!("{provider}: {error:#}"));
    }
}
#[test]
fn structured_output_defaults_by_provider_and_explicit_none_disables() {
    let caps = ModelCapabilities::default();
    assert_eq!(
        structured_output_for("lm-studio", "m", &caps),
        StructuredOutput::JsonSchema
    );
    assert_eq!(
        structured_output_for("ollama", "m", &caps),
        StructuredOutput::OllamaFormat
    );
    assert_eq!(
        structured_output_for("mlx", "m", &caps),
        StructuredOutput::Disabled
    );
    let off = ModelCapabilities {
        structured_output: Some(StructuredOutput::Disabled),
        ..Default::default()
    };
    assert_eq!(
        structured_output_for("lm-studio", "m", &off),
        StructuredOutput::Disabled
    );
}

#[test]
fn detected_llama_server_defaults_to_json_schema_unless_the_profile_declares_otherwise() {
    let mut profile = ModelProfile::minimal("openai", "qwen");
    assert_eq!(profile.structured_output(), StructuredOutput::Disabled);
    profile.endpoint_structured_output = Some(StructuredOutput::JsonSchema);
    assert_eq!(profile.structured_output(), StructuredOutput::JsonSchema);
    profile.capabilities.structured_output = Some(StructuredOutput::Disabled);
    assert_eq!(profile.structured_output(), StructuredOutput::Disabled);

    profile.capabilities.structured_output = None;
    profile.tool_repair = true;
    let mut body = serde_json::json!({"model": "qwen", "messages": [], "tools": [
        {"type": "function", "function": {"name": "read_file", "parameters": {
            "type": "object", "properties": {"path": {"type": "string"}}}}}
    ]});
    profile.apply_openai(&mut body);
    assert_eq!(body["response_format"]["type"], "json_schema");
    assert!(body.get("tools").is_none());
}

#[test]
fn local_gguf_models_get_json_schema_repair_and_llama_cpp_sampling_names() {
    let root = tempfile::tempdir().unwrap();
    let gguf = root.path().join("model.gguf");
    std::fs::write(&gguf, b"GGUF\x03\0\0\0").unwrap();
    let model = gguf.to_string_lossy().into_owned();
    let caps = ModelCapabilities::default();
    assert_eq!(
        structured_output_for("mlx", &model, &caps),
        StructuredOutput::JsonSchema
    );
    let mut profile = ModelProfile::minimal("mlx", &model);
    profile.local_sampling = Some(crate::llm::local_sampling::LocalSampling {
        repetition_penalty: Some(1.1),
        repetition_context_size: Some(64),
        presence_context_size: Some(32),
        top_k: Some(20),
        ..Default::default()
    });
    let mut body = serde_json::json!({"messages": []});
    profile.apply_openai(&mut body);
    assert_eq!(body["repeat_penalty"], 1.1);
    assert_eq!(body["repeat_last_n"], 64);
    assert_eq!(body["top_k"], 20);
    assert!(body.get("repetition_penalty").is_none());
    assert!(body.get("presence_context_size").is_none());
}

#[test]
fn repair_flag_adds_response_format_only_for_the_retry() {
    let base = serde_json::json!({
        "model": "m",
        "messages": [],
        "tools": [{"type": "function", "function": {"name": "read", "parameters": {
            "type": "object", "properties": {"path": {"type": "string"}}}}}],
        "tool_choice": "auto",
        "parallel_tool_calls": true
    });
    let mut body = base.clone();
    ModelProfile::minimal("lm-studio", "m").apply_openai(&mut body);
    assert!(body.get("response_format").is_none());
    assert!(body.get("tools").is_some());

    let mut repair = ModelProfile::minimal("lm-studio", "m");
    repair.tool_repair = true;
    let mut body = base;
    repair.apply_openai(&mut body);
    assert_eq!(body["response_format"]["type"], "json_schema");
    assert!(body.get("tools").is_none());
    assert!(body.get("tool_choice").is_none());
    assert!(body.get("parallel_tool_calls").is_none());
}

#[test]
fn legacy_cache_booleans_and_retention_round_trip_without_affecting_other_providers() {
    for value in [true, false] {
        let text = format!(
            "provider = 'anthropic'\nmodel = 'exact'\nprompt_cache = {value}\n[capabilities]\nprompt_cache = true\n"
        );
        let profile: ModelProfile = toml::from_str(&text).unwrap();
        profile.validate().unwrap();
        assert_eq!(profile.prompt_cache, Some(value));
        let restored: ModelProfile = toml::from_str(&toml::to_string(&profile).unwrap()).unwrap();
        assert_eq!(restored.prompt_cache, Some(value));
    }
    let profile: ModelProfile =
        toml::from_str("provider = 'anthropic'\nmodel = 'exact'\ncache_retention = 'long'\n")
            .unwrap();
    assert_eq!(profile.prompt_cache, None);
    assert_eq!(profile.cache_retention, CacheRetention::Long);
    let restored: ModelProfile = toml::from_str(&toml::to_string(&profile).unwrap()).unwrap();
    assert_eq!(restored.prompt_cache, None);
    assert_eq!(restored.cache_retention, CacheRetention::Long);
    let req = super::super::Chat {
        messages: vec![],
        tools: vec![],
        temperature: 0.0,
        max_tokens: 8192,
        seed: None,
    };
    profile.validate_request(&req, true).unwrap();
    assert!(profile.validate_request(&req, false).is_err());
    assert!(toml::from_str::<ModelProfile>("cache_retention = 'forever'").is_err());
}
#[test]
fn unknown_capabilities_do_not_enable_controls() {
    let p = ModelProfile {
        provider: "custom".into(),
        model: "o3-not-a-known-model".into(),
        temperature: Some(0.2),
        ..Default::default()
    };
    assert!(p.validate().is_err());
}
#[test]
fn explicit_reasoning_profile_omits_unsupported_sampling() {
    let p = ModelProfile {
        provider: "openai".into(),
        model: "explicit".into(),
        capabilities: ModelCapabilities {
            reasoning: ReasoningApi::OpenaiEffort,
            reasoning_efforts: vec![ReasoningEffort::High],
            output_limit: OutputLimit::MaxCompletionTokens,
            ..Default::default()
        },
        reasoning_effort: Some(ReasoningEffort::High),
        ..Default::default()
    };
    p.validate().unwrap();
    let mut body = serde_json::json!({"temperature":0.2,"max_tokens":8192,"seed":1});
    p.apply_openai(&mut body);
    assert_eq!(
        body,
        serde_json::json!({"max_completion_tokens":8192,"reasoning_effort":"high"})
    );
}
#[test]
fn named_profiles_are_explicit_and_migrate_with_model_selection() {
    use crate::config::types::{Config, EditMode};
    let mut config = Config {
        provider: Some("custom".into()),
        model: "exact".into(),
        ..Default::default()
    };
    let fast = ModelProfile {
        provider: "custom".into(),
        model: "exact".into(),
        max_tokens: Some(16000),
        edit_mode: Some(EditMode::Hashline),
        tools: Some(vec!["read".into()]),
        ..Default::default()
    };
    config.model_profiles.insert("fast".into(), fast.clone());
    config.model_profiles.insert(
        "deep".into(),
        ModelProfile {
            max_tokens: Some(32000),
            ..fast
        },
    );
    assert!(
        config.active_model_profile().is_none(),
        "ambiguous profiles never select by map order"
    );
    config.model_profile = Some("fast".into());
    let harness = config.effective_harness(&config.harness).unwrap();
    assert_eq!(harness.max_tokens, 16000);
    assert_eq!(harness.edit_mode, Some(EditMode::Hashline));
    assert_eq!(harness.tools, vec!["read"]);
    let switched = config.with_selection(&super::super::model_config::ModelSelection {
        provider: "custom".into(),
        model: "different".into(),
        ..Default::default()
    });
    assert!(switched.model_profile.is_none());
}
#[test]
fn thinking_toggle_preserves_budget_but_rejects_unsupported_effort() {
    let mut profile = ModelProfile {
        provider: "anthropic".into(),
        model: "exact".into(),
        capabilities: ModelCapabilities {
            reasoning: ReasoningApi::AnthropicBudget,
            ..Default::default()
        },
        thinking: Some(false),
        thinking_budget: Some(1024),
        max_tokens: Some(4096),
        ..Default::default()
    };
    profile.validate().unwrap();
    profile.thinking = Some(true);
    profile.validate().unwrap();
    profile.reasoning_effort = Some(ReasoningEffort::High);
    assert!(profile.validate().is_err());
    profile.capabilities.reasoning_efforts = vec![ReasoningEffort::High];
    profile.validate().unwrap();
}
#[test]
fn unsupported_tools_can_be_removed_without_claiming_model_capabilities() {
    let mut config = crate::config::types::Config {
        provider: Some("p".into()),
        model: "m".into(),
        ..Default::default()
    };
    config.model_profiles.insert(
        "plain".into(),
        ModelProfile {
            provider: "p".into(),
            model: "m".into(),
            capabilities: ModelCapabilities {
                tools: Some(false),
                ..Default::default()
            },
            ..Default::default()
        },
    );
    assert!(
        config
            .effective_harness(&config.harness)
            .unwrap()
            .tools
            .is_empty()
    );
}

#[test]
fn non_default_tier_without_declared_profile_reaches_the_request_body() {
    use crate::config::types::Config;
    use crate::llm::{Chat, Control, Endpoint, chat_at_controlled, fake};
    use serde_json::json;

    let server = fake::serve(vec![fake::json(
        200,
        &json!({"choices": [{"index": 0, "finish_reason": "stop",
            "message": {"role": "assistant", "content": "ok"}}]}),
    )]);
    let config = Config {
        provider: Some("openai".into()),
        model: "gpt-test".into(),
        service_tier: "priority".into(),
        ..Config::default()
    };
    let selection = config.selection();
    let profile =
        request_tiers_for(None, &selection, config.effective_service_tier(), false).unwrap();
    assert!(
        profile.is_some(),
        "a non-default tier needs a request profile"
    );
    let req = Chat {
        messages: vec![json!({"role": "user", "content": "hi"})],
        tools: Vec::new(),
        temperature: 0.2,
        max_tokens: 64,
        seed: None,
    };
    chat_at_controlled(
        Endpoint {
            url: &server.url,
            auth: None,
            model: "gpt-test",
            headers: &[],
        },
        &req,
        5,
        Control {
            interrupt: None,
            profile: profile.as_ref(),
            framing: None,
            on_event: &mut |_| true,
        },
    )
    .unwrap();
    let requests = server.requests();
    let body = fake::body(&requests[0]);
    assert_eq!(body["service_tier"], "priority");
    assert_eq!(body["temperature"], 0.2);
}

#[test]
fn local_hints_fill_gaps_never_override_profile_values_and_stay_off_hosted_routes() {
    use crate::llm::local_hints::{LocalHints, LocalServer};
    use serde_json::json;
    let hints = LocalHints {
        thinking: Some(true),
        keep_alive_secs: Some(60),
        cache_slot: Some(2),
        prompt_progress: true,
        presence_penalty: Some(0.9),
        repetition_penalty: Some(1.3),
        ..Default::default()
    };
    // The profile's own presence penalty wins; the hint fills the missing LM Studio names only.
    let mut lm = ModelProfile::minimal("lm-studio", "m");
    lm.local_sampling = Some(crate::llm::local_sampling::LocalSampling {
        presence_penalty: Some(0.2),
        ..Default::default()
    });
    lm.local_hints = hints.clone();
    lm.local_server = Some(LocalServer::LmStudio);
    lm.validate().unwrap();
    let mut body = json!({"model":"m","max_tokens":8});
    lm.apply_openai(&mut body);
    assert_eq!(body["presence_penalty"], 0.2);
    assert_eq!(body["repeat_penalty"], 1.3);
    assert_eq!(body["ttl"], 60);
    assert!(body.get("cache_prompt").is_none());

    // An explicit `thinking` owns the thinking switch, so the hint's enable_thinking is dropped.
    let mut llama = ModelProfile::minimal("llama-cpp", "m");
    llama.thinking = Some(false);
    llama.local_hints = hints.clone();
    llama.local_server = Some(LocalServer::LlamaCpp);
    // An explicit `thinking` on a profile without native reasoning is rejected by validate()
    // (existing rule), so the hint-precedence case applies the profile directly.
    let mut body = json!({"model":"m","max_tokens":8});
    llama.apply_openai(&mut body);
    assert_eq!(body["reasoning_effort"], "none");
    assert!(body.get("chat_template_kwargs").is_none());
    assert_eq!(body["id_slot"], 2);
    assert_eq!(body["return_progress"], true);

    // Hosted: a profile without a local server never receives hint fields.
    let mut hosted = ModelProfile::minimal("openai", "gpt-x");
    hosted.local_hints = hints;
    let mut body = json!({"model":"gpt-x","max_tokens":8});
    hosted.apply_openai(&mut body);
    for key in [
        "cache_prompt",
        "id_slot",
        "return_progress",
        "ttl",
        "chat_template_kwargs",
        "presence_penalty",
        "repeat_penalty",
        "repetition_penalty",
        "think",
        "keep_alive",
    ] {
        assert!(body.get(key).is_none(), "{key} reached a hosted route");
    }
}

#[test]
fn effort_wire_map_replaces_only_the_mapped_effort_on_chat_body() {
    let profile = ModelProfile {
        provider: "inception".into(),
        model: "mercury-2".into(),
        capabilities: ModelCapabilities {
            reasoning_efforts: vec![ReasoningEffort::Minimal, ReasoningEffort::Low],
            reasoning_effort_wire: BTreeMap::from([(
                ReasoningEffort::Minimal,
                "instant".to_string(),
            )]),
            ..Default::default()
        },
        reasoning_effort: Some(ReasoningEffort::Minimal),
        ..Default::default()
    };
    let mut body = serde_json::json!({"model": "mercury-2"});
    profile.apply_openai(&mut body);
    assert_eq!(body["reasoning_effort"], "instant");

    let mut low = profile.clone();
    low.reasoning_effort = Some(ReasoningEffort::Low);
    let mut body = serde_json::json!({"model": "mercury-2"});
    low.apply_openai(&mut body);
    assert_eq!(body["reasoning_effort"], "low");
}

#[test]
fn forced_tool_choice_none_keeps_tool_wire_and_overrides_parallel_setting() {
    let tools = serde_json::json!([{"type":"function","function":{"name":"read","parameters":{"type":"object"}}}]);
    let body_for = |profile: &ModelProfile, tools: &serde_json::Value| {
        let mut body = serde_json::json!({"model":"gpt-x","messages":[{"role":"user","content":"hi"}],"tools":tools});
        profile.apply_openai(&mut body);
        body
    };
    let mut normal = ModelProfile::minimal("openai", "gpt-x");
    normal.capabilities.parallel_tool_calls = Some(true);
    let plain = body_for(&normal, &tools);
    assert_eq!(plain["parallel_tool_calls"], serde_json::json!(true));
    assert!(plain.get("tool_choice").is_none());
    let mut forced = normal.clone();
    forced.force_tool_choice_none = true;
    let handoff = body_for(&forced, &tools);
    assert_eq!(handoff["tool_choice"], "none");
    assert!(handoff.get("parallel_tool_calls").is_none());
    assert_eq!(handoff["tools"], plain["tools"]);
    assert_eq!(handoff["messages"], plain["messages"]);
    // No tools to govern: the flag adds no tool_choice field.
    let none = body_for(&forced, &serde_json::json!([]));
    assert!(none.get("tool_choice").is_none());
}

#[test]
fn runtime_only_switches_are_never_serialized_or_accepted_from_config() {
    let profile = ModelProfile {
        force_tool_choice_none: true,
        inherit_output_limit: true,
        ..ModelProfile::minimal("openai", "gpt-x")
    };
    let value = serde_json::to_value(&profile).unwrap();
    for field in ["force_tool_choice_none", "inherit_output_limit"] {
        assert!(value.get(field).is_none(), "{field} was serialized");
        let mut stored = serde_json::json!({"provider": "openai", "model": "gpt-x"});
        assert!(serde_json::from_value::<ModelProfile>(stored.clone()).is_ok());
        stored[field] = true.into();
        assert!(
            serde_json::from_value::<ModelProfile>(stored).is_err(),
            "{field} was accepted"
        );
    }
}

#[test]
fn host_inherited_output_limit_is_removed_from_openai_bodies_under_both_names() {
    let mut profile = ModelProfile::minimal("openai", "gpt-x");
    profile.inherit_output_limit = true;
    let mut body = serde_json::json!({"max_tokens": 64, "messages": []});
    profile.apply_openai(&mut body);
    assert!(body.get("max_tokens").is_none() && body.get("max_completion_tokens").is_none());
    profile.capabilities.output_limit = OutputLimit::MaxCompletionTokens;
    let mut body = serde_json::json!({"max_tokens": 64});
    profile.apply_openai(&mut body);
    assert!(body.get("max_tokens").is_none() && body.get("max_completion_tokens").is_none());
    // An explicit profile allowance and an unflagged profile keep the request's value.
    profile.max_tokens = Some(256);
    let mut body = serde_json::json!({"max_tokens": 64});
    profile.apply_openai(&mut body);
    assert_eq!(
        body.get("max_completion_tokens"),
        Some(&serde_json::json!(64))
    );
    let plain = ModelProfile::minimal("openai", "gpt-x");
    let mut body = serde_json::json!({"max_tokens": 64});
    plain.apply_openai(&mut body);
    assert_eq!(body["max_tokens"], 64);
}

#[test]
fn mlx_vlm_template_thinking_reaches_the_wire_without_changing_persisted_profiles() {
    use crate::llm::local_hints::{LocalHints, LocalServer};
    use serde_json::json;

    for (config, vision) in [(json!({"vision_config": {}}), true), (json!({}), false)] {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("config.json"), config.to_string()).unwrap();
        let model = root.path().to_str().unwrap();
        for thinking in [Some(true), Some(false), None] {
            let mut kwargs = serde_json::Map::from_iter([("other".into(), json!(1))]);
            if let Some(thinking) = thinking {
                kwargs.insert("enable_thinking".into(), json!(thinking));
            }
            let mut profile = ModelProfile::minimal("mlx", model);
            profile.local_sampling = Some(crate::llm::local_sampling::LocalSampling {
                chat_template_kwargs: Some(kwargs.clone()),
                ..Default::default()
            });
            profile.validate().unwrap();
            let persisted = serde_json::to_value(&profile).unwrap();
            assert_eq!(
                persisted["local_sampling"]["chat_template_kwargs"],
                json!(kwargs)
            );
            let mut restored: ModelProfile =
                toml::from_str(&toml::to_string(&profile).unwrap()).unwrap();
            assert_eq!(serde_json::to_value(&restored).unwrap(), persisted);
            restored.local_server = Some(LocalServer::detect("mlx", model, None, None, &[]));
            // A template option is explicit and must beat a contradictory request hint.
            restored.local_hints = LocalHints {
                thinking: thinking.map(|value| !value),
                ..Default::default()
            };
            let mut body = json!({"messages": []});
            restored.apply_openai(&mut body);
            let mut expected_kwargs = kwargs;
            if vision {
                expected_kwargs.remove("enable_thinking");
            }
            assert_eq!(body["chat_template_kwargs"], json!(expected_kwargs));
            assert_eq!(
                body.get("enable_thinking"),
                thinking.filter(|_| vision).map(|v| json!(v)).as_ref()
            );
            assert_eq!(serde_json::to_value(&restored).unwrap(), persisted);
        }
    }
}

#[test]
fn mlx_vlm_explicit_reasoning_and_native_body_controls_beat_template_options_and_hints() {
    use crate::llm::local_hints::{LocalHints, LocalServer};
    use serde_json::json;

    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("config.json"), r#"{"vision_config":{}}"#).unwrap();
    let model = root.path().to_str().unwrap();
    for (thinking, effort, template, native, expected_effort) in [
        (None, None, true, Some(false), None),
        (None, Some(ReasoningEffort::None), true, None, Some("none")),
        (None, Some(ReasoningEffort::High), false, None, Some("high")),
        (Some(false), None, true, None, Some("none")),
        (
            Some(true),
            Some(ReasoningEffort::High),
            false,
            None,
            Some("high"),
        ),
    ] {
        let mut profile = ModelProfile::minimal("mlx", model);
        profile.capabilities.reasoning = ReasoningApi::OpenaiEffort;
        profile.capabilities.reasoning_efforts = vec![ReasoningEffort::None, ReasoningEffort::High];
        profile.thinking = thinking;
        profile.reasoning_effort = effort;
        profile.local_sampling = Some(crate::llm::local_sampling::LocalSampling {
            chat_template_kwargs: Some(serde_json::Map::from_iter([
                ("enable_thinking".into(), json!(template)),
                ("other".into(), json!(1)),
            ])),
            ..Default::default()
        });
        profile.local_hints = LocalHints {
            thinking: Some(!template),
            ..Default::default()
        };
        profile.local_server = Some(LocalServer::detect("mlx", model, None, None, &[]));
        profile.validate().unwrap();
        let mut body = json!({"messages": []});
        if let Some(native) = native {
            body["enable_thinking"] = json!(native);
        }
        profile.apply_openai(&mut body);
        assert_eq!(
            body.get("enable_thinking"),
            native.map(|v| json!(v)).as_ref()
        );
        assert_eq!(
            body.get("reasoning_effort"),
            expected_effort.map(|v| json!(v)).as_ref()
        );
        assert_eq!(body["chat_template_kwargs"], json!({"other": 1}));
    }
}

#[test]
fn every_chat_thinking_format_encodes_its_documented_on_and_off_fields() {
    use serde_json::{Value, json};
    // Exhaustive, so a new format cannot ship without its wire shape here.
    fn expected(format: ThinkingFormat) -> (Value, Value) {
        match format {
            ThinkingFormat::Openai => (
                json!({"reasoning_effort": "high"}),
                json!({"reasoning_effort": "none"}),
            ),
            ThinkingFormat::Openrouter => (
                json!({"reasoning": {"effort": "high"}}),
                json!({"reasoning": {"enabled": false}}),
            ),
            ThinkingFormat::Zai => (
                json!({"thinking": {"type": "enabled"}}),
                json!({"thinking": {"type": "disabled"}}),
            ),
            ThinkingFormat::ZaiEffort => (
                json!({"thinking": {"type": "enabled"}, "reasoning_effort": "high"}),
                json!({"thinking": {"type": "disabled"}}),
            ),
            ThinkingFormat::Qwen => (
                json!({"enable_thinking": true}),
                json!({"enable_thinking": false}),
            ),
            ThinkingFormat::QwenEffort => (
                json!({"enable_thinking": true, "reasoning_effort": "high"}),
                json!({"enable_thinking": false}),
            ),
            ThinkingFormat::QwenChatTemplate => (
                json!({"chat_template_kwargs": {"enable_thinking": true}}),
                json!({"chat_template_kwargs": {"enable_thinking": false}}),
            ),
            ThinkingFormat::Venice => (
                json!({"reasoning_effort": "high"}),
                json!({"venice_parameters": {"disable_thinking": true}}),
            ),
            ThinkingFormat::Cline => (
                json!({"reasoning_effort": "high"}),
                json!({"reasoning": {"enabled": false}}),
            ),
        }
    }
    for format in [
        ThinkingFormat::Openai,
        ThinkingFormat::Openrouter,
        ThinkingFormat::Zai,
        ThinkingFormat::ZaiEffort,
        ThinkingFormat::Qwen,
        ThinkingFormat::QwenEffort,
        ThinkingFormat::QwenChatTemplate,
        ThinkingFormat::Venice,
        ThinkingFormat::Cline,
    ] {
        let (on, off) = expected(format);
        for (effort, wire, want) in [
            (ReasoningEffort::High, "high", on),
            (ReasoningEffort::None, "none", off),
        ] {
            let mut body = serde_json::Map::new();
            format.encode(&mut body, effort, wire);
            assert_eq!(Value::Object(body), want, "{format:?} {effort:?}");
        }
        assert_eq!(
            format.disables_natively(),
            format != ThinkingFormat::Openai,
            "{format:?}"
        );
    }
    // Nested extension objects keep the fields another control already wrote.
    for (format, key) in [
        (ThinkingFormat::QwenChatTemplate, "chat_template_kwargs"),
        (ThinkingFormat::Venice, "venice_parameters"),
    ] {
        let mut body = json!({ key: {"kept": 1} });
        format.encode(body.as_object_mut().unwrap(), ReasoningEffort::None, "none");
        assert_eq!(body[key]["kept"], 1, "{format:?}");
    }
}

#[test]
fn thinking_off_needs_a_none_effort_only_on_hosts_without_an_off_switch() {
    // (provider, model, validates without `none` in the efforts, expected wire)
    for (provider, model, valid, wire) in [
        ("openai", "m", false, None),
        (
            "openrouter",
            "m",
            true,
            Some(serde_json::json!({"reasoning": {"enabled": false}})),
        ),
        (
            "venice",
            "m",
            true,
            Some(serde_json::json!({"venice_parameters": {"disable_thinking": true}})),
        ),
        (
            "nvidia",
            "qwen/qwen3-235b-a22b",
            true,
            Some(serde_json::json!({"chat_template_kwargs": {"enable_thinking": false}})),
        ),
        // Only NVIDIA's recorded Qwen models use the template switch.
        ("nvidia", "meta/llama-x", false, None),
    ] {
        let profile = ModelProfile {
            provider: provider.into(),
            model: model.into(),
            capabilities: ModelCapabilities {
                reasoning: ReasoningApi::OpenaiEffort,
                reasoning_efforts: vec![ReasoningEffort::High],
                ..Default::default()
            },
            thinking: Some(false),
            ..Default::default()
        };
        assert_eq!(profile.validate().is_ok(), valid, "{provider}/{model}");
        if let Some(wire) = wire {
            let mut body = serde_json::json!({});
            profile.apply_openai(&mut body);
            assert_eq!(body, wire, "{provider}/{model}");
        }
    }
}

#[test]
fn protocol_capabilities_keep_unspecified_fields_unknown() {
    use dial_core::platform::capabilities::CapabilityState;

    let default_caps = ModelCapabilities::default().to_protocol_capabilities();
    assert_eq!(default_caps.supports_tools, CapabilityState::Unknown);
    assert_eq!(
        default_caps.supports_parallel_calls,
        CapabilityState::Unknown
    );
    assert_eq!(default_caps.supports_images, CapabilityState::Unknown);
    assert_eq!(
        default_caps.supports_reasoning_control,
        CapabilityState::Unknown
    );

    let explicit = ModelCapabilities {
        tools: Some(true),
        parallel_tool_calls: Some(false),
        vision: Some(true),
        reasoning: ReasoningApi::OpenaiEffort,
        reasoning_efforts: vec![ReasoningEffort::High],
        ..Default::default()
    }
    .to_protocol_capabilities();
    assert_eq!(explicit.supports_tools, CapabilityState::Available);
    assert_eq!(
        explicit.supports_parallel_calls,
        CapabilityState::Unsupported
    );
    assert_eq!(explicit.supports_images, CapabilityState::Available);
    assert_eq!(
        explicit.supports_reasoning_control,
        CapabilityState::Available
    );
}
