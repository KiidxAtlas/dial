use super::super::fake::{self, Script};
use super::*;
#[test]
fn tool_free_requests_send_an_empty_tools_array() {
    let mut chat = chat();
    chat.tools.clear();
    for subscription in [false, true] {
        let body = request_flat("gpt", &chat, None, subscription).unwrap();
        assert_eq!(body.get("tools"), Some(&json!([])));
    }
}

#[test]
fn hosted_responses_omits_inherited_but_not_explicit_output_limits() {
    let mut profile = crate::llm::profiles::ModelProfile::minimal("openai", "gpt");
    profile.capabilities.temperature = false;
    profile.inherit_output_limit = true;
    let body = request_api("gpt", &chat(), Some(&profile)).unwrap();
    assert!(body.get("max_output_tokens").is_none() && body.get("temperature").is_none());
    profile.max_tokens = Some(128);
    let body = request_api("gpt", &chat(), Some(&profile)).unwrap();
    assert_eq!(body["max_output_tokens"], 128);
}

#[test]
fn perplexity_search_results_are_skipped_not_rejected_or_replayed() {
    let hits = json!({"type":"search_results","queries":["q"],"results":[{"id":1,"url":"https://example.com"}]});
    let message = json!({"type":"message","role":"assistant","status":"completed","content":[{"type":"output_text","text":"answer [web:1]"}]});
    let reply = completed(&response(vec![hits, message.clone(), call()])).unwrap();
    assert_eq!(reply.text, "answer [web:1]");
    assert_eq!(reply.tool_calls.len(), 1);
    assert!(
        reply
            .provider_content
            .iter()
            .all(|item| item["item"]["type"] != "search_results")
    );
    assert_eq!(reply.provider_content.len(), 2);
    assert!(completed(&response(vec![json!({"type":"mystery"}), message])).is_err());
}

fn chat() -> Chat {
    Chat {
        messages: vec![
            json!({"role":"system","content":"system guidance"}),
            json!({"role":"user","content":"write marker"}),
        ],
        tools: vec![
            json!({"type":"function","function":{"name":"write","description":"write a file","parameters":{"type":"object","properties":{"path":{"type":"string"},"content":{"type":"string"}},"required":["path","content"]}}}),
        ],
        temperature: 0.2,
        max_tokens: 2048,
        seed: Some(42),
    }
}
fn call() -> Value {
    json!({"type":"function_call","id":"item_write","status":"completed","namespace":"dial","call_id":"call_write","name":"write","arguments":"{\"path\":\"marker.txt\",\"content\":\"ok\"}"})
}
fn response(output: Vec<Value>) -> Value {
    json!({"status":"completed","output":output,"usage":{"input_tokens":50,"output_tokens":12,"input_tokens_details":{"cached_tokens":20},"output_tokens_details":{"reasoning_tokens":3}}})
}
fn sse(events: Vec<Value>) -> String {
    events
        .into_iter()
        .map(|v| format!("data: {v}\n\n"))
        .collect()
}
#[test]
fn responses_send_only_advertised_max_and_ultra_reasoning_levels() {
    use super::super::profiles::{ModelCapabilities, ModelProfile, ReasoningApi, ReasoningEffort};
    for effort in [
        ReasoningEffort::High,
        ReasoningEffort::Max,
        ReasoningEffort::Ultra,
    ] {
        let mut profile = ModelProfile {
            provider: "chatgpt".into(),
            model: "account-model".into(),
            reasoning_effort: Some(effort),
            capabilities: ModelCapabilities {
                reasoning: ReasoningApi::OpenaiResponses,
                reasoning_efforts: vec![effort],
                ..Default::default()
            },
            ..Default::default()
        };
        assert_eq!(
            request("account-model", &chat(), Some(&profile)).unwrap()["reasoning"]["effort"],
            effort.as_str()
        );
        profile.capabilities.reasoning_efforts.clear();
        assert!(request("account-model", &chat(), Some(&profile)).is_err());
    }
}
#[test]
fn reasoning_effort_wire_reaches_responses_reasoning_effort() {
    use super::super::profiles::{ModelCapabilities, ModelProfile, ReasoningApi, ReasoningEffort};
    use std::collections::BTreeMap;
    let mut profile = ModelProfile {
        provider: "chatgpt".into(),
        model: "account-model".into(),
        reasoning_effort: Some(ReasoningEffort::High),
        capabilities: ModelCapabilities {
            reasoning: ReasoningApi::OpenaiResponses,
            reasoning_efforts: vec![ReasoningEffort::High],
            reasoning_effort_wire: BTreeMap::from([(ReasoningEffort::High, "max".to_string())]),
            ..Default::default()
        },
        ..Default::default()
    };
    assert_eq!(
        request("account-model", &chat(), Some(&profile)).unwrap()["reasoning"]["effort"],
        "max"
    );
    profile.capabilities.reasoning_effort_wire.clear();
    assert_eq!(
        request("account-model", &chat(), Some(&profile)).unwrap()["reasoning"]["effort"],
        "high"
    );
}
#[test]
fn requests_use_namespaces_full_history_and_only_supported_parameters() {
    let body = request("account-model", &chat(), None).unwrap();
    assert_eq!(body["model"], "account-model");
    assert_eq!(body["store"], false);
    assert_eq!(body["stream"], true);
    assert_eq!(body["input"][0]["role"], "developer");
    assert_eq!(body["tools"][0]["type"], "namespace");
    assert_eq!(body["tools"][0]["name"], "dial");
    assert_eq!(body["tools"][0]["tools"][0]["name"], "write");
    assert_eq!(body["tools"][0]["tools"][0]["strict"], false);
    for field in [
        "temperature",
        "max_output_tokens",
        "max_tokens",
        "seed",
        "previous_response_id",
        "metadata",
        "conversation",
        "background",
    ] {
        assert!(body.get(field).is_none(), "unexpected {field}");
    }
}
#[test]
fn sse_codex_requests_carry_session_affinity_headers() {
    let done = json!({"type":"response.completed","response":response(vec![])});
    let server = fake::serve(vec![
        Script::Sse(sse(vec![done.clone()])),
        Script::Sse(sse(vec![done])),
    ]);
    for session in [Some("session-1"), None] {
        exchange_with_keys(
            Endpoint {
                headers: &[],
                url: &server.url,
                token: "fixture-token",
                account_id: Some("acct"),
                model: "account-model",
            },
            &chat(),
            Limits {
                timeout_secs: 5,
                interrupt: Arc::new(AtomicBool::new(false)),
            },
            &mut None,
            None,
            &mut |_| true,
            CacheKeys {
                prompt_cache_key: Some("cache-key"),
                session_key: session,
            },
        )
        .unwrap();
    }
    let requests = server.requests();
    let head = |raw: &[u8]| String::from_utf8_lossy(raw).to_ascii_lowercase();
    let (keyed, unkeyed) = (head(&requests[0]), head(&requests[1]));
    assert!(keyed.contains("\r\nsession_id: session-1\r\n"), "{keyed}");
    assert!(keyed.contains("\r\nconversation_id: session-1\r\n"));
    assert!(keyed.contains("\"prompt_cache_key\":\"cache-key\""));
    assert!(!unkeyed.contains("session_id:") && !unkeyed.contains("conversation_id:"));
}

