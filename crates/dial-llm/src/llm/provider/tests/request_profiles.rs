use super::*;

fn strict_request() -> Chat {
    let mut req = request();
    req.tools.push(
        json!({"type":"function","function":{"name":"weather","parameters":{
            "type":"object","properties":{"city":{"type":"string"}},"additionalProperties":false
        }}}),
    );
    req
}

#[test]
fn automatic_strict_tools_require_local_support_and_a_native_offer() {
    let req = strict_request();
    let mut local = backend(endpoint("http://localhost:8000/v1"));
    assert!(!local.auto_strict_tools(&req, None));
    local.metadata.strict_tools = Some(true);
    assert!(local.auto_strict_tools(&req, None));
    assert!(!local.auto_strict_tools(&request(), None));
    let mut profile = llm::profiles::ModelProfile::minimal("endpoint", "gpt-x");
    profile.tool_repair = true;
    assert!(!local.auto_strict_tools(&req, Some(&profile)));
    profile.tool_repair = false;
    local = local.with_profile(profile);
    assert!(!local.auto_strict_tools(&req, None));
    let mut hosted = backend(endpoint("https://example.org/v1"));
    hosted.metadata.strict_tools = Some(true);
    assert!(!hosted.auto_strict_tools(&req, None));
}

#[test]
fn local_strict_rejection_restores_authored_schema_for_retry_and_next_turn() {
    let server = fake::serve(vec![
        fake::json(422, &json!({"error":"unsupported function.strict"})),
        ok("done"),
        ok("again"),
    ]);
    let mut local = backend(endpoint(&server.url));
    local.metadata.strict_tools = Some(true);
    let req = strict_request();
    local.chat(None, &req, 5, None).unwrap();
    local.chat(None, &req, 5, None).unwrap();
    let requests = server.requests();
    assert_eq!(requests.len(), 3);
    let first = fake::body(&requests[0]);
    assert!(first.get("response_format").is_none());
    let function = &first["tools"][0]["function"];
    assert_eq!(function["strict"], true);
    assert_eq!(function["parameters"]["required"], json!(["city"]));
    for request in &requests[1..] {
        assert_eq!(fake::body(request)["tools"][0], req.tools[0]);
    }
}

#[test]
fn strict_tools_do_not_retry_unrelated_errors_or_downgrade_pins() {
    for (pinned, message) in [
        (false, "unsupported model in restricted mode"),
        (true, "unsupported function.strict"),
    ] {
        let server = fake::serve(vec![fake::json(400, &json!({"error":message}))]);
        let mut local = backend(endpoint(&server.url));
        local.metadata.strict_tools = Some(true);
        if pinned {
            let mut profile = llm::profiles::ModelProfile::minimal("endpoint", "gpt-x");
            profile.capabilities.strict_tools = true;
            local = local.with_profile(profile);
        }
        assert!(local.chat(None, &strict_request(), 5, None).is_err());
        assert!(!local.local_strict_rejected);
        assert_eq!(server.requests().len(), 1);
    }
}

#[test]
fn diagnostic_controls_match_native_wire_and_never_include_prompt_or_tools() {
    let model = "claude-sonnet-4-6";
    let mut profile = llm::profiles::ModelProfile::minimal("anthropic", model);
    profile.capabilities.reasoning = llm::profiles::ReasoningApi::AnthropicBudget;
    profile.capabilities.reasoning_efforts = vec![llm::profiles::ReasoningEffort::Low];
    profile.thinking = Some(false);
    profile.reasoning_effort = Some(llm::profiles::ReasoningEffort::Low);
    let req = request();
    let body = anthropic_request_body(model, &req, false, Some(&profile)).unwrap();
    let controls = anthropic_request_controls(model, &req, Some(&profile)).unwrap();
    assert_eq!(
        controls["thinking"],
        body.get("thinking")
            .cloned()
            .unwrap_or(serde_json::Value::Null)
    );
    assert_eq!(controls["output_config"], json!({"effort":"low"}));
    assert_eq!(controls["max_tokens"], body["max_tokens"]);
    assert!(controls.get("messages").is_none());
    assert!(controls.get("tools").is_none());
    assert!(controls.get("system").is_none());
}

