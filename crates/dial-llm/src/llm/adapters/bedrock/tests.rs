use super::*;
use std::io::Cursor;

fn event_frame(event: &str, value: Value) -> Vec<u8> {
    let mut header = Vec::new();
    for (name, value) in [(":message-type", "event"), (":event-type", event)] {
        header.push(name.len() as u8);
        header.extend_from_slice(name.as_bytes());
        header.push(7);
        header.extend_from_slice(&(value.len() as u16).to_be_bytes());
        header.extend_from_slice(value.as_bytes());
    }
    let payload = serde_json::to_vec(&value).unwrap();
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&((16 + header.len() + payload.len()) as u32).to_be_bytes());
    bytes.extend_from_slice(&(header.len() as u32).to_be_bytes());
    bytes.extend_from_slice(&crc32fast::hash(&bytes).to_be_bytes());
    bytes.extend_from_slice(&header);
    bytes.extend_from_slice(&payload);
    bytes.extend_from_slice(&crc32fast::hash(&bytes).to_be_bytes());
    bytes
}

#[test]
fn corrupt_or_partial_aws_frames_cannot_be_consumed_as_events() {
    let original = event_frame("messageStop", json!({"stopReason":"end_turn"}));
    for end in 1..original.len() {
        assert!(frame(&mut Cursor::new(&original[..end]), &mut 0).is_err());
    }
    let mut corrupt = original;
    let byte = corrupt.len() - 5;
    corrupt[byte] ^= 1;
    assert!(frame(&mut Cursor::new(corrupt), &mut 0).is_err());
}

#[test]
fn fragmented_tool_input_is_committed_only_after_terminal_message() {
    let mut state = Accumulator::default();
    let mut text: Option<&mut dyn FnMut(&str) -> bool> = None;
    let mut events = |_: &StreamEvent| true;
    for (event, value) in [
        ("messageStart", json!({"role":"assistant"})),
        (
            "contentBlockStart",
            json!({"contentBlockIndex":0,"start":{"toolUse":{"toolUseId":"call_1","name":"read"}}}),
        ),
        (
            "contentBlockDelta",
            json!({"contentBlockIndex":0,"delta":{"toolUse":{"input":"{\"path\":"}}}),
        ),
        (
            "contentBlockDelta",
            json!({"contentBlockIndex":0,"delta":{"toolUse":{"input":"\"notes.txt\"}"}}}),
        ),
        ("contentBlockStop", json!({"contentBlockIndex":0})),
    ] {
        state.feed(event, value, &mut text, &mut events).unwrap();
    }
    let mut incomplete = Accumulator::default();
    std::mem::swap(&mut state, &mut incomplete);
    assert!(
        incomplete
            .finish("scope")
            .unwrap_err()
            .downcast_ref::<super::super::stream::IncompleteStream>()
            .is_some()
    );
    for (event, value) in [
        ("messageStart", json!({"role":"assistant"})),
        (
            "contentBlockStart",
            json!({"contentBlockIndex":0,"start":{"toolUse":{"toolUseId":"call_1","name":"read"}}}),
        ),
        (
            "contentBlockDelta",
            json!({"contentBlockIndex":0,"delta":{"toolUse":{"input":"{\"path\":"}}}),
        ),
        (
            "contentBlockDelta",
            json!({"contentBlockIndex":0,"delta":{"toolUse":{"input":"\"notes.txt\"}"}}}),
        ),
        ("contentBlockStop", json!({"contentBlockIndex":0})),
        ("messageStop", json!({"stopReason":"tool_use"})),
        (
            "metadata",
            json!({"usage":{"inputTokens":20,"outputTokens":8,"cacheReadInputTokens":50,"cacheWriteInputTokens":10}}),
        ),
    ] {
        state.feed(event, value, &mut text, &mut events).unwrap();
    }
    let reply = state.finish("scope").unwrap();
    assert_eq!(reply.tool_calls[0].arguments, json!({"path":"notes.txt"}));
    assert!(!reply.tool_calls[0].malformed_arguments);
    assert_eq!(reply.prompt_tokens, Some(80));
    assert_eq!(reply.cached_prompt_tokens, Some(50));
    assert_eq!(reply.cache_creation_tokens, Some(10));
}