#[test]
fn dialects_follow_the_provider_host() {
    let on = Dialect {
        reasoning_summary: true,
        encrypted_reasoning: true,
        tool_choice: true,
        idle_limit: true,
        grok_conversation: false,
    };
    let plain = Dialect {
        reasoning_summary: false,
        ..on
    };
    let quiet = Dialect {
        encrypted_reasoning: false,
        idle_limit: false,
        ..plain
    };
    for (label, url, codex, model, expected) in [
        (
            "openai",
            "https://api.openai.com/v1/responses",
            false,
            "gpt-5",
            on,
        ),
        (
            "azure",
            "https://r.openai.azure.com/openai/v1/responses?api-version=v1",
            false,
            "gpt-5",
            on,
        ),
        (
            "azure foundry",
            "https://r.services.ai.azure.com/openai/v1/responses",
            false,
            "gpt-5",
            on,
        ),
        (
            "xai",
            "https://api.x.ai/v1/responses",
            false,
            "grok-4",
            Dialect {
                grok_conversation: true,
                ..plain
            },
        ),
        (
            "xai-oauth",
            "https://cli-chat-proxy.grok.com/v1/responses",
            false,
            "grok-4.6",
            Dialect {
                grok_conversation: true,
                ..plain
            },
        ),
        (
            "abliteration",
            "https://api.abliteration.ai/v1/responses",
            false,
            "m",
            quiet,
        ),
        (
            "sakana",
            "https://api.sakana.ai/v1/responses",
            false,
            "fugu",
            quiet,
        ),
        (
            "meta",
            "https://api.meta.ai/v1/responses",
            false,
            "m",
            Dialect {
                tool_choice: false,
                ..plain
            },
        ),
        (
            "lookalike",
            "https://notx.ai/v1/responses",
            false,
            "m",
            plain,
        ),
        (
            "gateway",
            "https://example.com/v1/responses",
            false,
            "gpt-5",
            plain,
        ),
        (
            "codex 5.5",
            "https://chatgpt.com/backend-api/codex/responses",
            true,
            "gpt-5.5",
            on,
        ),
        (
            "codex 5.4",
            "https://chatgpt.com/backend-api/codex/responses",
            true,
            "gpt-5.4-mini",
            on,
        ),
        (
            "codex 6",
            "https://chatgpt.com/backend-api/codex/responses",
            true,
            "gpt-6",
            on,
        ),
        (
            "codex 5.3",
            "https://chatgpt.com/backend-api/codex/responses",
            true,
            "gpt-5.3-codex",
            plain,
        ),
        (
            "codex 5",
            "https://chatgpt.com/backend-api/codex/responses",
            true,
            "gpt-5-codex",
            plain,
        ),
        (
            "codex other",
            "https://chatgpt.com/backend-api/codex/responses",
            true,
            "codex-mini",
            plain,
        ),
    ] {
        assert_eq!(dialect(url, codex, model), expected, "{label}");
    }
}

#[test]
fn dialects_shape_reasoning_include_and_forced_tool_choice() {
    use super::super::profiles::{ModelCapabilities, ModelProfile, ReasoningApi, ReasoningEffort};
    let profile = |effort| ModelProfile {
        provider: "openai".into(),
        model: "gpt".into(),
        reasoning_effort: Some(effort),
        force_tool_choice_none: true,
        capabilities: ModelCapabilities {
            reasoning: ReasoningApi::OpenaiResponses,
            reasoning_efforts: vec![ReasoningEffort::None, ReasoningEffort::High],
            parallel_tool_calls: Some(true),
            ..Default::default()
        },
        ..Default::default()
    };
    let body = |effort, url| {
        let mut body = request_api("gpt", &chat(), Some(&profile(effort))).unwrap();
        apply_dialect(&mut body, dialect(url, false, "gpt"));
        body
    };
    let openai = body(ReasoningEffort::High, "https://api.openai.com/v1/responses");
    assert_eq!(
        openai["reasoning"],
        json!({"effort":"high","summary":"auto"})
    );
    assert_eq!(openai["include"], json!(["reasoning.encrypted_content"]));
    assert_eq!(openai["tool_choice"], "none");
    assert_eq!(openai["tools"].as_array().unwrap().len(), 1);
    // Effort `none` asks for no reasoning, so no summary either.
    let none = body(ReasoningEffort::None, "https://api.openai.com/v1/responses");
    assert_eq!(none["reasoning"], json!({"effort":"none"}));
    let xai = body(ReasoningEffort::High, "https://api.x.ai/v1/responses");
    assert_eq!(xai["reasoning"], json!({"effort":"high"}));
    let sakana = body(ReasoningEffort::High, "https://api.sakana.ai/v1/responses");
    assert!(sakana.get("include").is_none());
    // api.meta.ai rejects `tool_choice`: a forced text-only turn withholds the tools instead.
    let meta = body(ReasoningEffort::High, "https://api.meta.ai/v1/responses");
    assert!(meta.get("tool_choice").is_none() && meta.get("parallel_tool_calls").is_none());
    assert_eq!(meta["tools"], json!([]));
}

#[test]
fn quiet_gateways_wait_without_an_idle_limit() {
    let quiet = "https://api.abliteration.ai/v1/responses";
    let patience = stream_patience(quiet, 300, dialect(quiet, false, "m"), true);
    assert_eq!(patience.first_event, None);
    assert!(patience.idle.is_zero());
    let openai = "https://api.openai.com/v1/responses";
    let patience = stream_patience(openai, 300, dialect(openai, false, "m"), false);
    assert!(patience.first_event.is_some() && !patience.idle.is_zero());
}