#[test]
fn an_unlisted_claude_release_thinks_as_declared_and_records_what_it_sent() {
    let model = "claude-newfamily-9";
    assert!(llm::catalog::bundled_model("anthropic", model).is_none());
    let server = fake::serve(vec![fake::json(
        200,
        &json!({"content":[{"type":"text","text":"ok"}],"stop_reason":"end_turn","usage":{"input_tokens":2,"output_tokens":1}}),
    )]);
    let mut remote = backend(ProviderKind::AnthropicEndpoint {
        base_url: format!("{}/v1", server.url),
        model: model.into(),
        api_key: Some("anth-secret".into()),
    });
    remote.metadata.declared_reasoning =
        Some(serde_json::from_value(json!({"mode":"anthropic-adaptive","efforts":31})).unwrap());
    let req = request();
    let controls = remote.anthropic_request_controls(&req, None).unwrap();
    assert_eq!(remote.chat(None, &req, 5, None).unwrap().text, "ok");
    let body = fake::body(&server.requests()[0]);
    assert_eq!(body["thinking"], json!({"type":"adaptive"}));
    assert_eq!(controls["thinking"], body["thinking"]);
    assert_eq!(controls["max_tokens"], body["max_tokens"]);
    // Newer Claude models reject sampling controls, so neither place may claim one.
    assert!(body.get("temperature").is_none() && controls.get("temperature").is_none());
}

#[test]
fn hosted_fable_gateway_drops_even_pinned_sampling_on_a_bounded_call() {
    let server = fake::serve(vec![ok("done")]);
    let model = "anthropic/claude-fable-5.1";
    let mut profile = llm::profiles::ModelProfile::minimal("openrouter", model);
    profile.capabilities.top_p = true;
    profile.temperature = Some(0.7);
    profile.top_p = Some(0.9);
    let mut remote = backend(ProviderKind::Endpoint {
        base_url: server.url.clone(),
        model: model.to_owned(),
        api_key: None,
    })
    .with_profile(profile);
    remote.chat(None, &request(), 5, None).unwrap();
    let body = fake::body(&server.requests()[0]);
    assert!(
        body.get("temperature").is_none() && body.get("top_p").is_none(),
        "{body}"
    );
    assert_eq!(body["max_tokens"], 16);
}

