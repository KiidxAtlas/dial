use super::*;

#[test]
fn anthropic_url_uses_messages_path_and_endpoint_safety() {
    assert_eq!(
        anthropic_url("https://api.anthropic.com/v1", false).unwrap(),
        "https://api.anthropic.com/v1/messages"
    );
    assert_eq!(
        anthropic_url("https://api.anthropic.com", false).unwrap(),
        "https://api.anthropic.com/v1/messages"
    );
    assert!(anthropic_url("https://user:secret@example.com/v1", false).is_err());
    assert!(anthropic_url("http://api.example.com/v1", false).is_err());
}

#[test]
fn gateway_key_and_sign_in_routes_reach_documented_messages_urls_with_gateway_auth() {
    let mut extra = serde_json::Map::new();
    extra.insert("accountId".into(), json!("acc"));
    extra.insert("gatewayId".into(), json!("gw"));
    let cloudflare_grant = llm::oauth::Credentials {
        access: "cf-token".into(),
        expires_at_ms: u64::MAX,
        extra,
        ..Default::default()
    };
    let snowflake_grant = llm::oauth::Credentials {
        access: "sf-token".into(),
        expires_at_ms: u64::MAX,
        enterprise_url: Some("https://myorg-acct.snowflakecomputing.com".into()),
        ..Default::default()
    };
    let settings = llm::catalog::EndpointSettings {
        snowflake_account: Some("myorg-acct"),
        cloudflare_account_id: Some("acc"),
        cloudflare_gateway_id: Some("gw"),
    };
    for (id, grant, expected_url, auth_header) in [
        (
            "cloudflare-ai-gateway",
            cloudflare_grant,
            "https://gateway.ai.cloudflare.com/v1/acc/gw/anthropic/v1/messages",
            "cf-aig-authorization",
        ),
        (
            "snowflake",
            snowflake_grant,
            "https://myorg-acct.snowflakecomputing.com/api/v2/cortex/v1/messages",
            "Authorization",
        ),
    ] {
        let key_base = llm::catalog::fill_endpoint_template(
            id,
            llm::catalog::provider_endpoint(id).unwrap().0,
            settings,
        );
        let grant_base = (llm::oauth::flow(id).unwrap().access)(&grant)
            .unwrap()
            .base_url
            .unwrap();
        for (route, base) in [("key", key_base), ("sign-in", grant_base)] {
            let url = anthropic_url(&base, false).unwrap();
            assert_eq!(url, expected_url, "{id} {route}");
            let headers = llm::anthropic::auth_headers(&url, "tok").unwrap();
            let values = |name: &str| {
                headers
                    .iter()
                    .filter(|(header, _)| header.eq_ignore_ascii_case(name))
                    .map(|(_, value)| value.as_str())
                    .collect::<Vec<_>>()
            };
            assert_eq!(values(auth_header), ["Bearer tok"], "{id} {route}");
            assert!(values("x-api-key").is_empty(), "{id} {route}");
            assert_eq!(values("anthropic-version"), ["2023-06-01"], "{id} {route}");
        }
    }
}

#[test]
fn anthropic_request_maps_system_tools_and_tool_results() {
    let request = Chat {
        messages: vec![
            json!({"role":"system","content":"Follow rules"}),
            json!({"role":"user","content":"Read a file"}),
            json!({"role":"assistant","content":null,"tool_calls":[{
                "id":"call-1","type":"function",
                "function":{"name":"read_file","arguments":"{\"path\":\"a.txt\"}"}
            }]}),
            json!({"role":"tool","tool_call_id":"call-1","content":"file contents"}),
        ],
        tools: vec![json!({"type":"function","function":{
            "name":"read_file","description":"Read a file",
            "parameters":{"type":"object","properties":{"path":{"type":"string"}}}
        }})],
        temperature: 0.0,
        max_tokens: 128,
        seed: None,
    };
    let body = anthropic_request("claude-test", &request).unwrap();
    assert_eq!(body["system"], "Follow rules");
    assert_eq!(body["max_tokens"], 128);
    assert_eq!(body["tools"][0]["name"], "read_file");
    assert_eq!(body["tools"][0]["input_schema"]["type"], "object");
    assert_eq!(body["messages"][1]["content"][0]["type"], "tool_use");
    assert_eq!(body["messages"][1]["content"][0]["input"]["path"], "a.txt");
    assert_eq!(body["messages"][2]["content"][0]["type"], "tool_result");
    assert_eq!(body["messages"][2]["content"][0]["tool_use_id"], "call-1");
}