#[test]
fn sse_codex_requests_share_identity_and_echo_turn_state_within_a_turn() {
    use base64::Engine;
    let encode =
        |value: Value| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(value.to_string());
    let token = format!(
        "{}.{}.sig",
        encode(json!({"alg":"none"})),
        encode(json!({"https://api.openai.com/auth":{"chatgpt_data_residency":"eu"}}))
    );
    let done = sse(vec![
        json!({"type":"response.completed","response":response(vec![])}),
    ]);
    let with_turn_state = Script::HttpHeaders {
        status: 200,
        headers: vec![("x-codex-turn-state", "turn-1".into())],
        body: done.clone().into_bytes(),
    };
    let server = fake::serve(vec![
        with_turn_state,
        Script::Sse(done.clone()),
        Script::Sse(done),
    ]);
    let user = json!({"role":"user","content":"write marker"});
    let call = json!({"role":"assistant","content":null,"tool_calls":[{"id":"c1","type":"function","function":{"name":"write","arguments":"{}"}}]});
    let result = json!({"role":"tool","tool_call_id":"c1","content":"done"});
    let session = format!("turn-state-{}", server.url);
    for (index, messages) in [
        vec![user.clone()],
        vec![user.clone(), call.clone(), result.clone()],
        vec![
            user.clone(),
            call,
            result,
            json!({"role":"assistant","content":"ok"}),
            user,
        ],
    ]
    .into_iter()
    .enumerate()
    {
        let result = exchange_with_keys(
            Endpoint {
                headers: &[],
                url: &server.url,
                token: &token,
                account_id: Some("acct"),
                model: "gpt-5.5",
            },
            &Chat { messages, ..chat() },
            Limits {
                timeout_secs: 5,
                interrupt: Arc::new(AtomicBool::new(false)),
            },
            &mut None,
            Some(&super::super::profiles::ModelProfile {
                provider: "chatgpt".into(),
                model: "gpt-5.5".into(),
                reasoning_effort: Some(super::super::profiles::ReasoningEffort::High),
                capabilities: super::super::profiles::ModelCapabilities {
                    reasoning: super::super::profiles::ReasoningApi::OpenaiResponses,
                    reasoning_efforts: vec![super::super::profiles::ReasoningEffort::High],
                    ..Default::default()
                },
                ..Default::default()
            }),
            &mut |_| true,
            CacheKeys {
                prompt_cache_key: None,
                session_key: Some(&session),
            },
        );
        // The fixture serves custom headers only with a JSON media type, which the first
        // exchange refuses after reading the turn state from the accepted status.
        assert_eq!(result.is_ok(), index > 0, "{index}: {result:?}");
    }
    let requests = server.requests();
    let head = |raw: &[u8]| String::from_utf8_lossy(raw).to_ascii_lowercase();
    let first = head(&requests[0]);
    assert!(
        first.contains("\r\nx-codex-routing-hint: model=gpt-5.5\r\n"),
        "{first}"
    );
    assert!(
        first.contains("\r\nx-openai-internal-codex-residency: eu\r\n"),
        "{first}"
    );
    assert!(
        first.contains("\"reasoning\":{\"effort\":\"high\",\"summary\":\"auto\"}"),
        "{first}"
    );
    assert!(!first.contains("x-codex-turn-state:"));
    assert!(head(&requests[1]).contains("\r\nx-codex-turn-state: turn-1\r\n"));
    assert!(!head(&requests[2]).contains("x-codex-turn-state:"));
}
/// The bytes the backend tokenizes, in order: instructions, tools, then each input item.
fn prompt_stream(body: &Value) -> String {
    let mut stream = format!("{}{}", body["instructions"], body["tools"]);
    for item in body["input"].as_array().unwrap() {
        stream.push_str(&item.to_string());
    }
    stream
}
#[test]
fn consecutive_codex_requests_extend_the_previous_prompt_byte_for_byte() {
    let mut c = chat();
    // Schemas whose keys are not in sorted order, as tool registries produce them.
    c.tools.push(json!({"type":"function","function":{"name":"bash","description":"run","parameters":{"type":"object","required":["command"],"properties":{"timeout":{"type":"integer"},"command":{"type":"string"}}}}}));
    c.tools.push(json!({"type":"function","function":{"name":"read","description":"read","parameters":{"type":"object","properties":{"path":{"type":"string"},"lines":{"type":"array","items":{"type":"integer"}}}}}}));
    let first = request_codex("account-model", &c, None).unwrap();
    let reasoning =
        json!({"type":"reasoning","id":"rs_1","summary":[],"encrypted_content":"opaque"});
    let reply = completed(&response(vec![reasoning, call()])).unwrap();
    c.messages.push(super::super::assistant_message(&reply));
    c.messages
        .push(json!({"role":"tool","tool_call_id":"call_write","content":"wrote marker"}));
    let second = request_codex("account-model", &c, None).unwrap();
    let text = json!({"type":"message","id":"msg_1","status":"completed","role":"assistant","content":[{"type":"output_text","text":"done","annotations":[]}]});
    c.messages.push(super::super::assistant_message(
        &completed(&response(vec![text])).unwrap(),
    ));
    c.messages
        .push(json!({"role":"user","content":"now check it"}));
    let third = request_codex("account-model", &c, None).unwrap();
    for (earlier, later) in [(&first, &second), (&second, &third)] {
        let (earlier, later) = (prompt_stream(earlier), prompt_stream(later));
        assert!(
            later.len() > earlier.len() && later.starts_with(&earlier),
            "request is not a byte-identical prefix of the next:\n{earlier}\n---\n{later}"
        );
    }
    // Everything else that selects the cache entry is unchanged across the turn.
    for key in [
        "model",
        "reasoning",
        "text",
        "tool_choice",
        "parallel_tool_calls",
        "store",
    ] {
        assert_eq!(first.get(key), third.get(key), "{key} changed");
    }
    // A resumed session serializes the same bytes as the live one (JSON round trip stands in
    // for session persistence, which storage covers).
    let mut resumed = chat();
    resumed
        .messages
        .extend(c.messages[chat().messages.len()..].iter().map(persisted));
    resumed.tools = c.tools.clone();
    assert_eq!(
        prompt_stream(&request_codex("account-model", &resumed, None).unwrap()),
        prompt_stream(&third)
    );
}
#[test]
fn tool_results_and_encrypted_reasoning_roundtrip_after_session_resume() {
    let reasoning = json!({"type":"reasoning","id":"reasoning_id","summary":[],"encrypted_content":"opaque-encrypted-evidence"});
    let reply = completed(&response(vec![reasoning.clone(), call()])).unwrap();
    let mut c = chat();
    c.messages.extend(
        [
            super::super::assistant_message(&reply),
            json!({"role":"tool","tool_call_id":"call_write","content":"wrote marker"}),
        ]
        .iter()
        .map(persisted),
    );
    let body = request("account-model", &c, None).unwrap();
    assert_eq!(body["input"][2], reasoning);
    assert_eq!(body["input"][3], call());
    assert_eq!(
        body["input"][4],
        json!({"type":"function_call_output","call_id":"call_write","output":"wrote marker"})
    );
    assert_eq!(reply.tool_calls[0].name, "write");
    assert_eq!(reply.prompt_tokens, Some(50));
    assert_eq!(reply.cached_prompt_tokens, Some(20));
    assert_eq!(reply.reasoning_tokens, Some(3));
}
#[test]
fn images_convert_to_responses_input_without_sending_bookkeeping() {
    for detail in ["auto", "low", "high", "original"] {
        let mut c = chat();
        c.messages[1] = json!({"role":"user","content":[{"type":"text","text":"look"},{"type":"image_url","image_url":{"url":"data:image/png;base64,AA==","detail":detail}}],"dial_evidence":{"secret":"never sent"}});
        let body = request("account-model", &c, None).unwrap();
        assert_eq!(body["input"][1]["content"][1]["type"], "input_image");
        assert_eq!(body["input"][1]["content"][1]["detail"], detail);
        assert!(!body.to_string().contains("never sent"));
    }
}
#[test]
fn empty_terminal_output_replays_finished_items_only_after_successful_completion() {
    let message = json!({"type":"message","id":"message_id","role":"assistant","status":"completed","content":[{"type":"output_text","text":"OK","annotations":[]}]});
    let events = vec![
        json!({"type":"response.output_item.added","output_index":0,"item":message}),
        json!({"type":"response.output_item.done","output_index":0,"item":message}),
        json!({"type":"response.output_item.added","output_index":1,"item":call()}),
        json!({"type":"response.output_item.done","output_index":1,"item":call()}),
    ];
    let mut accumulator = Accumulator::default();
    for event in &events {
        accumulator
            .feed(&event.to_string(), &mut |_| true, &mut |_| true)
            .unwrap();
    }
    assert!(
        accumulator.finish().is_err(),
        "done items alone cannot release tools"
    );
    let mut full = events.clone();
    full.push(json!({"type":"response.completed","response":response(vec![])}));
    let server = fake::serve(vec![Script::SseNoContentType(sse(full))]);
    let reply = exchange(
        Endpoint {
            headers: &[],
            url: &server.url,
            token: "fixture-token",
            account_id: None,
            model: "account-model",
        },
        &chat(),
        5,
        &mut None,
        Arc::new(AtomicBool::new(false)),
        None,
        &mut |_| true,
    )
    .unwrap();
    assert_eq!(reply.text, "OK");
    assert_eq!(reply.tool_calls.len(), 1);
    assert_eq!(reply.provider_content.len(), 2);
    server.requests();
    let mut failed = events;
    failed.push(json!({"type":"response.failed","response":{"error":{"code":"subscription_sharing_usage_unavailable"}}}));
    let server = fake::serve(vec![Script::SseNoContentType(sse(failed))]);
    assert!(
        exchange(
            Endpoint {
                headers: &[],
                url: &server.url,
                token: "fixture-token",
                account_id: None,
                model: "account-model"
            },
            &chat(),
            5,
            &mut None,
            Arc::new(AtomicBool::new(false)),
            None,
            &mut |_| true
        )
        .is_err()
    );
    server.requests();
    let server = fake::serve(vec![Script::Sse(sse(vec![
        json!({"type":"response.output_item.added","output_index":0,"item":call()}),
        json!({"type":"response.completed","response":response(vec![])}),
    ]))]);
    assert!(
        exchange(
            Endpoint {
                headers: &[],
                url: &server.url,
                token: "fixture-token",
                account_id: None,
                model: "account-model"
            },
            &chat(),
            5,
            &mut None,
            Arc::new(AtomicBool::new(false)),
            None,
            &mut |_| true
        )
        .is_err()
    );
    server.requests();
}
#[test]
fn valid_responses_streams_can_omit_content_type_but_json_cannot_release_tools() {
    let payload = sse(vec![
        json!({"type":"response.completed","response":response(vec![call()])}),
    ]);
    let server = fake::serve(vec![Script::SseNoContentType(payload)]);
    let reply = exchange(
        Endpoint {
            headers: &[],
            url: &server.url,
            token: "fixture-token",
            account_id: None,
            model: "account-model",
        },
        &chat(),
        5,
        &mut None,
        Arc::new(AtomicBool::new(false)),
        None,
        &mut |_| true,
    )
    .unwrap();
    assert_eq!(reply.tool_calls.len(), 1);
    server.requests();
    let server = fake::serve(vec![Script::SseNoContentType(
        response(vec![call()]).to_string(),
    )]);
    assert!(
        exchange(
            Endpoint {
                headers: &[],
                url: &server.url,
                token: "fixture-token",
                account_id: None,
                model: "account-model"
            },
            &chat(),
            5,
            &mut None,
            Arc::new(AtomicBool::new(false)),
            None,
            &mut |_| true
        )
        .is_err()
    );
    server.requests();
}
#[test]
fn completed_stream_yields_tools_and_partial_stream_never_does() {
    let events = vec![
        json!({"type":"response.output_item.added","output_index":0,"item":call()}),
        json!({"type":"response.function_call_arguments.delta","output_index":0,"delta":"{\"path\":"}),
    ];
    let mut accumulator = Accumulator::default();
    let mut seen = Vec::new();
    for event in &events {
        accumulator
            .feed(&event.to_string(), &mut |_| true, &mut |e| {
                seen.push(e.clone());
                true
            })
            .unwrap();
    }
    assert!(accumulator.finish().is_err());
    // Opening the call ends reasoning before any of its arguments arrive.
    assert_eq!(seen[0], StreamEvent::ReasoningEnded);
    assert_eq!(seen[1], StreamEvent::Activity);
    assert!(matches!(&seen[2], StreamEvent::ToolArguments { name, .. } if name == "write"));
    let mut events = events;
    events.push(json!({"type":"response.completed","response":response(vec![call()])}));
    let server = fake::serve(vec![Script::Sse(sse(events))]);
    let reply = exchange(
        Endpoint {
            headers: &[],
            url: &server.url,
            token: "test-access",
            account_id: None,
            model: "account-model",
        },
        &chat(),
        5,
        &mut None,
        Arc::new(AtomicBool::new(false)),
        None,
        &mut |_| true,
    )
    .unwrap();
    assert_eq!(reply.tool_calls.len(), 1);
    assert_eq!(reply.tool_calls[0].arguments["path"], "marker.txt");
    let requests = server.requests();
    assert_eq!(
        fake::header(&requests[0], "authorization").as_deref(),
        Some("Bearer test-access")
    );
    let body = fake::body(&requests[0]);
    assert_eq!(body["store"], false);
}
#[test]
fn token_limit_discards_unfinished_calls_before_parsing_or_replay() {
    let message = json!({"type":"message","role":"assistant","status":"incomplete","content":[{"type":"output_text","text":"Partial answer"}]});
    let partial = json!({"type":"function_call","status":"incomplete","arguments":"{\"path\":"});
    let mut output = response(vec![message, call(), partial]);
    output["status"] = json!("incomplete");
    output["incomplete_details"] = json!({"reason":"max_output_tokens"});
    let mut acc = Accumulator::default();
    let terminal = json!({"type":"response.incomplete","response":output});
    assert!(
        acc.feed(&terminal.to_string(), &mut |_| true, &mut |_| true)
            .unwrap()
    );
    let reply = acc.finish().unwrap();
    assert_eq!(reply.finish_reason, "length");
    assert_eq!(reply.text, "Partial answer");
    assert_eq!(reply.completion_tokens, Some(12));
    assert!(reply.tool_calls.is_empty());
    assert!(
        reply
            .provider_content
            .iter()
            .all(|item| item["item"]["type"] != "function_call")
    );
}