#[test]
fn request_profile_is_one_shot_and_error_restores_baseline() {
    use llm::profiles::*;
    let baseline = ModelProfile {
        provider: "endpoint".into(),
        model: "test".into(),
        capabilities: ModelCapabilities {
            temperature: true,
            top_p: true,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut adaptive = baseline.clone();
    adaptive.temperature = Some(0.1);
    adaptive.top_p = Some(0.9);
    let server = fake::serve(vec![
        fake::json(400, &json!({"error":"invalid request"})),
        ok("second"),
    ]);
    let mut remote = backend(endpoint(&server.url)).with_profile(baseline);
    remote.next_request_profile(Some(adaptive));
    let req = request();
    assert!(remote.chat(None, &req, 5, None).is_err());
    remote.chat(None, &req, 5, None).unwrap();
    let sent = server.requests();
    assert_eq!(fake::body(&sent[0])["temperature"], 0.1);
    assert_eq!(fake::body(&sent[0])["top_p"], 0.9);
    assert_eq!(fake::body(&sent[1])["temperature"], req.temperature);
    assert!(fake::body(&sent[1]).get("top_p").is_none());
    assert!(remote.model_profile().unwrap().temperature.is_none());
}

#[test]
fn request_controls_rearm_only_one_shot_settings() {
    let mut remote = backend(endpoint("http://127.0.0.1:9"));
    let profile = llm::profiles::ModelProfile {
        temperature: Some(0.17),
        ..Default::default()
    };
    let hints = llm::local_hints::LocalHints {
        thinking: Some(false),
        cache_slot: Some(3),
        ..Default::default()
    };
    remote.next_request_profile(Some(profile));
    remote.next_local_hints(hints.clone());
    let controls = remote.request_controls();
    // Dispatch consumes these; failed attempts must be explicitly re-armed by their caller.
    assert_eq!(remote.next_profile.take().unwrap().temperature, Some(0.17));
    assert_eq!(remote.next_local_hints.take(), Some(hints.clone()));
    remote.restore_request_controls(&controls);
    assert_eq!(remote.next_profile.take().unwrap().temperature, Some(0.17));
    assert_eq!(remote.next_local_hints.take(), Some(hints));
    assert!(remote.model_profile().is_none());
    let empty = remote.request_controls();
    remote.next_local_hints(llm::local_hints::LocalHints {
        thinking: Some(true),
        ..Default::default()
    });
    remote.restore_request_controls(&empty);
    assert!(remote.next_local_hints.is_none());
}

#[test]
fn baseten_max_requires_an_explicit_effort_declaration() {
    use llm::profiles::*;
    for (provider, effort, declared, valid) in [
        ("baseten", ReasoningEffort::Max, true, true),
        ("baseten", ReasoningEffort::Max, false, false),
        ("baseten", ReasoningEffort::Ultra, true, false),
        ("openai", ReasoningEffort::Max, true, false),
    ] {
        let profile = ModelProfile {
            provider: provider.into(),
            model: "deepseek-ai/DeepSeek-V4.1-Flash-1017".into(),
            capabilities: ModelCapabilities {
                reasoning: ReasoningApi::OpenaiEffort,
                reasoning_efforts: vec![if declared {
                    effort
                } else {
                    ReasoningEffort::High
                }],
                ..Default::default()
            },
            reasoning_effort: Some(effort),
            ..Default::default()
        };
        assert_eq!(
            profile.validate().is_ok(),
            valid,
            "{provider} {effort:?} declared={declared}"
        );
    }
}

#[test]
fn explicit_openai_reasoning_profile_and_cached_usage_reach_wire_and_reply() {
    use llm::profiles::*;
    let profile = ModelProfile {
        provider: "endpoint".into(),
        model: "gpt-x".into(),
        capabilities: ModelCapabilities {
            reasoning: ReasoningApi::OpenaiEffort,
            reasoning_efforts: vec![ReasoningEffort::High],
            output_limit: OutputLimit::MaxCompletionTokens,
            ..Default::default()
        },
        reasoning_effort: Some(ReasoningEffort::High),
        max_tokens: Some(4096),
        ..Default::default()
    };
    let body = format!(
        "data: {}\n\ndata: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
        json!({"choices":[{"delta":{"reasoning_content":"reason"},"finish_reason":null}]}),
        json!({"choices":[{"delta":{"content":"answer"},"finish_reason":"stop"}]}),
        json!({"choices":[],"usage":{"prompt_tokens":100,"completion_tokens":20,"prompt_tokens_details":{"cached_tokens":80},"completion_tokens_details":{"reasoning_tokens":17}}})
    );
    let server = fake::serve(vec![Script::Sse(body)]);
    let mut remote = backend(endpoint(&server.url)).with_profile(profile);
    let mut req = request();
    req.max_tokens = 4096;
    let reply = remote.chat(None, &req, 5, Some(&mut |_| true)).unwrap();
    assert_eq!(reply.reasoning, "reason");
    assert_eq!(reply.reasoning_tokens, Some(17));
    assert_eq!(reply.cached_prompt_tokens, Some(80));
    let wire = fake::body(&server.requests()[0]);
    assert_eq!(wire["reasoning_effort"], "high");
    assert_eq!(wire["max_completion_tokens"], 4096);
    assert!(wire.get("temperature").is_none() && wire.get("max_tokens").is_none());
}

#[test]
fn native_anthropic_explicit_thinking_effort_and_cache_prefix_are_consumed() {
    use llm::profiles::*;
    let profile = ModelProfile {
        provider: "anthropic".into(),
        model: "claude-test".into(),
        capabilities: ModelCapabilities {
            reasoning: ReasoningApi::AnthropicBudget,
            reasoning_efforts: vec![ReasoningEffort::High],
            prompt_cache: true,
            ..Default::default()
        },
        thinking: Some(true),
        thinking_budget: Some(1024),
        reasoning_effort: Some(ReasoningEffort::High),
        max_tokens: Some(2048),
        prompt_cache: Some(true),
        ..Default::default()
    };
    let server = fake::serve(vec![fake::json(
        200,
        &json!({"content":[{"type":"text","text":"ok"}],"stop_reason":"end_turn"}),
    )]);
    let mut remote = backend(anthropic_endpoint(&server.url)).with_profile(profile);
    let mut req = request();
    req.messages
        .insert(0, json!({"role":"system","content":"stable prefix"}));
    req.max_tokens = 2048;
    remote.chat(None, &req, 5, None).unwrap();
    let wire = fake::body(&server.requests()[0]);
    assert_eq!(
        wire["thinking"],
        json!({"type":"enabled","budget_tokens":1024})
    );
    assert_eq!(wire["output_config"]["effort"], "high");
    assert_eq!(wire["system"][0]["cache_control"]["type"], "ephemeral");
    assert_eq!(wire["max_tokens"], 2048);
    assert!(wire.get("temperature").is_none());
}

#[test]
fn profiled_provider_honors_increased_output_budget_on_next_request() {
    use llm::profiles::*;
    for anthropic in [false, true] {
        let response = |length: bool| {
            if anthropic {
                fake::json(
                    200,
                    &json!({"content":[{"type":"text","text":"done"}],"stop_reason":if length { "max_tokens" } else { "end_turn" }}),
                )
            } else {
                fake::json(
                    200,
                    &json!({"choices":[{"finish_reason":if length { "length" } else { "stop" },"message":{"content":"done"}}]}),
                )
            }
        };
        let server = fake::serve(vec![response(true), response(false)]);
        let profile = ModelProfile {
            provider: if anthropic { "anthropic" } else { "endpoint" }.into(),
            model: if anthropic { "claude-test" } else { "gpt-x" }.into(),
            max_tokens: Some(16),
            capabilities: ModelCapabilities {
                output_limit: if anthropic {
                    OutputLimit::MaxTokens
                } else {
                    OutputLimit::MaxCompletionTokens
                },
                ..Default::default()
            },
            ..Default::default()
        };
        let mut remote = backend(if anthropic {
            anthropic_endpoint(&server.url)
        } else {
            endpoint(&server.url)
        })
        .with_profile(profile);
        let mut req = request();
        req.max_tokens = 16;
        assert_eq!(
            remote.chat(None, &req, 5, None).unwrap().finish_reason,
            "length"
        );
        req.max_tokens = 64;
        remote.chat(None, &req, 5, None).unwrap();
        let sent = server.requests();
        let field = if anthropic {
            "max_tokens"
        } else {
            "max_completion_tokens"
        };
        assert_eq!(fake::body(&sent[0])[field], 16);
        assert_eq!(fake::body(&sent[1])[field], 64);
    }
}

fn effort_profile() -> llm::profiles::ModelProfile {
    llm::profiles::ModelProfile {
        provider: "endpoint".into(),
        model: "gpt-x".into(),
        reasoning_effort: Some(llm::profiles::ReasoningEffort::High),
        capabilities: llm::profiles::ModelCapabilities {
            reasoning: llm::profiles::ReasoningApi::OpenaiEffort,
            reasoning_efforts: vec![llm::profiles::ReasoningEffort::High],
            ..Default::default()
        },
        ..Default::default()
    }
}

#[test]
fn a_400_rejecting_reasoning_effort_retries_once_without_it_and_is_remembered() {
    let rejection = fake::json(
        400,
        &json!({"error": {"message": "Unsupported parameter: 'reasoning_effort' is not supported with this model."}}),
    );
    let server = fake::serve(vec![rejection, ok("one"), ok("two")]);
    let mut remote =
        backend(endpoint(&format!("{}/v1", server.url))).with_profile(effort_profile());
    let (reply, notices) = notices_of(&mut remote);
    assert_eq!(reply.unwrap().text, "one");
    assert!(
        notices.iter().any(|n| n.contains("reasoning parameter")),
        "{notices:?}"
    );
    // A fresh backend for the same endpoint and model omits the parameter up front.
    let mut again = backend(endpoint(&format!("{}/v1", server.url))).with_profile(effort_profile());
    assert_eq!(again.chat(None, &request(), 5, None).unwrap().text, "two");
    let bodies: Vec<_> = server
        .requests()
        .iter()
        .map(|raw| fake::body(raw))
        .collect();
    assert_eq!(bodies[0]["reasoning_effort"], "high");
    assert!(bodies[1].get("reasoning_effort").is_none(), "{}", bodies[1]);
    assert!(bodies[2].get("reasoning_effort").is_none(), "{}", bodies[2]);
}

#[test]
fn unrelated_400s_and_requests_without_reasoning_are_not_retried() {
    let other = fake::json(
        400,
        &json!({"error": {"message": "Unsupported parameter: 'seed'"}}),
    );
    let server = fake::serve(vec![other]);
    let mut remote =
        backend(endpoint(&format!("{}/v1", server.url))).with_profile(effort_profile());
    assert!(remote.chat(None, &request(), 5, None).is_err());
    assert_eq!(server.requests().len(), 1);
    let rejection = fake::json(
        400,
        &json!({"error": {"message": "unsupported parameter reasoning_effort"}}),
    );
    let server = fake::serve(vec![rejection]);
    let mut remote = backend(endpoint(&format!("{}/v1", server.url)));
    assert!(remote.chat(None, &request(), 5, None).is_err());
    assert_eq!(server.requests().len(), 1);
}

fn thinking_off(model: &str) -> llm::profiles::ModelProfile {
    // The request-only profile `--thinking off` installs for an unprofiled Anthropic model.
    let mut profile = llm::profiles::ModelProfile::minimal("anthropic", model);
    profile.thinking = Some(false);
    profile.capabilities.reasoning = llm::profiles::ReasoningApi::AnthropicBudget;
    profile
}

#[test]
fn thinking_off_follows_each_models_documented_control_and_drops_removed_sampling() {
    let body = |model: &str, effort: Option<llm::profiles::ReasoningEffort>| {
        let mut profile = thinking_off(model);
        if let Some(effort) = effort {
            profile.capabilities.reasoning_efforts = vec![effort];
            profile.reasoning_effort = Some(effort);
        }
        anthropic_request_body(model, &request(), false, Some(&profile)).unwrap()
    };
    use llm::profiles::ReasoningEffort::{Max, Xhigh};
    // Thinking cannot be disabled: omit it and lower the effort.
    let opus = body("claude-opus-5-5", None);
    assert!(opus.get("thinking").is_none(), "{opus}");
    assert_eq!(opus["output_config"]["effort"], "low");
    assert!(opus.get("temperature").is_none(), "{opus}");
    let fable = body("claude-fable-5-1", Some(Max));
    assert!(fable.get("thinking").is_none());
    assert_eq!(
        fable["output_config"]["effort"], "max",
        "an explicit effort is kept"
    );
    // Disabled is refused; between_tools turns thinking off at effort high or below.
    let sonnet = body("claude-sonnet-5-5", Some(Xhigh));
    assert_eq!(sonnet["thinking"], json!({"type":"between_tools"}));
    assert_eq!(sonnet["output_config"]["effort"], "high");
    // Disabled is accepted only at effort high or below.
    let opus5 = body("claude-opus-5", Some(Max));
    assert_eq!(opus5["thinking"], json!({"type":"disabled"}));
    assert_eq!(opus5["output_config"]["effort"], "high");
    // Disabled is accepted, but sampling parameters were removed.
    let opus48 = body("claude-opus-4-8", None);
    assert_eq!(opus48["thinking"], json!({"type":"disabled"}));
    assert!(opus48.get("temperature").is_none());
    // A model whose record documents neither rule keeps today's request.
    let haiku = body("claude-haiku-4-5", None);
    assert_eq!(haiku["thinking"], json!({"type":"disabled"}));
    assert_eq!(haiku["temperature"], 0.0);
    let unknown = body("claude-test", None);
    assert_eq!(unknown["thinking"], json!({"type":"disabled"}));
    assert!(unknown.get("temperature").is_none());
}

#[test]
fn claude_sampling_requires_positive_support() {
    for (model, sampling) in [
        ("claude-opus-5-6", false),
        ("anthropic/claude-opus-5.6", false),
        ("claude-opus-6-0", false),
        ("claude-opus-4-6", true),
        ("claude-sonnet-4-6", true),
        ("claude-sonnet-5-6", false),
        ("claude-haiku-6", false),
        ("claude-opus-custom", false),
        ("claude-future", false),
        ("custom-model", true),
    ] {
        let mut profile = thinking_off(model);
        profile.capabilities.top_p = true;
        profile.temperature = Some(0.3);
        profile.top_p = Some(0.9);
        let body = anthropic_request_body(model, &request(), false, Some(&profile)).unwrap();
        for key in ["temperature", "top_p"] {
            assert_eq!(body.get(key).is_some(), sampling, "{model}: {key}");
        }
    }
}

#[test]
fn unknown_claude_gateway_omits_implicit_sampling() {
    let server = fake::serve(vec![ok("done")]);
    let mut remote = backend(ProviderKind::Endpoint {
        base_url: server.url.clone(),
        model: "anthropic/claude-sonnet-5.6".into(),
        api_key: None,
    });
    remote.chat(None, &request(), 5, None).unwrap();
    let body = fake::body(&server.requests()[0]);
    assert!(body.get("temperature").is_none() && body.get("top_p").is_none());
    assert_eq!(body["max_tokens"], 16);
}

#[test]
fn explicit_sampling_is_never_sent_where_the_record_says_it_was_removed() {
    let mut profile = llm::profiles::ModelProfile::minimal("anthropic", "claude-sonnet-5-5");
    profile.capabilities.top_p = true;
    profile.temperature = Some(0.3);
    profile.top_p = Some(0.9);
    let body =
        anthropic_request_body("claude-sonnet-5-5", &request(), false, Some(&profile)).unwrap();
    assert!(
        body.get("temperature").is_none() && body.get("top_p").is_none(),
        "{body}"
    );
}

#[test]
fn thinking_summaries_are_requested_only_where_the_record_omits_thinking_text() {
    for model in ["claude-opus-5-5", "claude-fable-5-2"] {
        let mut body = anthropic_request_body(model, &request(), false, None).unwrap();
        request_thinking_summaries(model, &mut body);
        assert_eq!(
            body["thinking"],
            json!({"type":"adaptive","display":"summarized"}),
            "{model}"
        );
    }
    // Opus 4.6 already summarizes by default; unknown models are left alone.
    for model in ["claude-opus-4-6", "claude-test"] {
        let mut body = anthropic_request_body(model, &request(), false, None).unwrap();
        let before = body.clone();
        request_thinking_summaries(model, &mut body);
        assert_eq!(body, before, "{model}");
    }
    // between_tools takes no other field.
    let mut off = anthropic_request_body(
        "claude-sonnet-5-5",
        &request(),
        false,
        Some(&thinking_off("claude-sonnet-5-5")),
    )
    .unwrap();
    request_thinking_summaries("claude-sonnet-5-5", &mut off);
    assert_eq!(off["thinking"], json!({"type":"between_tools"}));
}

#[test]
fn lower_next_request_effort_drops_one_request_without_mutating_profile() {
    use llm::profiles::{ModelCapabilities, ModelProfile, ReasoningApi, ReasoningEffort};
    let mut profile = ModelProfile::minimal("openai", "gpt-5");
    profile.capabilities = ModelCapabilities {
        reasoning: ReasoningApi::OpenaiResponses,
        reasoning_efforts: vec![
            ReasoningEffort::Minimal,
            ReasoningEffort::Low,
            ReasoningEffort::Medium,
            ReasoningEffort::High,
        ],
        ..Default::default()
    };
    profile.reasoning_effort = Some(ReasoningEffort::High);
    let mut remote = backend(anthropic_endpoint("http://127.0.0.1:1/v1"));
    remote.profile = Some(profile);

    assert!(remote.lower_next_request_effort());
    assert_eq!(
        remote
            .next_profile
            .as_ref()
            .and_then(|p| p.reasoning_effort),
        Some(ReasoningEffort::Minimal)
    );
    // Persistent profile remains untouched for subsequent steps.
    assert_eq!(
        remote.profile.as_ref().and_then(|p| p.reasoning_effort),
        Some(ReasoningEffort::High)
    );

    // Anthropic budget mode clamps thinking_budget to 1024.
    let mut claude = ModelProfile::minimal("anthropic", "claude-sonnet-4-5");
    claude.capabilities = ModelCapabilities {
        reasoning: ReasoningApi::AnthropicBudget,
        ..Default::default()
    };
    claude.thinking_budget = Some(16_000);
    remote.next_profile = None;
    remote.profile = Some(claude);
    assert!(remote.lower_next_request_effort());
    assert_eq!(
        remote.next_profile.as_ref().and_then(|p| p.thinking_budget),
        Some(1_024)
    );
    assert_eq!(
        remote.profile.as_ref().and_then(|p| p.thinking_budget),
        Some(16_000)
    );
}