#[test]
fn anthropic_request_returns_a_parallel_batch_in_one_user_message() {
    let call =
        |id: &str| json!({"id":id,"type":"function","function":{"name":"read","arguments":"{}"}});
    let result = |id: &str| json!({"role":"tool","tool_call_id":id,"content":id});
    let request = Chat {
        messages: vec![
            json!({"role":"user","content":"Read both"}),
            json!({"role":"assistant","content":null,"tool_calls":[call("a"), call("b")]}),
            result("a"),
            result("b"),
            json!({"role":"user","content":"steer"}),
            json!({"role":"assistant","content":null,"tool_calls":[call("c")]}),
            result("c"),
        ],
        tools: Vec::new(),
        temperature: 0.0,
        max_tokens: 128,
        seed: None,
    };
    let body = anthropic_request("claude-test", &request).unwrap();
    let messages = body["messages"].as_array().unwrap();
    let ids = |m: &serde_json::Value| -> Vec<String> {
        m["content"].as_array().map_or_else(Vec::new, |blocks| {
            blocks
                .iter()
                .filter_map(|b| b["tool_use_id"].as_str().map(str::to_owned))
                .collect()
        })
    };
    assert_eq!(messages.len(), 6);
    assert_eq!(ids(&messages[2]), ["a", "b"]);
    assert_eq!(messages[3]["content"], "steer");
    assert_eq!(ids(&messages[5]), ["c"]);
}

#[test]
fn anthropic_replay_repairs_missing_text_without_disturbing_tools_or_thinking() {
    let blocks = json!([
        {"type":"text"},
        {"type":"thinking","thinking":"checked","signature":"signed"},
        {"type":"tool_use","id":"a","name":"read","input":{}}
    ]);
    // The reply parser accepts a textless placeholder next to a real tool call.
    let reply = anthropic_reply(&json!({"content":blocks,"stop_reason":"tool_use"})).unwrap();
    let mut req = request();
    req.messages.extend([
        llm::assistant_message(&reply),
        llm::tool_message("a", "saved result"),
        json!({"role":"user","content":"continue"}),
    ]);
    for portable in [None, Some("Reading now.")] {
        req.messages[1]["content"] = json!(portable);
        let body = anthropic_request("claude-test", &req).unwrap();
        let mut expected = blocks.as_array().unwrap()[1..].to_vec();
        if let Some(text) = portable {
            expected.insert(0, json!({"type":"text","text":text}));
        }
        assert_eq!(body["messages"][1]["content"], json!(expected));
        assert_eq!(body["messages"][2]["content"][0]["tool_use_id"], "a");
        assert_eq!(body["messages"][2]["content"][0]["content"], "saved result");
        assert_eq!(body["messages"][3]["content"], "continue");
        assert_eq!(req.messages[1]["dial_provider_content"], blocks);
    }
}

#[test]
fn anthropic_replay_restores_only_an_unambiguous_text_gap() {
    let mut req = request();
    req.messages.push(
        json!({"role":"assistant","content":"a雪z","dial_provider_content":[
            {"type":"text","text":"a"},{"type":"text","text":null},{"type":"text","text":"z"}
        ]}),
    );
    let body = anthropic_request("claude-test", &req).unwrap();
    assert_eq!(body["messages"][1]["content"][1]["text"], "雪");
    req.messages[1]["dial_provider_content"]
        .as_array_mut()
        .unwrap()
        .push(json!({"type":"text"}));
    let err = anthropic_request("claude-test", &req).unwrap_err();
    assert!(err.to_string().contains("messages[1].content[1]"));
}

#[test]
fn anthropic_replay_rejects_unrecoverable_wire_text_before_sending() {
    let bad = json!([{"type":"text","text":null}]);
    for message in [
        json!({"role":"user","content":bad}),
        json!({"role":"assistant","dial_anthropic_compaction":{"history":[{"role":"user","content":bad}]}}),
        json!({"role":"tool","tool_call_id":"a","content":bad}),
    ] {
        let mut req = request();
        req.messages.push(message);
        let err = anthropic_request("claude-test", &req).unwrap_err();
        assert!(err.to_string().contains("messages[1].content[0]"));
    }
}