#[test]
fn completed_refusal_is_not_an_answer_or_a_replayable_call() {
    let refusal = json!({"type":"message","role":"assistant","content":[{"type":"refusal","refusal":"Cannot assist."}]});
    for items in [
        vec![refusal.clone()],
        vec![call(), refusal.clone()],
        vec![refusal, call()],
    ] {
        let reply = completed(&response(items)).unwrap();
        assert!(reply.refusal_message().is_some());
        assert_eq!(reply.text, "Cannot assist.");
        assert!(reply.tool_calls.is_empty());
        assert!(
            reply
                .provider_content
                .iter()
                .all(|p| p["item"]["type"] != "function_call")
        );
    }
}

#[test]
fn token_limit_after_argumentless_done_waits_for_terminal_status() {
    let mut item = call();
    item.as_object_mut().unwrap().remove("arguments");
    for truncated in [true, false] {
        let mut acc = Accumulator::default();
        for kind in ["response.output_item.added", "response.output_item.done"] {
            let event = json!({"type":kind,"output_index":0,"item":item});
            assert!(
                !acc.feed_event(&event, &mut |_| true, &mut |e| {
                    assert!(!matches!(e, StreamEvent::ToolCallComplete { .. }));
                    true
                })
                .unwrap()
            );
        }
        if truncated {
            let mut output = response(vec![]);
            output["status"] = json!("incomplete");
            output["incomplete_details"] = json!({"reason":"max_output_tokens"});
            assert!(
                acc.feed_event(
                    &json!({"type":"response.incomplete","response":output}),
                    &mut |_| true,
                    &mut |_| true
                )
                .unwrap()
            );
            let reply = acc.finish().unwrap();
            assert_eq!(reply.finish_reason, "length");
            assert_eq!(reply.completion_tokens, Some(12));
            assert!(reply.tool_calls.is_empty() && reply.provider_content.is_empty());
        } else {
            let terminal = json!({"type":"response.completed","response":response(vec![call()])});
            assert!(
                acc.feed_event(&terminal, &mut |_| true, &mut |_| true)
                    .is_err()
            );
        }
    }
}

#[test]
fn nonempty_refusal_deltas_are_reply_progress() {
    assert!(advances_reply_event(
        &json!({"type":"response.refusal.delta","delta":"I cannot"})
    ));
    assert!(!advances_reply_event(
        &json!({"type":"response.refusal.delta","delta":""})
    ));
}

#[test]
fn late_usage_limit_failures_and_incomplete_responses_do_not_release_calls() {
    for terminal in [
        json!({"type":"response.failed","response":{"error":{"code":"subscription_sharing_usage_limit_exceeded","message":"secret prompt"}}}),
        json!({"type":"response.incomplete","response":{"status":"incomplete","output":[call()]}}),
    ] {
        let server = fake::serve(vec![Script::Sse(sse(vec![
            json!({"type":"response.output_item.added","output_index":0,"item":call()}),
            terminal,
        ]))]);
        let err = exchange(
            Endpoint {
                headers: &[],
                url: &server.url,
                token: "test-access",
                account_id: None,
                model: "account-model",
            },
            &chat(),
            5,
            &mut None,
            Arc::new(AtomicBool::new(false)),
            None,
            &mut |_| true,
        )
        .unwrap_err();
        assert!(!err.to_string().contains("secret prompt"));
        server.requests();
    }
}
#[test]
fn failed_events_expose_only_safe_diagnostic_identifiers() {
    for (terminal, expected) in [
        (
            json!({"type":"response.failed","response":{"error":{"code":"model_not_found","message":"private prompt"}}}),
            "code: model_not_found",
        ),
        (
            json!({"type":"response.incomplete","response":{"incomplete_details":{"reason":"content_filter"},"error":{"message":"private prompt"}}}),
            "reason: content_filter",
        ),
    ] {
        let mut accumulator = Accumulator::default();
        let err = accumulator
            .feed(&terminal.to_string(), &mut |_| true, &mut |_| true)
            .unwrap_err()
            .to_string();
        assert!(err.contains(expected), "{err}");
        assert!(!err.contains("private prompt"), "{err}");
        assert_eq!(
            err.contains("choose another model"),
            expected == "code: model_not_found",
            "{err}"
        );
    }
}