#[test]
fn redacted_reasoning_chunks_replay_as_one_binary_value_and_drop_on_foreign_scope() {
    let mut state = Accumulator::default();
    let mut text: Option<&mut dyn FnMut(&str) -> bool> = None;
    let mut events = |_: &StreamEvent| true;
    for (event, value) in [
        ("messageStart", json!({"role":"assistant"})),
        (
            "contentBlockDelta",
            json!({"contentBlockIndex":0,"delta":{"reasoningContent":{"redactedContent":"AQ=="}}}),
        ),
        (
            "contentBlockDelta",
            json!({"contentBlockIndex":0,"delta":{"reasoningContent":{"redactedContent":"AgM="}}}),
        ),
        ("contentBlockStop", json!({"contentBlockIndex":0})),
        ("messageStop", json!({"stopReason":"end_turn"})),
    ] {
        state.feed(event, value, &mut text, &mut events).unwrap();
    }
    let reply = state.finish("account-a").unwrap();
    let chat = Chat {
        messages: vec![
            json!({"role":"assistant","content":"portable answer","dial_provider_content":reply.provider_content}),
        ],
        tools: vec![],
        temperature: 0.2,
        max_tokens: 100,
        seed: None,
    };
    let body = request("anthropic.claude-v2", &chat, None, "account-a").unwrap();
    assert_eq!(
        body["messages"][0]["content"][0]["reasoningContent"]["redactedContent"],
        "AQID"
    );
    let fallback = request("anthropic.claude-v2", &chat, None, "account-b").unwrap();
    assert_eq!(
        fallback["messages"][0]["content"],
        json!([{"text":"portable answer"}])
    );
}

#[test]
fn hosted_bedrock_omits_inherited_cap_except_for_budget_thinking() {
    let chat = Chat {
        messages: vec![json!({"role":"user","content":"hi"})],
        tools: vec![],
        temperature: 0.2,
        max_tokens: 4096,
        seed: None,
    };
    let mut profile = ModelProfile::minimal("bedrock", "test");
    profile.inherit_output_limit = true;
    profile.capabilities.temperature = false;
    let body = request("test", &chat, Some(&profile), "main").unwrap();
    assert_eq!(body["inferenceConfig"], json!({}));
    profile.capabilities.reasoning = ReasoningApi::AnthropicBudget;
    profile.thinking = Some(true);
    profile.thinking_budget = Some(1024);
    let body = request("test", &chat, Some(&profile), "main").unwrap();
    assert_eq!(body["inferenceConfig"], json!({"maxTokens":4096}));
}

#[test]
fn reasoning_effort_wire_reaches_bedrock_output_config() {
    use crate::llm::profiles::{ModelCapabilities, ModelProfile, ReasoningApi, ReasoningEffort};
    use std::collections::BTreeMap;
    let chat = Chat {
        messages: vec![json!({"role":"user","content":"hi"})],
        tools: vec![],
        temperature: 0.2,
        max_tokens: 64,
        seed: None,
    };
    let mut profile = ModelProfile {
        provider: "bedrock".into(),
        model: "anthropic.claude-v2".into(),
        reasoning_effort: Some(ReasoningEffort::High),
        capabilities: ModelCapabilities {
            reasoning: ReasoningApi::AnthropicAdaptive,
            reasoning_efforts: vec![ReasoningEffort::High],
            reasoning_effort_wire: BTreeMap::from([(ReasoningEffort::High, "max".to_string())]),
            ..Default::default()
        },
        ..Default::default()
    };
    let effort =
        |body: &Value| body["additionalModelRequestFields"]["output_config"]["effort"].clone();
    let body = request("anthropic.claude-v2", &chat, Some(&profile), "main").unwrap();
    assert_eq!(effort(&body), "max");
    profile.capabilities.reasoning_effort_wire.clear();
    let body = request("anthropic.claude-v2", &chat, Some(&profile), "main").unwrap();
    assert_eq!(effort(&body), "high");
}