#[test]
fn provider_switch_replays_responses_history_as_claude_text_and_tools() {
    let items = json!([
        {"type":"reasoning","id":"r1","encrypted_content":"responses-only","summary":[]},
        {"type":"message","id":"m1","role":"assistant","content":[{"type":"output_text","text":"Reading now."}]},
        {"type":"function_call","id":"f1","call_id":"call-1","namespace":"dial","name":"read","arguments":"{\"path\":\"a.rs\"}"}
    ]);
    let server = fake::serve(vec![Script::Sse(format!(
        "data: {}\n\n",
        json!({"type":"response.completed","response":{"status":"completed","output":items}})
    ))]);
    let reply = llm::responses::exchange(
        llm::responses::Endpoint {
            headers: &[],
            url: &server.url,
            token: "fixture-token",
            account_id: None,
            model: "fixture-model",
        },
        &request(),
        5,
        &mut None,
        Arc::new(AtomicBool::new(false)),
        None,
        &mut |_| true,
    )
    .unwrap();
    server.requests();
    // Old session files have the untagged native wrapper too; test a saved-history roundtrip.
    let saved = serde_json::to_string(&llm::assistant_message(&reply)).unwrap();
    let restored: serde_json::Value = serde_json::from_str(&saved).unwrap();
    let claude_blocks = json!([
        {"type":"thinking","thinking":"checked","signature":"claude-signed"},
        {"type":"redacted_thinking","data":"claude-redacted"},
        {"type":"text","text":"File inspected."}
    ]);
    let claude_reply =
        anthropic_reply(&json!({"content":claude_blocks,"stop_reason":"end_turn"})).unwrap();
    let mut req = request();
    req.messages.extend([
        restored,
        llm::tool_message("call-1", "contents"),
        llm::assistant_message(&claude_reply),
    ]);
    for oauth in [false, true] {
        let body = anthropic_request_variant("claude-test", &req, oauth).unwrap();
        assert_eq!(
            body["messages"][1]["content"][0],
            json!({"type":"text","text":"Reading now."})
        );
        assert_eq!(
            body["messages"][1]["content"][1],
            json!({"type":"tool_use","id":"call-1","name":if oauth {"_read"} else {"read"},"input":{"path":"a.rs"}})
        );
        assert_eq!(body["messages"][2]["content"][0]["tool_use_id"], "call-1");
        assert_eq!(body["messages"][3]["content"], claude_blocks);
        assert!(!body.to_string().contains("dial_response_item"));
        assert!(!body.to_string().contains("responses-only"));
    }
    // Switching back still preserves Responses IDs/encrypted reasoning, without leaking
    // Claude's signed thinking into the Responses protocol or changing saved history.
    let body = llm::responses::request("fixture-model", &req, None).unwrap();
    assert_eq!(
        &body["input"].as_array().unwrap()[1..4],
        items.as_array().unwrap()
    );
    assert_eq!(body["input"][4]["call_id"], "call-1");
    assert_eq!(body["input"][5]["content"], "File inspected.");
    assert!(!body.to_string().contains("claude-signed"));
}
#[test]
fn claude_subscription_request_matches_claude_code_message_conventions() {
    let request = Chat {
        messages: vec![
            json!({"role":"system","content":"Follow rules"}),
            json!({"role":"user","content":"012345678901234567890"}),
            json!({"role":"assistant","content":null,"tool_calls":[{"id":"call-1","type":"function","function":{"name":"read_file","arguments":"{}"}}]}),
        ],
        tools: vec![
            json!({"type":"function","function":{"name":"read_file","parameters":{"type":"object","properties":{}}}}),
        ],
        temperature: 0.0,
        max_tokens: 128,
        seed: None,
    };
    let mut body = anthropic_request_variant("claude-test", &request, true).unwrap();
    assert_eq!(
        body["system"][0]["text"].as_str().unwrap(),
        claude_billing_header("012345678901234567890")
    );
    assert!(
        body["system"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("x-anthropic-billing-header: cc_version=2.1.290.")
    );
    assert_eq!(
        body["system"][1]["text"],
        "You are Claude Code, Anthropic's official CLI for Claude."
    );
    assert_eq!(body["system"][2]["text"], "Follow rules");
    assert_eq!(body["tools"][0]["name"], "_read_file");
    assert_eq!(body["messages"][1]["content"][0]["name"], "_read_file");
    body["stream"] = serde_json::json!(true);
    attest_claude_code_body(&mut body).unwrap();
    let encoded = serde_json::to_vec(&body).unwrap();
    let text = std::str::from_utf8(&encoded).unwrap();
    let cch = text
        .split("cch=")
        .nth(1)
        .unwrap()
        .split(';')
        .next()
        .unwrap();
    assert_eq!(cch.len(), 5);
    let mut unattested = encoded.clone();
    let cch_start = unattested
        .windows(4)
        .position(|part| part == b"cch=")
        .unwrap()
        + 4;
    unattested[cch_start..cch_start + 5].copy_from_slice(b"00000");
    assert_eq!(
        cch,
        format!("{:05x}", xxhash64(&unattested, CCH_SEED) & 0xfffff)
    );
}

#[test]
fn claude_subscription_exchange_reaches_transport_after_finalizing_body() {
    use llm::profiles::*;
    let profile = ModelProfile {
        provider: "anthropic".into(),
        model: "claude-test".into(),
        capabilities: ModelCapabilities {
            temperature: true,
            prompt_cache: true,
            ..Default::default()
        },
        temperature: Some(0.3),
        prompt_cache: Some(true),
        ..Default::default()
    };
    for streaming in [false, true] {
        let mut accept_text = |_: &str| true;
        let mut on_text: Option<&mut dyn FnMut(&str) -> bool> =
            streaming.then_some(&mut accept_text);
        // Exercise subscription preparation in the real exchange path, then cancel
        // at the transport boundary before DNS or any credential is sent.
        let error = anthropic_exchange(
            llm::Endpoint {
                headers: &[],
                url: "https://api.anthropic.com/v1/messages",
                auth: Some("sk-ant-oat01-test"),
                model: "claude-test",
            },
            Exchange {
                req: &request(),
                limits: llm::Limits {
                    timeout_secs: 5,
                    interrupt: Arc::new(AtomicBool::new(true)),
                },
                profile: Some(&profile),
                framing: None,
                on_text: &mut on_text,
                on_event: &mut |_| true,
            },
            None,
        )
        .unwrap_err();
        assert!(
            error.downcast_ref::<llm::TransportError>().is_some()
                && error.to_string().contains("interrupted"),
            "{error:#}"
        );
    }
}

#[test]
fn claude_fingerprint_hash_matches_xxhash64_reference_vector() {
    assert_eq!(
        xxhash64(b"The quick brown fox jumps over the lazy dog", 0),
        0x0b242d361fda71bc
    );
    assert_eq!(xxhash64(b"", 0), 0xef46db3751d8e999);
    assert_ne!(
        claude_billing_header("0123A5678901234567890"),
        claude_billing_header("012345678901234567890")
    );
}

#[test]
fn anthropic_reply_preserves_text_and_tool_calls() {
    let reply = anthropic_reply(&json!({
        "content":[
            {"type":"text","text":"Reading"},
            {"type":"tool_use","id":"tool-9","name":"read_file","input":{"path":"a.txt"}}
        ],
        "stop_reason":"tool_use",
        "usage":{"input_tokens":12,"output_tokens":4}
    }))
    .unwrap();
    assert_eq!(reply.text, "Reading");
    assert_eq!(reply.finish_reason, "tool_calls");
    assert_eq!(reply.prompt_tokens, Some(12));
    assert_eq!(reply.completion_tokens, Some(4));
    assert_eq!(reply.tool_calls.len(), 1);
    assert_eq!(reply.tool_calls[0].id, "tool-9");
    assert_eq!(reply.tool_calls[0].arguments, json!({"path":"a.txt"}));
}

#[test]
fn anthropic_chat_uses_key_header_and_messages_wire_format() {
    let server = fake::serve(vec![fake::json(
        200,
        &json!({
            "content":[{"type":"text","text":"hello"}],
            "stop_reason":"end_turn","usage":{"input_tokens":2,"output_tokens":1}
        }),
    )]);
    let mut remote = backend(anthropic_endpoint(&format!("{}/v1", server.url)));
    let reply = remote.chat(None, &request(), 5, None).unwrap();
    assert_eq!(reply.text, "hello");
    let seen = server.requests().remove(0);
    assert_eq!(request_line(&seen), "POST /v1/messages HTTP/1.1");
    assert_eq!(header(&seen, "x-api-key").as_deref(), Some("anth-secret"));
    assert_eq!(
        header(&seen, "anthropic-version").as_deref(),
        Some("2023-06-01")
    );
    assert_eq!(
        String::from_utf8_lossy(&seen)
            .lines()
            .filter(|line| line.to_ascii_lowercase().starts_with("anthropic-version:"))
            .count(),
        1,
        "anthropic-version must be sent once"
    );
    let body = fake::body(&seen);
    assert_eq!(body["model"], "claude-test");
    assert_eq!(body["max_tokens"], 16);
    assert_eq!(body["messages"][0]["content"][0]["text"], "SECRET-PROMPT");
    assert_eq!(
        body["messages"][0]["content"][0]["cache_control"],
        json!({"type":"ephemeral"})
    );
}

#[test]
fn anthropic_tool_free_compaction_wire_never_contains_null_tools() {
    for streaming in [false, true] {
        for cache in [false, true] {
            let server = fake::serve(vec![fake::json(
                200,
                &json!({
                    "content":[{"type":"text","text":"summary"}], "stop_reason":"end_turn"
                }),
            )]);
            let mut remote = backend(anthropic_endpoint(&format!("{}/v1", server.url)));
            remote.profile = Some(llm::profiles::ModelProfile {
                prompt_cache: Some(cache),
                ..llm::profiles::ModelProfile::minimal("anthropic", "claude-test")
            });
            remote.profile.as_mut().unwrap().capabilities.prompt_cache = true;
            let mut request = request();
            request.messages = vec![
                json!({"role":"system","content":"Summarize the archived conversation."}),
                json!({"role":"user","content":"<conversation>history</conversation>"}),
            ];
            let mut visible = String::new();
            let mut callback = |text: &str| {
                visible.push_str(text);
                true
            };
            let reply = remote
                .chat(None, &request, 5, streaming.then_some(&mut callback))
                .unwrap();
            assert_eq!(reply.text, "summary");
            let sent = fake::body(&server.requests()[0]);
            assert!(
                sent.get("tools").is_none_or(serde_json::Value::is_array),
                "invalid tools on final wire: {sent}"
            );
            assert_eq!(sent["stream"], streaming);
        }
    }
}

#[test]
fn anthropic_auth_errors_do_not_expose_key_or_prompt() {
    let server = fake::serve(vec![fake::json(
        401,
        &json!({"error":"invalid anth-secret SECRET-PROMPT"}),
    )]);
    let mut remote = backend(anthropic_endpoint(&format!("{}/v1", server.url)));
    let error = remote
        .chat(None, &request(), 5, None)
        .unwrap_err()
        .to_string();
    assert!(error.contains("HTTP 401"), "{error}");
    assert!(
        !error.contains("anth-secret") && !error.contains("SECRET-PROMPT"),
        "{error}"
    );
}

#[test]
fn auth_failures_give_the_repair_advice_once() {
    for anthropic in [false, true] {
        let server = fake::serve(vec![fake::json(
            401,
            &json!({"error":{"message":"credential expired"}}),
        )]);
        let url = format!("{}/v1", server.url);
        let mut remote = backend(if anthropic {
            anthropic_endpoint(&url)
        } else {
            endpoint(&url)
        });
        let error = format!("{:#}", remote.chat(None, &request(), 5, None).unwrap_err());
        assert!(
            error.contains("provider authentication failed (HTTP 401)"),
            "{error}"
        );
        assert_eq!(error.matches("/providers").count(), 1, "{error}");
    }
}

#[test]
fn anthropic_callback_receives_buffered_text_once() {
    let server = fake::serve(vec![fake::json(
        200,
        &json!({
            "content":[{"type":"text","text":"one"},{"type":"text","text":" answer"}],
            "stop_reason":"end_turn"
        }),
    )]);
    let mut remote = backend(anthropic_endpoint(&format!("{}/v1", server.url)));
    let mut pieces = Vec::new();
    let mut callback = |text: &str| {
        pieces.push(text.to_owned());
        true
    };
    let reply = remote
        .chat(None, &request(), 5, Some(&mut callback))
        .unwrap();
    assert_eq!(reply.text, "one answer");
    assert_eq!(pieces, ["one answer"]);
}

#[test]
fn refusal_and_pause_turn_are_distinct_provider_stops() {
    let refusal = anthropic_reply(&json!({
        "content":[],"stop_reason":"refusal",
        "stop_details":{"type":"refusal","category":"cyber","explanation":"declined text"},
        "usage":{"input_tokens":1,"output_tokens":0}
    }))
    .unwrap();
    assert_eq!(refusal.finish_reason, "refusal");
    assert_eq!(
        refusal.provider_stop(),
        Some(llm::ProviderStop::Refusal {
            category: Some("cyber".into())
        })
    );
    let unlabelled = anthropic_reply(&json!({
        "content":[],"stop_reason":"refusal","stop_details":{"type":"refusal","category":null},
        "usage":{}
    }))
    .unwrap();
    assert_eq!(
        unlabelled.provider_stop(),
        Some(llm::ProviderStop::Refusal { category: None })
    );
    let paused = anthropic_reply(&json!({
        "content":[{"type":"text","text":"searching"}],"stop_reason":"pause_turn","usage":{}
    }))
    .unwrap();
    assert_eq!(paused.provider_stop(), Some(llm::ProviderStop::PauseTurn));
    let done = anthropic_reply(&json!({"content":[],"stop_reason":"end_turn","usage":{}})).unwrap();
    assert_eq!(done.provider_stop(), None);
}