#[test]
fn nested_stream_errors_preserve_classification_without_releasing_calls() {
    use super::super::errors::{ErrorClass, classify};
    for (code, expected) in [
        ("server_error", ErrorClass::Transient),
        (
            "rate_limit_exceeded",
            ErrorClass::RateLimited { retry_after: None },
        ),
        ("invalid_api_key", ErrorClass::Auth),
        (
            "subscription_sharing_usage_limit_exceeded",
            ErrorClass::QuotaExhausted { reset_at: None },
        ),
        // Unrecognized provider codes are retried within the bounded budget, never surfaced raw.
        ("private prompt", ErrorClass::Transient),
    ] {
        let mut accumulator = Accumulator::default();
        accumulator
            .feed(
                &json!({"type":"response.output_item.added","output_index":0,"item":call()})
                    .to_string(),
                &mut |_| true,
                &mut |_| true,
            )
            .unwrap();
        let err = accumulator
            .feed(
                &json!({"type":"error","code":null,"error":{"code":code,"message":"private prompt"}}).to_string(),
                &mut |_| true,
                &mut |_| true,
            )
            .unwrap_err();
        assert_eq!(classify(&err), expected, "{err}");
        assert!(!err.to_string().contains("private prompt"));
        assert!(accumulator.finish().is_err());
    }
}

#[test]
fn unclassified_incomplete_responses_are_not_retried() {
    use super::super::errors::{ErrorClass, classify};
    let mut accumulator = Accumulator::default();
    let err = accumulator
        .feed(
            &json!({"type":"response.incomplete","response":{"incomplete_details":{"reason":"other"}}}).to_string(),
            &mut |_| true,
            &mut |_| true,
        )
        .unwrap_err();
    assert!(err.to_string().contains("unclassified_failure"), "{err}");
    assert_eq!(classify(&err), ErrorClass::Fatal);
}

#[test]
fn stream_callbacks_and_transport_are_cancellable() {
    let server = fake::serve(vec![Script::Sse(sse(vec![
        json!({"type":"response.output_text.delta","delta":"hello"}),
        json!({"type":"response.completed","response":response(vec![])}),
    ]))]);
    let mut callback = |_: &str| false;
    assert!(
        exchange(
            Endpoint {
                headers: &[],
                url: &server.url,
                token: "test-access",
                account_id: None,
                model: "account-model"
            },
            &chat(),
            5,
            &mut Some(&mut callback),
            Arc::new(AtomicBool::new(false)),
            None,
            &mut |_| true
        )
        .unwrap_err()
        .downcast_ref::<Interrupted>()
        .is_some()
    );
    server.requests();
    let server = fake::serve(vec![Script::Stall {
        silence: std::time::Duration::from_millis(300),
    }]);
    let interrupt = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&interrupt);
    let start = std::time::Instant::now();
    let job = std::thread::spawn(move || {
        exchange(
            Endpoint {
                headers: &[],
                url: &server.url,
                token: "test-access",
                account_id: None,
                model: "account-model",
            },
            &chat(),
            5,
            &mut None,
            interrupt,
            None,
            &mut |_| true,
        )
    });
    std::thread::sleep(std::time::Duration::from_millis(50));
    flag.store(true, std::sync::atomic::Ordering::SeqCst);
    assert!(job.join().unwrap().is_err());
    assert!(start.elapsed() < std::time::Duration::from_millis(250));
}

fn reasoning_exchange(
    script: Script,
    interrupt: Arc<AtomicBool>,
) -> (Result<Reply>, std::time::Instant, Vec<Vec<u8>>) {
    use super::super::profiles::{ModelCapabilities, ModelProfile, ReasoningApi, ReasoningEffort};
    let profile = ModelProfile {
        provider: "chatgpt".into(),
        model: "account-model".into(),
        reasoning_effort: Some(ReasoningEffort::High),
        capabilities: ModelCapabilities {
            reasoning: ReasoningApi::OpenaiResponses,
            reasoning_efforts: vec![ReasoningEffort::High],
            ..Default::default()
        },
        ..Default::default()
    };
    let server = fake::serve(vec![script]);
    let reply = exchange(
        Endpoint {
            headers: &[],
            url: &server.url,
            token: "test-access",
            account_id: None,
            model: "account-model",
        },
        &chat(),
        1,
        &mut None,
        interrupt,
        Some(&profile),
        &mut |_| true,
    );
    // Taken before the fake server finishes its script, which may outlast the call.
    let returned = std::time::Instant::now();
    (reply, returned, server.requests())
}

fn reasoning_started() -> String {
    sse(vec![
        json!({"type":"response.created","response":{"id":"resp","status":"in_progress"}}),
        json!({"type":"response.output_item.added","output_index":0,"item":{"type":"reasoning","id":"rs","summary":[]}}),
    ])
}

fn reasoned_answer() -> String {
    let message = json!({"type":"message","id":"msg","role":"assistant","status":"completed","content":[{"type":"output_text","text":"ok"}]});
    sse(vec![
        json!({"type":"response.output_item.added","output_index":1,"item":{"type":"message","id":"msg","role":"assistant","status":"in_progress","content":[]}}),
        json!({"type":"response.output_text.delta","delta":"ok"}),
        json!({"type":"response.completed","response":response(vec![message])}),
    ])
}

#[test]
fn silent_responses_reasoning_waits_for_reasoning_patience_only() {
    // Test limits: 200 ms idle (timeout 1 under the seam), 1200 ms reasoning.
    Patience::with_test_idle_limit(std::time::Duration::from_millis(200));
    Patience::with_test_reasoning_limit(std::time::Duration::from_millis(1200));
    let answered = sse(vec![
        json!({"type":"response.output_item.added","output_index":0,"item":{"type":"message","id":"msg","role":"assistant","status":"in_progress","content":[]}}),
        json!({"type":"response.output_text.delta","delta":"partial"}),
    ]);
    // (label, first piece, silence, completes)
    for (label, first, silence, completes) in [
        ("reasoning outlives idle", reasoning_started(), 600, true),
        (
            "silence beyond reasoning patience",
            reasoning_started(),
            2500,
            false,
        ),
        ("silence after answer content", answered, 600, false),
    ] {
        let (reply, _, requests) = reasoning_exchange(
            Script::SseSlow {
                pieces: vec![first, reasoned_answer()],
                pause: std::time::Duration::from_millis(silence),
            },
            Arc::new(AtomicBool::new(false)),
        );
        assert_eq!(requests.len(), 1, "{label}");
        if completes {
            assert_eq!(reply.unwrap().text, "ok", "{label}");
        } else {
            let error = reply.unwrap_err();
            assert!(
                error
                    .downcast_ref::<super::super::stream::IncompleteStream>()
                    .is_some(),
                "{label}: {error:#}"
            );
        }
    }
}