#[test]
fn closed_tool_signals_completion_before_message_end_and_honors_cancellation() {
    for cancel in [false, true] {
        let mut state = Accumulator::default();
        let mut text = None;
        for (event, value) in [
            ("messageStart", json!({"role":"assistant"})),
            (
                "contentBlockStart",
                json!({"contentBlockIndex":0,"start":{"toolUse":{"toolUseId":"c0","name":"read"}}}),
            ),
            (
                "contentBlockDelta",
                json!({"contentBlockIndex":0,"delta":{"toolUse":{"input":"{\"path\":\"a.txt\"}"}}}),
            ),
        ] {
            state
                .feed(event, value, &mut text, &mut |e| {
                    assert!(!matches!(e, StreamEvent::ToolCallComplete { .. }));
                    true
                })
                .unwrap();
        }
        let mut seen = Vec::new();
        let result = state.feed(
            "contentBlockStop",
            json!({"contentBlockIndex":0}),
            &mut text,
            &mut |e| {
                seen.push(e.clone());
                !cancel
            },
        );
        assert_eq!(result.is_err(), cancel);
        assert!(
            matches!(&seen[0], StreamEvent::ToolCallComplete { index:0, name, arguments, .. }
            if name == "read" && arguments == r#"{"path":"a.txt"}"#)
        );
        assert!(state.finish("scope").is_err());
    }
}

#[test]
fn signing_region_is_inferred_only_from_aws_service_hosts() {
    for (host, expected) in [
        ("bedrock-runtime.us-east-1.amazonaws.com", Some("us-east-1")),
        (
            "bedrock-runtime.cn-north-1.amazonaws.com.cn",
            Some("cn-north-1"),
        ),
        (
            "bedrock-runtime.eusc-de-east-1.amazonaws.com",
            Some("eusc-de-east-1"),
        ),
        (
            "bedrock-runtime-fips.us-gov-west-1.amazonaws.com",
            Some("us-gov-west-1"),
        ),
        ("us-east-1.gateway.example.com", None),
        ("bedrock-runtime.us-east-1.amazonaws.com.evil.test", None),
    ] {
        assert_eq!(endpoint_region(host), expected, "{host}");
    }
}

fn chat(messages: Vec<Value>, tools: Vec<Value>) -> Chat {
    Chat {
        messages,
        tools,
        temperature: 0.2,
        max_tokens: 4096,
        seed: None,
    }
}

fn tool_history() -> Vec<Value> {
    vec![
        json!({"role":"user","content":"look"}),
        json!({"role":"assistant","content":"","tool_calls":[{"id":"c1","type":"function","function":{"name":"read","arguments":"{}"}}]}),
        json!({"role":"tool","tool_call_id":"c1","content":[
            {"type":"text","text":"shot"},
            {"type":"image_url","image_url":{"url":"data:image/png;base64,AAAA"}}
        ]}),
        json!({"role":"user","content":"what is it?"}),
    ]
}

#[test]
fn no_tool_turn_with_tool_history_offers_placeholder_and_drops_its_calls() {
    let read = json!({"type":"function","function":{"name":"read","parameters":{"type":"object"}}});
    let model = "anthropic.claude-sonnet-4-5-20250929-v1:0";
    for (label, tools, history, placeholder) in [
        ("tool history without tools", vec![], tool_history(), true),
        ("real tools", vec![read], tool_history(), false),
        (
            "no tool history",
            vec![],
            vec![json!({"role":"user","content":"hi"})],
            false,
        ),
    ] {
        let body = request(model, &chat(history, tools), None, "s").unwrap();
        let config = &body["toolConfig"];
        assert_eq!(
            config["tools"][0]["toolSpec"]["name"] == NO_TOOLS_PLACEHOLDER,
            placeholder,
            "{label}"
        );
        if placeholder {
            assert_eq!(config["toolChoice"], json!({"auto":{}}), "{label}");
        }
    }

    let mut state = Accumulator {
        no_tools: true,
        ..Accumulator::default()
    };
    let mut text = None;
    let mut events = Vec::new();
    for (event, value) in [
        ("messageStart", json!({"role":"assistant"})),
        (
            "contentBlockDelta",
            json!({"contentBlockIndex":0,"delta":{"text":"answer"}}),
        ),
        ("contentBlockStop", json!({"contentBlockIndex":0})),
        (
            "contentBlockStart",
            json!({"contentBlockIndex":1,"start":{"toolUse":{"toolUseId":"t","name":NO_TOOLS_PLACEHOLDER}}}),
        ),
        (
            "contentBlockDelta",
            json!({"contentBlockIndex":1,"delta":{"toolUse":{"input":"{}"}}}),
        ),
        ("contentBlockStop", json!({"contentBlockIndex":1})),
        ("messageStop", json!({"stopReason":"tool_use"})),
    ] {
        state
            .feed(event, value, &mut text, &mut |e| {
                events.push(e.clone());
                true
            })
            .unwrap();
    }
    assert!(events.is_empty(), "no tool events on a no-tool turn");
    let reply = state.finish("s").unwrap();
    assert_eq!(reply.finish_reason, "stop");
    assert!(reply.tool_calls.is_empty());
    assert_eq!(reply.text, "answer");
    assert_eq!(
        reply.provider_content[0]["blocks"],
        json!([{"text":"answer"}])
    );
}

#[test]
fn stop_reasons_map_to_dial_finish_reasons() {
    for (reason, finish, refusal) in [
        ("end_turn", "stop", None),
        ("stop_sequence", "stop", None),
        ("tool_use", "tool_calls", None),
        ("max_tokens", "length", None),
        ("model_context_window_exceeded", "length", None),
        (
            "guardrail_intervened",
            "content_filter",
            Some("guardrail_intervened"),
        ),
        (
            "content_filtered",
            "content_filter",
            Some("content_filtered"),
        ),
    ] {
        let mut state = Accumulator::default();
        let mut text = None;
        let mut events = |_: &StreamEvent| true;
        for (event, value) in [
            ("messageStart", json!({"role":"assistant"})),
            (
                "contentBlockStart",
                json!({"contentBlockIndex":0,"start":{"toolUse":{"toolUseId":"c","name":"read"}}}),
            ),
            ("contentBlockStop", json!({"contentBlockIndex":0})),
            ("messageStop", json!({"stopReason":reason})),
        ] {
            state.feed(event, value, &mut text, &mut events).unwrap();
        }
        let reply = state.finish("s").unwrap();
        assert_eq!(reply.finish_reason, finish, "{reason}");
        assert_eq!(reply.refusal_category.as_deref(), refusal, "{reason}");
        assert_eq!(reply.tool_calls.is_empty(), refusal.is_some(), "{reason}");
        assert_eq!(
            reply.provider_stop().is_some(),
            refusal.is_some(),
            "{reason}"
        );
    }
}

#[test]
fn adaptive_thinking_requests_summaries_only_where_the_model_omits_them() {
    let request_for = |model: &str| {
        request(
            model,
            &chat(vec![json!({"role":"user","content":"hi"})], vec![]),
            None,
            "s",
        )
        .unwrap()["additionalModelRequestFields"]["thinking"]
            .clone()
    };
    for (model, display) in [
        ("anthropic.claude-opus-4-7", Some("summarized")),
        ("eu.anthropic.claude-opus-4-7", Some("summarized")),
        ("jp.anthropic.claude-opus-4-7", Some("summarized")),
        ("anthropic.claude-opus-4-6-v1", None),
    ] {
        let thinking = request_for(model);
        assert_eq!(thinking["type"], "adaptive", "{model}");
        assert_eq!(thinking["display"].as_str(), display, "{model}");
    }
    let mut profile = ModelProfile::minimal("bedrock", "anthropic.claude-opus-4-7");
    profile.capabilities.reasoning = ReasoningApi::AnthropicAdaptive;
    profile.thinking = Some(true);
    let body = request(
        "anthropic.claude-opus-4-7",
        &chat(vec![json!({"role":"user","content":"hi"})], vec![]),
        Some(&profile),
        "s",
    )
    .unwrap();
    assert_eq!(
        body["additionalModelRequestFields"]["thinking"],
        json!({"type":"adaptive","display":"summarized"})
    );
}

#[test]
fn effort_uses_the_model_family_field_and_effort_models_may_think() {
    use crate::llm::profiles::ReasoningEffort;
    // Profiles as config/thinking.rs derives them: thinking on at the documented effort.
    for (model, api, field) in [
        (
            "anthropic.claude-opus-4-8",
            ReasoningApi::AnthropicAdaptive,
            "output_config",
        ),
        ("openai.gpt-6-sol", ReasoningApi::OpenaiEffort, "reasoning"),
        (
            "us.openai.gpt-oss-120b-1:0",
            ReasoningApi::OpenaiEffort,
            "reasoning",
        ),
        ("xai.grok-4.6", ReasoningApi::OpenaiEffort, "reasoning"),
        ("custom-model", ReasoningApi::OpenaiResponses, "reasoning"),
    ] {
        let mut profile = ModelProfile::minimal("bedrock", model);
        profile.capabilities.reasoning = api;
        profile.capabilities.reasoning_efforts = vec![ReasoningEffort::High];
        profile.reasoning_effort = Some(ReasoningEffort::High);
        profile.thinking = Some(true);
        let body = request(
            model,
            &chat(vec![json!({"role":"user","content":"hi"})], vec![]),
            Some(&profile),
            "s",
        )
        .unwrap();
        let fields = &body["additionalModelRequestFields"];
        assert_eq!(fields[field]["effort"], "high", "{model}");
        let other = if field == "reasoning" {
            "output_config"
        } else {
            "reasoning"
        };
        assert!(fields.get(other).is_none(), "{model}");
    }
}

#[test]
fn bedrock_sampling_respects_claude_support_even_without_a_profile() {
    for (model, max_tokens, sampling) in [
        ("jp.anthropic.claude-sonnet-5-6-v1:0", 64, false),
        ("us.anthropic.claude-sonnet-4-5-20250929-v1:0", 64, true),
        // With room for default budget thinking, even supported sampling stays off.
        ("us.anthropic.claude-sonnet-4-5-20250929-v1:0", 4096, false),
        ("amazon.nova-lite-v1:0", 4096, true),
    ] {
        let mut chat = chat(tool_history(), vec![]);
        chat.max_tokens = max_tokens;
        let body = request(model, &chat, None, "s").unwrap();
        assert_eq!(
            body["inferenceConfig"].get("temperature").is_some(),
            sampling,
            "{model}"
        );
    }
}

#[test]
fn tool_result_images_are_hoisted_except_for_claude() {
    for (model, hoisted) in [
        ("us.anthropic.claude-sonnet-4-5-20250929-v1:0", false),
        ("openai.gpt-6-sol", true),
        (
            "arn:aws:bedrock:us-east-1:123456789012:application-inference-profile/abc",
            true,
        ),
    ] {
        let body = request(model, &chat(tool_history(), vec![]), None, "s").unwrap();
        let user = &body["messages"][2]["content"];
        let result = &user[0]["toolResult"]["content"];
        if hoisted {
            assert_eq!(
                result,
                &json!([{"text":"shot"},{"text":"(see attached image)"}]),
                "{model}"
            );
            assert_eq!(user[1]["image"]["format"], "png", "{model}");
            assert_eq!(user[2]["text"], "what is it?", "{model}");
        } else {
            assert_eq!(result[1]["image"]["format"], "png", "{model}");
            assert_eq!(user[1]["text"], "what is it?", "{model}");
        }
    }
}

#[test]
fn signing_region_follows_arn_host_and_geo_profile() {
    let arn = "arn:aws:bedrock:eu-central-1:123456789012:application-inference-profile/abc";
    let host = "bedrock-runtime.us-east-1.amazonaws.com";
    let gateway = "llm.example.com";
    for (label, host, model, ambient, expected) in [
        (
            "aws host",
            host,
            "anthropic.claude-opus-4-8",
            None,
            Ok("us-east-1"),
        ),
        (
            "arn on gateway",
            gateway,
            arn,
            Some("us-west-2"),
            Ok("eu-central-1"),
        ),
        ("arn on mismatched host", host, arn, None, Err(())),
        (
            "matching arn host",
            "bedrock-runtime.eu-central-1.amazonaws.com",
            arn,
            None,
            Ok("eu-central-1"),
        ),
        (
            "ambient on gateway",
            gateway,
            "eu.anthropic.claude-opus-4-8",
            Some("eu-west-3"),
            Ok("eu-west-3"),
        ),
        (
            "geo default",
            gateway,
            "jp.anthropic.claude-opus-4-8",
            None,
            Ok("ap-northeast-1"),
        ),
        (
            "us-gov default",
            gateway,
            "us-gov.anthropic.claude-opus-4-8",
            None,
            Ok("us-gov-west-1"),
        ),
        (
            "no region",
            gateway,
            "global.anthropic.claude-opus-4-8",
            None,
            Err(()),
        ),
    ] {
        let got = signing_region(host, model, ambient.map(str::to_owned));
        assert_eq!(got.as_deref().map_err(|_| ()), expected, "{label}");
    }
}

#[test]
fn cache_point_sends_hour_ttl_only_for_long_retention_on_supporting_models() {
    for (model, retention, ttl) in [
        (
            "anthropic.claude-opus-4-8",
            CacheRetention::Long,
            Some("1h"),
        ),
        (
            "anthropic.claude-haiku-4-5-20251001-v1:0",
            CacheRetention::Long,
            Some("1h"),
        ),
        ("anthropic.claude-opus-4-8", CacheRetention::Short, None),
        (
            "anthropic.claude-3-5-haiku-20241022-v1:0",
            CacheRetention::Long,
            None,
        ),
        ("amazon.nova-pro-v1:0", CacheRetention::Long, None),
    ] {
        let mut profile = ModelProfile::minimal("bedrock", model);
        profile.capabilities.prompt_cache = true;
        profile.cache_retention = retention;
        let body = request(
            model,
            &chat(
                vec![
                    json!({"role":"system","content":"rules"}),
                    json!({"role":"user","content":"hi"}),
                ],
                vec![],
            ),
            Some(&profile),
            "s",
        )
        .unwrap();
        let mut expected = json!({"type":"default"});
        if let Some(ttl) = ttl {
            expected["ttl"] = json!(ttl);
        }
        assert_eq!(body["system"][1]["cachePoint"], expected, "{model}");
        assert_eq!(
            body["messages"][0]["content"][1]["cachePoint"], expected,
            "{model}"
        );
    }
}

#[test]
fn configured_key_then_ambient_bedrock_token_then_sigv4() {
    for (configured, ambient, expected) in [
        (Some("key"), Some("env"), Some("key")),
        (None, Some("env"), Some("env")),
        (None, Some(" "), None),
        (None, None, None),
    ] {
        assert_eq!(bearer_token(configured, ambient), expected);
    }
}

#[test]
fn a_reply_cut_off_inside_a_block_is_a_finished_truncation() {
    let tool = json!({"contentBlockIndex":0,"start":{"toolUse":{"toolUseId":"c","name":"read"}}});
    let input = json!({"contentBlockIndex":0,"delta":{"toolUse":{"input":"{\"path\":"}}});
    let text = json!({"contentBlockIndex":0,"delta":{"text":"part"}});
    let thinking = json!({"contentBlockIndex":0,"delta":{"reasoningContent":{"text":"plan"}}});
    for (reason, finish) in [
        ("max_tokens", "length"),
        ("model_context_window_exceeded", "length"),
        ("guardrail_intervened", "content_filter"),
        ("content_filtered", "content_filter"),
        ("end_turn", ""),
        ("tool_use", ""),
    ] {
        for (label, events, calls) in [
            ("no input yet", vec![("contentBlockStart", &tool)], 1),
            (
                "partial input",
                vec![("contentBlockStart", &tool), ("contentBlockDelta", &input)],
                1,
            ),
            ("text", vec![("contentBlockDelta", &text)], 0),
            ("thinking", vec![("contentBlockDelta", &thinking)], 0),
        ] {
            let mut state = Accumulator::default();
            let mut sink = None;
            state
                .feed(
                    "messageStart",
                    json!({"role":"assistant"}),
                    &mut sink,
                    &mut |_| true,
                )
                .unwrap();
            for (event, value) in events {
                state
                    .feed(event, value.clone(), &mut sink, &mut |_| true)
                    .unwrap();
            }
            let stop = state.feed(
                "messageStop",
                json!({"stopReason":reason}),
                &mut sink,
                &mut |_| true,
            );
            if finish.is_empty() {
                assert!(stop.is_err(), "{reason}, {label}");
                continue;
            }
            stop.unwrap_or_else(|error| panic!("{reason}, {label}: {error:#}"));
            let reply = state.finish("s").unwrap();
            assert_eq!(reply.finish_reason, finish, "{reason}, {label}");
            let expected = if finish == "length" { calls } else { 0 };
            assert_eq!(reply.tool_calls.len(), expected, "{reason}, {label}");
            assert!(
                reply.tool_calls.iter().all(|call| call.malformed_arguments),
                "{reason}, {label}: an unfinished call must never look executable"
            );
        }
    }
}