#[test]
fn stop_during_silent_responses_reasoning_returns_promptly() {
    // The production reasoning patience (minutes) holds the stream; only Stop ends it.
    Patience::with_test_idle_limit(std::time::Duration::from_millis(200));
    let interrupt = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&interrupt);
    let trigger = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(600));
        flag.store(true, std::sync::atomic::Ordering::SeqCst);
        std::time::Instant::now()
    });
    let (reply, returned, requests) = reasoning_exchange(
        Script::SseSlow {
            pieces: vec![reasoning_started(), reasoned_answer()],
            pause: std::time::Duration::from_secs(3),
        },
        interrupt,
    );
    let stopped = returned.duration_since(trigger.join().unwrap());
    let error = reply.unwrap_err();
    assert!(
        error.downcast_ref::<Interrupted>().is_some() || error.to_string().contains("interrupted"),
        "silent reasoning must not time out before Stop: {error:#}"
    );
    assert!(
        stopped < std::time::Duration::from_millis(500),
        "{stopped:?}"
    );
    assert_eq!(requests.len(), 1);
}
#[test]
fn malformed_arguments_reach_the_existing_repair_path_but_unfinished_calls_fail() {
    let mut invalid = call();
    invalid["arguments"] = json!("{broken");
    assert!(
        completed(&response(vec![invalid.clone()]))
            .unwrap()
            .tool_calls[0]
            .malformed_arguments
    );
    invalid["status"] = json!("in_progress");
    assert!(completed(&response(vec![invalid])).is_err());
    let mut foreign = call();
    foreign["namespace"] = json!("other-app");
    assert!(completed(&response(vec![foreign])).is_err());
    assert!(completed(&response(vec![call(), call()])).is_err());
}
#[test]
fn auth_errors_and_redirects_cannot_leak_tokens_to_a_new_origin() {
    let server = fake::serve(vec![
        fake::json(401, &json!({"detail":"test-access"})),
        Script::HttpHeaders {
            status: 307,
            headers: vec![("Location", "https://evil.example".into())],
            body: vec![],
        },
    ]);
    for _ in 0..2 {
        let err = exchange(
            Endpoint {
                headers: &[],
                url: &server.url,
                token: "test-access",
                account_id: None,
                model: "account-model",
            },
            &chat(),
            5,
            &mut None,
            Arc::new(AtomicBool::new(false)),
            None,
            &mut |_| true,
        )
        .unwrap_err();
        assert!(!err.to_string().contains("test-access"));
    }
    assert_eq!(server.requests().len(), 2);
}

fn cache_profile(
    prompt_cache: Option<bool>,
    cache_retention: super::super::profiles::CacheRetention,
    declared: bool,
) -> super::super::profiles::ModelProfile {
    use super::super::profiles::{ModelCapabilities, ModelProfile};
    ModelProfile {
        provider: "openai".into(),
        model: "gpt-5.6".into(),
        prompt_cache,
        cache_retention,
        capabilities: ModelCapabilities {
            prompt_cache: declared,
            ..Default::default()
        },
        ..Default::default()
    }
}
#[test]
fn explicit_prompt_cache_marks_latest_stable_user_turn_in_multi_turn_history() {
    use super::super::profiles::CacheRetention;
    let mut turns = chat();
    turns.messages = vec![
        json!({"role":"system","content":"system guidance"}),
        json!({"role":"user","content":"write marker"}),
        json!({"role":"assistant","content":"wrote marker.txt"}),
        json!({"role":"user","content":"now verify"}),
    ];
    let profile = cache_profile(Some(true), CacheRetention::Auto, true);
    let mut body = request_api("gpt-5.6", &turns, Some(&profile)).unwrap();
    apply_api_prompt_cache(
        &mut body,
        Some(&profile),
        "https://api.openai.com/v1/responses",
    );
    assert_eq!(
        body["prompt_cache_options"],
        json!({"mode":"explicit","ttl":"30m"})
    );
    assert_eq!(
        body["input"][1]["content"],
        json!([{
            "type": "input_text",
            "text": "write marker",
            "prompt_cache_breakpoint": {"mode": "explicit"}
        }])
    );
    assert_eq!(body["input"][2]["content"], "wrote marker.txt");
    assert_eq!(body["input"][3]["content"], "now verify");
    assert_eq!(
        body.to_string().matches("prompt_cache_breakpoint").count(),
        1
    );
    assert!(body.get("prompt_cache_retention").is_none());
}
#[test]
fn explicit_prompt_cache_wraps_instruction_when_it_is_the_only_stable_item() {
    use super::super::profiles::CacheRetention;
    let profile = cache_profile(Some(true), CacheRetention::Auto, true);
    let mut body = request_api("gpt-5.6", &chat(), Some(&profile)).unwrap();
    apply_api_prompt_cache(
        &mut body,
        Some(&profile),
        "https://api.openai.com/v1/responses",
    );
    assert_eq!(body["input"][0]["role"], "developer");
    assert_eq!(
        body["input"][0]["content"],
        json!([{
            "type": "input_text",
            "text": "system guidance",
            "prompt_cache_breakpoint": {"mode": "explicit"}
        }])
    );
    assert_eq!(body["input"][1]["content"], "write marker");
    assert_eq!(
        body.to_string().matches("prompt_cache_breakpoint").count(),
        1
    );
}

#[test]
fn codex_and_openai_routes_send_prompt_cache_key_unless_profile_opts_out() {
    use super::super::profiles::CacheRetention;
    const CODEX: &str = "https://chatgpt.com/backend-api/codex/responses";
    const OPENAI: &str = "https://api.openai.com/v1/responses";
    const OTHER: &str = "https://responses.example.com/v1/responses";
    assert!(sends_prompt_cache_key(None, true, CODEX));
    let undeclared = cache_profile(None, CacheRetention::Auto, false);
    assert!(sends_prompt_cache_key(Some(&undeclared), true, CODEX));
    let opted_out = cache_profile(Some(false), CacheRetention::Auto, true);
    assert!(!sends_prompt_cache_key(Some(&opted_out), true, CODEX));
    // The OpenAI API takes the routing hint without a declared profile.
    assert!(sends_prompt_cache_key(None, false, OPENAI));
    assert!(sends_prompt_cache_key(Some(&undeclared), false, OPENAI));
    assert!(!sends_prompt_cache_key(Some(&opted_out), false, OPENAI));
    // Other API-key hosts keep the declared-capability gate.
    assert!(!sends_prompt_cache_key(None, false, OTHER));
    assert!(!sends_prompt_cache_key(Some(&undeclared), false, OTHER));
    let declared = cache_profile(None, CacheRetention::Auto, true);
    assert!(sends_prompt_cache_key(Some(&declared), false, OTHER));
}

#[test]
fn prompt_cache_false_adds_no_breakpoints_options_or_retention() {
    use super::super::profiles::CacheRetention;
    let profile = cache_profile(Some(false), CacheRetention::Auto, true);
    let mut body = request_api("gpt-5.6", &chat(), Some(&profile)).unwrap();
    body["prompt_cache_key"] = json!("key");
    apply_api_prompt_cache(
        &mut body,
        Some(&profile),
        "https://api.openai.com/v1/responses",
    );
    assert!(body.get("prompt_cache_options").is_none());
    assert!(body.get("prompt_cache_retention").is_none());
    assert!(!body.to_string().contains("prompt_cache_breakpoint"));
    assert_eq!(body["prompt_cache_key"], "key");
}
#[test]
fn long_retention_sends_24h_only_for_keyed_official_openai() {
    use super::super::profiles::CacheRetention;
    let profile = cache_profile(None, CacheRetention::Long, true);
    let keyed = |url: &str| {
        let mut body = request_api("gpt-5.6", &chat(), Some(&profile)).unwrap();
        body["prompt_cache_key"] = json!("key");
        apply_api_prompt_cache(&mut body, Some(&profile), url);
        body
    };
    assert_eq!(
        keyed("https://api.openai.com/v1/responses")["prompt_cache_retention"],
        "24h"
    );
    assert!(
        keyed("https://proxy.example.com/v1/responses")
            .get("prompt_cache_retention")
            .is_none()
    );
    let mut unkeyed = request_api("gpt-5.6", &chat(), Some(&profile)).unwrap();
    apply_api_prompt_cache(
        &mut unkeyed,
        Some(&profile),
        "https://api.openai.com/v1/responses",
    );
    assert!(unkeyed.get("prompt_cache_retention").is_none());
    assert!(unkeyed.get("prompt_cache_options").is_none());
    let auto = cache_profile(None, CacheRetention::Auto, true);
    let mut auto_body = request_api("gpt-5.6", &chat(), Some(&auto)).unwrap();
    auto_body["prompt_cache_key"] = json!("key");
    apply_api_prompt_cache(
        &mut auto_body,
        Some(&auto),
        "https://api.openai.com/v1/responses",
    );
    assert!(auto_body.get("prompt_cache_retention").is_none());
}
#[test]
fn long_retention_is_rejected_on_subscription_and_without_declared_caching() {
    use super::super::profiles::CacheRetention;
    let declared = cache_profile(None, CacheRetention::Long, true);
    assert!(request_api("gpt-5.6", &chat(), Some(&declared)).is_ok());
    assert!(request("gpt-5.6", &chat(), Some(&declared)).is_err());
    let disabled = cache_profile(Some(false), CacheRetention::Long, true);
    assert!(request_api("gpt-5.6", &chat(), Some(&disabled)).is_err());
    let undeclared = cache_profile(None, CacheRetention::Long, false);
    assert!(request_api("gpt-5.6", &chat(), Some(&undeclared)).is_err());
}

fn persisted(message: &Value) -> Value {
    serde_json::from_str(&message.to_string()).unwrap()
}

#[test]
fn image_turn_releases_only_a_completed_image_after_terminal_success() {
    let item = json!({"type":"image_generation_call", "id":"img", "status":"completed", "result":"aW1hZ2U="});
    let response = response(vec![item.clone()]);
    assert!(
        completed(&response).is_err(),
        "ordinary chat must not accept unrequested image output"
    );
    let mut collector = Accumulator {
        image_generation: true,
        ..Default::default()
    };
    for event in [
        json!({"type":"response.output_item.added", "output_index":0, "item":{"type":"image_generation_call", "id":"img"}}),
        json!({"type":"response.output_item.done", "output_index":0, "item":item}),
    ] {
        assert!(
            !collector
                .feed(&event.to_string(), &mut |_| true, &mut |_| true)
                .unwrap()
        );
    }
    assert!(collector.result.is_none());
    assert!(collector.feed(&json!({"type":"response.completed", "response":{"status":"completed","output":[]}}).to_string(), &mut |_| true, &mut |_| true).unwrap());
    assert_eq!(
        collector.finish().unwrap().provider_content.last().unwrap()["item"]["result"],
        "aW1hZ2U="
    );
    for response in [
        json!({"status":"completed", "output":[]}),
        json!({"status":"incomplete", "output":[{"type":"image_generation_call","status":"completed","result":"abc"}]}),
        json!({"status":"completed", "output":[{"type":"image_generation_call","status":"in_progress","result":"abc"}]}),
    ] {
        assert!(completed_image(&response).is_err(), "{response}");
    }
}

#[test]
fn image_stream_accepts_large_inline_images_but_never_partial_or_failed_turns() {
    let encoded = "a".repeat(1024 * 1024 + 100);
    let image = json!({"type":"image_generation_call","status":"completed","result":encoded});
    let terminal = json!({"type":"response.completed","response":response(vec![image.clone()])});
    let server = fake::serve(vec![Script::Sse(sse(vec![terminal]))]);
    let output = generate_image(
        Endpoint {
            url: &server.url,
            token: "fixture-token",
            account_id: None,
            model: "selected",
            headers: &[],
        },
        &json!({"model":"selected","stream":true}),
        5,
    )
    .unwrap();
    assert_eq!(output, vec![encoded.clone()]);
    server.requests();
    for terminal in [
        json!({"type":"response.incomplete","response":{"status":"incomplete","incomplete_details":{"reason":"max_output_tokens"},"output":[image.clone()]}}),
        json!({"type":"response.failed","response":{"status":"failed","error":{"message":"failed"}}}),
    ] {
        let server = fake::serve(vec![Script::Sse(sse(vec![terminal]))]);
        assert!(
            generate_image(
                Endpoint {
                    url: &server.url,
                    token: "fixture-token",
                    account_id: None,
                    model: "selected",
                    headers: &[]
                },
                &json!({"model":"selected","stream":true}),
                5
            )
            .is_err()
        );
        server.requests();
    }
}

#[test]
fn image_stream_returns_every_completed_image_in_order() {
    let first = json!({"type":"image_generation_call","status":"completed","result":"Zmlyc3Q="});
    let second = json!({"type":"image_generation_call","status":"completed","result":"c2Vjb25k"});
    let terminal =
        json!({"type":"response.completed","response":response(vec![first, second.clone()])});
    let server = fake::serve(vec![Script::Sse(sse(vec![terminal]))]);
    let endpoint = Endpoint {
        url: &server.url,
        token: "fixture-token",
        account_id: None,
        model: "selected",
        headers: &[],
    };
    let output = generate_image(endpoint, &json!({"model":"selected","stream":true}), 5).unwrap();
    assert_eq!(output, vec!["Zmlyc3Q=".to_owned(), "c2Vjb25k".to_owned()]);
    server.requests();
    // One unfinished image still refuses the whole turn: no partial previews are released.
    let unfinished = json!({"type":"image_generation_call","status":"in_progress","result":"YQ=="});
    assert!(completed_image(&response(vec![second, unfinished])).is_err());
}

#[test]
fn done_only_call_signals_completion_before_response_and_honors_cancellation() {
    for cancel in [false, true] {
        let mut acc = Accumulator::default();
        acc.feed(
            &json!({"type":"response.output_item.added","output_index":0,"item":call()})
                .to_string(),
            &mut |_| true,
            &mut |_| true,
        )
        .unwrap();
        let mut seen = Vec::new();
        let result = acc.feed(
            &json!({"type":"response.output_item.done","output_index":0,"item":call()}).to_string(),
            &mut |_| true,
            &mut |e| {
                seen.push(e.clone());
                !cancel
            },
        );
        assert_eq!(result.is_err(), cancel);
        assert!(
            matches!(&seen[0], StreamEvent::ToolCallComplete { index:0, name, arguments, .. }
            if name == "write" && arguments == call()["arguments"].as_str().unwrap())
        );
        assert!(acc.finish().is_err());
    }
}

#[test]
fn forced_tool_choice_none_keeps_responses_tool_namespace_and_input() {
    use super::super::profiles::{ModelCapabilities, ModelProfile};
    let mut profile = ModelProfile {
        provider: "openai".into(),
        model: "gpt-x".into(),
        capabilities: ModelCapabilities {
            parallel_tool_calls: Some(true),
            ..Default::default()
        },
        ..Default::default()
    };
    let normal = request("gpt-x", &chat(), Some(&profile)).unwrap();
    assert_eq!(normal["parallel_tool_calls"], serde_json::json!(true));
    profile.force_tool_choice_none = true;
    let handoff = request("gpt-x", &chat(), Some(&profile)).unwrap();
    assert_eq!(handoff["tool_choice"], "none");
    assert!(handoff.get("parallel_tool_calls").is_none());
    for key in ["model", "tools", "input", "store", "stream"] {
        assert_eq!(handoff[key], normal[key], "{key} changed");
    }
}

#[test]
fn a_rotated_credential_replays_earlier_turns_portably_instead_of_refusing() {
    let endpoint = |token| Endpoint {
        headers: &[],
        url: "https://api.example.test/v1/responses",
        token,
        account_id: None,
        model: "gpt",
    };
    let (old_scope, _) = validate_history(endpoint("old-token"), &chat()).unwrap();
    let mut history = chat();
    history.messages.push(json!({
        "role":"assistant","content":"done",
        "dial_provider_content":[{"type":"dial_response_item","scope":old_scope,
            "item":{"type":"reasoning","encrypted_content":"opaque-old-account"}}]
    }));
    // Same credential: native items replay untouched.
    let (_, same) = validate_history(endpoint("old-token"), &history).unwrap();
    assert!(matches!(same, std::borrow::Cow::Borrowed(_)));
    // A refreshed token or rotated pooled key: the request still goes out, without the foreign
    // encrypted item, and the assistant turn keeps its portable text.
    let (new_scope, portable) = validate_history(endpoint("new-token"), &history).unwrap();
    assert_ne!(new_scope, old_scope);
    let body = request_api("gpt", &portable, None).unwrap();
    let text = body["input"].to_string();
    assert!(!text.contains("opaque-old-account"), "{text}");
    assert!(text.contains("done"), "{text}");
}

#[test]
fn streamed_context_overflow_and_plan_limits_are_not_retried_as_transient() {
    use super::super::errors::ErrorClass;
    let failure = |code| TerminalFailure {
        kind: "response.failed",
        code,
        details: Vec::new(),
    };
    assert_eq!(
        failure("context_length_exceeded").class(),
        ErrorClass::ContextOverflow
    );
    assert!(!failure("context_length_exceeded").retryable());
    for code in ["usage_not_included", "usage_limit_reached"] {
        assert!(matches!(
            failure(code).class(),
            ErrorClass::QuotaExhausted { .. }
        ));
    }
    assert_eq!(
        failure("unclassified_failure").class(),
        ErrorClass::Transient
    );
}

#[test]
fn every_stream_reader_classifies_plan_limits_as_quota_not_transient() {
    use super::super::errors::ErrorClass;
    // The compaction stream passes no incomplete reason; it must still know the plan codes.
    for code in [
        "subscription_sharing_usage_limit_exceeded",
        "subscription_sharing_usage_unavailable",
        "usage_limit_reached",
    ] {
        for reason in ["", "other"] {
            let event = json!({"type": "response.failed", "response": {"error": {"code": code}}});
            let failure = TerminalFailure::from_event("response.failed", &event, reason);
            assert!(
                matches!(failure.class(), ErrorClass::QuotaExhausted { .. }),
                "{code}"
            );
            assert!(!failure.retryable(), "{code}");
        }
    }
}

#[test]
fn a_plan_limit_named_only_by_its_error_type_is_not_retried() {
    use super::super::errors::ErrorClass;
    let error = json!({"type": "usage_limit_reached", "message": "private"});
    for event in [
        json!({"type": "error", "error": error}),
        json!({"type": "error", "error": {"type": "usage_limit_reached", "code": null}}),
        json!({"type": "response.failed", "response": {"error": error}}),
    ] {
        let failure = TerminalFailure::from_event(event["type"].as_str().unwrap(), &event, "");
        assert!(
            matches!(failure.class(), ErrorClass::QuotaExhausted { .. }),
            "{event}"
        );
        assert!(!failure.retryable(), "{event}");
        let text = failure.to_string();
        assert!(text.contains("usage limit is reached") && !text.contains("private"));
    }
    // A code the provider did send still decides, even when Dial does not know it.
    let event = json!({"type": "error", "error": {"code": "engine_overloaded_v2", "type": "usage_limit_reached"}});
    assert_eq!(
        TerminalFailure::from_event("error", &event, "").class(),
        ErrorClass::Transient
    );
}

#[test]
fn encrypted_responses_rejection_requires_an_exact_stream_error_code() {
    for (code, rejected) in [
        ("invalid_encrypted_content", true),
        ("invalid_request_error", false),
        ("", false),
    ] {
        let event = json!({"type": "response.failed", "response": {"error": {
            "code": code, "message": "invalid_encrypted_content"
        }}});
        let failure = TerminalFailure::from_event("response.failed", &event, "");
        if rejected {
            assert!(!failure.retryable());
        }
        let error = anyhow::Error::new(failure).context("stream failed");
        assert_eq!(
            super::super::rejects_encrypted_responses_input(&error),
            rejected
        );
    }
}

#[test]
fn unrecognized_codes_name_the_provider_code_but_never_unsafe_text() {
    use super::super::errors::ErrorClass;
    let error = |error: Value| json!({"type": "error", "error": error});
    let failure =
        TerminalFailure::from_event("error", &error(json!({"code": "engine_overloaded_v2"})), "");
    let text = failure.to_string();
    assert!(
        text.contains("code: unclassified_failure, provider code: engine_overloaded_v2"),
        "{text}"
    );
    // An unknown fault without a rejected parameter still looks transient.
    assert_eq!(failure.class(), ErrorClass::Transient);
    // The stats label stays a fixed identifier.
    assert_eq!(failure.kind_label(), "error:unclassified_failure");

    let text = TerminalFailure::from_event("error", &error(json!({})), "").to_string();
    assert!(text.contains("no provider code"), "{text}");

    for unsafe_code in ["has space", "quote\"s", &"x".repeat(65)] {
        let event = error(json!({"code": unsafe_code, "param": unsafe_code, "type": unsafe_code}));
        let text = TerminalFailure::from_event("error", &event, "").to_string();
        assert!(!text.contains(unsafe_code), "{text}");
        assert!(text.contains("no provider code"), "{text}");
    }

    let event = json!({"type": "response.incomplete", "response": {"incomplete_details": {"reason": "other"}}});
    let text = TerminalFailure::from_event("response.incomplete", &event, "other").to_string();
    assert!(
        text.contains("reason: unclassified_failure, provider reason: other"),
        "{text}"
    );
}

#[test]
fn a_rejected_reasoning_effort_is_named_and_not_retried() {
    use super::super::errors::{ErrorClass, classify};
    for event in [
        json!({"type": "error", "error": {"type": "invalid_request_error", "code": "unsupported_value", "param": "reasoning.effort", "message": "private prompt"}}),
        json!({"type": "error", "error": {"param": "reasoning.effort", "message": "private prompt"}}),
        json!({"type": "response.failed", "response": {"error": {"code": "", "param": "reasoning", "message": "private prompt"}}}),
    ] {
        let err = Accumulator::default()
            .feed(&event.to_string(), &mut |_| true, &mut |_| true)
            .unwrap_err();
        let text = err.to_string();
        assert_eq!(classify(&err), ErrorClass::Fatal, "{text}");
        assert!(text.contains("param: reasoning"), "{text}");
        assert!(text.contains("/effort"), "{text}");
        assert!(!text.contains("private prompt"), "{text}");
    }
    // An invalid request without a named parameter is also permanent, without the effort hint.
    let err = Accumulator::default()
        .feed(
            &json!({"type": "error", "error": {"type": "invalid_request_error"}}).to_string(),
            &mut |_| true,
            &mut |_| true,
        )
        .unwrap_err();
    assert_eq!(classify(&err), ErrorClass::Fatal);
    assert!(!err.to_string().contains("/effort"), "{err}");
}

#[test]
fn strict_tools_keep_the_edit_guidance_tool_unpromoted() {
    let schema = json!({"type":"object","properties":{"input":{"type":"string"}},"required":["input"],"additionalProperties":false});
    let mut chat = chat();
    chat.tools = vec![
        json!({"type":"function","function":{"name":"edit","description":"e","parameters":schema.clone()}}),
        json!({"type":"function","function":{"name":"write_notes","description":"w","parameters":schema.clone()}}),
    ];
    let mut profile = crate::llm::profiles::ModelProfile::minimal("openai", "gpt-test");
    profile.capabilities.strict_tools = true;
    let body = request("gpt-test", &chat, Some(&profile)).unwrap();
    let tools = &body["tools"][0]["tools"];
    assert_eq!(tools[0]["name"], "edit");
    assert_eq!(tools[0]["strict"], false);
    assert_eq!(tools[0]["parameters"], schema);
    assert_eq!(tools[1]["name"], "write_notes");
    assert_eq!(tools[1]["strict"], true);
}
