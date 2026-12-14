#[test]
fn steering_bypass_announces_changes_and_retains_status() {
    let mut backend = super::Backend::new(
        super::ProviderKind::Local {
            model_dir: "test".into(),
        },
        "python".into(),
        10,
    );
    assert!(
        super::Backend::steering_bypass(
            &mut backend.steering_runtime,
            "missing coding vector".into()
        )
        .is_some()
    );
    assert!(
        super::Backend::steering_bypass(
            &mut backend.steering_runtime,
            "missing coding vector".into()
        )
        .is_none()
    );
    assert_eq!(
        backend.steering_runtime()["reason"],
        "missing coding vector"
    );
    assert!(
        super::Backend::steering_bypass(&mut backend.steering_runtime, "invalid evaluation".into())
            .is_some()
    );
    backend.steering_runtime = serde_json::json!({"state":"used","uses":1});
    assert!(
        super::Backend::steering_bypass(&mut backend.steering_runtime, "invalid evaluation".into())
            .is_some()
    );
}
#[cfg(unix)]
#[test]
fn lora_runtime_distinguishes_loading_use_failure_and_release() {
    let dir = tempfile::tempdir().unwrap();
    let python = super::server::fixtures::fake_python(dir.path());
    std::thread::scope(|scope| {
        let (python, adapter_path) = (&python, dir.path().join("adapter"));
        let broken_check = scope.spawn(move || {
            let mut broken = Backend::new(
                ProviderKind::Local {
                    model_dir: "bad-model".into(),
                },
                python.clone(),
                3,
            );
            assert!(
                broken
                    .chat(Some(&adapter_path), &request(), 5, None)
                    .is_err()
            );
            assert_eq!(
                broken.adapter_monitor().lock().phase,
                super::AdapterPhase::Failed
            );
        });
        let marker = dir.path().join("server.json");
        let adapter = dir.path().join("adapter");
        let mut local = Backend::new(
            ProviderKind::Local {
                model_dir: marker.to_string_lossy().into_owned(),
            },
            python.clone(),
            10,
        );
        let monitor = local.adapter_monitor();
        assert_eq!(monitor.lock().phase, super::AdapterPhase::Idle);
        let mut observed_loaded = false;
        let mut text = |_: &str| {
            observed_loaded = monitor.lock().phase == super::AdapterPhase::Loaded;
            true
        };
        local
            .chat(Some(&adapter), &request(), 5, Some(&mut text))
            .unwrap();
        assert!(
            observed_loaded,
            "loading alone must not claim a completed response"
        );
        assert_eq!(monitor.lock().phase, super::AdapterPhase::Used);
        assert_eq!(monitor.lock().adapter.as_deref(), Some(adapter.as_path()));
        let argv: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&marker).unwrap()).unwrap();
        assert!(argv["argv"].as_array().unwrap().iter().any(|arg| {
            arg.as_str()
                .is_some_and(|arg| arg == format!("--adapter-path={}", adapter.display()))
        }));
        assert!(
            local
                .chat(Some(&adapter), &request(), 5, Some(&mut |_| false))
                .is_err()
        );
        assert_eq!(monitor.lock().phase, super::AdapterPhase::Failed);
        local.release();
        assert_eq!(monitor.lock().phase, super::AdapterPhase::Idle);
        assert!(monitor.lock().adapter.is_none());
        broken_check.join().unwrap();
    });
}
use super::*;

#[test]
fn grouped_actions_retain_branch_requirements_in_provider_conversions() {
    let mut req = request();
    let parameters = json!({
        "type":"object",
        "properties":{"action":{"type":"string","enum":["paths","text"]},"pattern":{"type":"string"},"regex":{"type":"string"}},
        "required":["action"],
        "oneOf":[
            {"properties":{"action":{"enum":["paths"]},"pattern":{}},"required":["pattern"],"additionalProperties":false},
            {"properties":{"action":{"enum":["text"]},"regex":{}},"required":["regex"],"additionalProperties":false}
        ]
    });
    req.tools = vec![
        json!({"type":"function","function":{"name":"search","parameters":parameters},
        (llm::tool_offer::PUBLIC_ROUTES):{"paths":"glob","text":"grep"},(llm::tool_offer::PUBLIC_LEGACY):[]}),
    ];
    let chat = super::super::request_body("gpt", &req, 10, false).unwrap();
    let messages = anthropic_request_body("claude-test", &req, false, None).unwrap();
    let mut profile = llm::profiles::ModelProfile::minimal("openai", "gpt");
    profile.capabilities.strict_tools = true;
    let responses = llm::responses::request("gpt", &req, Some(&profile)).unwrap();
    let response_tool = &responses["tools"][0]["tools"][0];
    assert_eq!(response_tool["strict"], false);
    for (tool, parameter_key) in [
        (&chat["tools"][0]["function"], "parameters"),
        (response_tool, "parameters"),
    ] {
        assert_eq!(tool["name"], "search");
        assert_eq!(tool[parameter_key], parameters);
    }
    let anthropic_tool = &messages["tools"][0];
    assert_eq!(anthropic_tool["name"], "search");
    assert_eq!(
        anthropic_tool["input_schema"],
        json!({
            "type":"object", "properties":parameters["properties"], "required":["action"]
        })
    );
    for key in [
        llm::tool_offer::PUBLIC_ROUTES,
        llm::tool_offer::PUBLIC_LEGACY,
    ] {
        assert!(
            chat["tools"][0].get(key).is_none()
                && messages["tools"][0].get(key).is_none()
                && response_tool.get(key).is_none()
        );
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
use crate::llm::cancel::Patience;
use crate::llm::fake::{self, Script, header, request_line};
use serde_json::json;

fn endpoint(base_url: &str) -> ProviderKind {
    ProviderKind::Endpoint {
        base_url: base_url.into(),
        model: "gpt-x".into(),
        api_key: Some("sk-secret".into()),
    }
}

fn backend(kind: ProviderKind) -> Backend {
    let mut backend = Backend::new(kind, PathBuf::from("/nonexistent/python"), 5);
    backend.retry_backoff = Duration::from_millis(1);
    backend
}

fn anthropic_endpoint(base_url: &str) -> ProviderKind {
    ProviderKind::AnthropicEndpoint {
        base_url: base_url.into(),
        model: "claude-test".into(),
        api_key: Some("anth-secret".into()),
    }
}

fn request() -> Chat {
    Chat {
        messages: vec![json!({"role": "user", "content": "SECRET-PROMPT"})],
        tools: vec![],
        temperature: 0.0,
        max_tokens: 16,
        seed: None,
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

fn ok(text: &str) -> Script {
    fake::json(
        200,
        &json!({"choices": [{"finish_reason": "stop", "message": {"content": text}}]}),
    )
}

/// A loopback llama-server is recognised by its `/props` once and the answer is reused; hosted
/// hosts are never probed; a server without the native API declares no mechanism.
#[test]
fn endpoint_structured_output_is_detected_on_local_llama_servers_only() {
    let props = fake::json(
        200,
        &json!({"default_generation_settings": {"n_ctx": 4096}}),
    );
    let llama = fake::serve(vec![props]);
    let remote = backend(endpoint(&format!("{}/v1", llama.url)));
    assert_eq!(
        remote.endpoint_structured_output(),
        Some(llm::profiles::StructuredOutput::JsonSchema)
    );
    // Only one connection was scripted: a second probe would fail, so this proves the cache.
    assert_eq!(
        remote.endpoint_structured_output(),
        Some(llm::profiles::StructuredOutput::JsonSchema)
    );
    let other = fake::serve(vec![fake::json(404, &json!({}))]);
    assert_eq!(
        backend(endpoint(&format!("{}/v1", other.url))).endpoint_structured_output(),
        None
    );
    let hosted = backend(endpoint("https://api.example.invalid/v1"));
    assert_eq!(hosted.endpoint_structured_output(), None);
}

#[test]
fn local_recovery_advisor_isolates_one_shot_controls_and_excludes_hosted_routes() {
    use crate::config::types::FallbackOn;
    use llm::local_hints::LocalHints;

    assert!(!backend(endpoint("https://api.example.invalid/v1")).allows_local_recovery_advisor());
    let mut local = backend(endpoint("http://127.0.0.1:1234/v1"));
    assert!(local.allows_local_recovery_advisor());
    local.next_request_profile(Some(llm::profiles::ModelProfile::minimal(
        "endpoint", "test",
    )));
    local.next_local_hints(LocalHints {
        thinking: Some(false),
        ..Default::default()
    });
    local.last_local_hints.thinking = Some(true);
    local.next_request_failover(Some(FallbackOn::default()));
    local.expect_model_load();
    let result: Result<()> = local.with_isolated_request_controls(|side| {
        assert!(side.next_profile.is_none());
        assert!(side.next_local_hints.is_none());
        assert!(side.next_failover.is_none());
        assert!(!side.next_model_loading);
        side.last_local_hints.thinking = Some(false);
        Err(anyhow::anyhow!("side request failed"))
    });
    assert!(result.is_err());
    assert!(local.next_profile.is_some());
    assert_eq!(local.next_local_hints.unwrap().thinking, Some(false));
    assert_eq!(local.last_local_hints.thinking, Some(true));
    assert!(local.next_failover.is_some());
    assert!(local.next_model_loading);
}

/// Local hints reach a detected local llama-server only: the request carries them, a hosted
/// route is never probed or hinted, and a loop retry needs a penalty configured on a local route.
#[test]
fn local_hints_and_loop_penalty_retries_stay_on_local_routes() {
    use llm::local_hints::{LocalHints, LocalServer};
    let props = fake::json(
        200,
        &json!({"default_generation_settings": {"n_ctx": 4096}}),
    );
    // One connection for the /props probe, then one per chat (the retry is the third).
    let llama = fake::serve(vec![props, ok("{}"), ok("{}")]);
    let mut local = backend(endpoint(&format!("{}/v1", llama.url)));
    local.set_local_hints(LocalHints {
        cache_slot: Some(1),
        prompt_progress: true,
        ..Default::default()
    });
    local.set_loop_penalty(Some(LocalHints {
        thinking: Some(false),
        presence_penalty: Some(0.6),
        repetition_penalty: Some(1.3),
        ..Default::default()
    }));
    assert_eq!(local.local_server(), Some(LocalServer::LlamaCpp));
    local.chat(None, &request(), 5, None).unwrap();
    assert!(local.retry_with_loop_penalty());
    local.chat(None, &request(), 5, None).unwrap();
    assert_eq!(local.take_loop_penalty_retries(), 1);
    assert_eq!(local.take_loop_penalty_retries(), 0);
    let requests = llama.requests();
    let first = fake::body(&requests[1]);
    assert_eq!(first["cache_prompt"], true);
    assert_eq!(first["id_slot"], 1);
    assert_eq!(first["return_progress"], true);
    assert!(first.get("presence_penalty").is_none());
    assert!(first.get("chat_template_kwargs").is_none());
    let retry = fake::body(&requests[2]);
    assert_eq!(retry["presence_penalty"], 0.6);
    assert_eq!(retry["repeat_penalty"], 1.3);
    assert_eq!(retry["chat_template_kwargs"]["enable_thinking"], false);
    assert_eq!(retry["id_slot"], 1);

    let mut hosted = backend(endpoint("https://api.example.invalid/v1"));
    hosted.set_local_hints(LocalHints {
        cache_slot: Some(1),
        ..Default::default()
    });
    hosted.set_loop_penalty(Some(LocalHints {
        presence_penalty: Some(0.6),
        ..Default::default()
    }));
    assert_eq!(hosted.local_server(), None);
    assert!(!hosted.retry_with_loop_penalty());
    assert_eq!(hosted.take_loop_penalty_retries(), 0);
}

/// The repair retry on a detected llama-server carries `json_schema`; without `/props` the same
/// retry is unchanged (no `response_format`, tools kept).
#[test]
fn repair_retry_carries_json_schema_only_on_a_detected_llama_server() {
    let read = json!({"type": "function", "function": {"name": "read_file", "parameters": {
        "type": "object", "properties": {"path": {"type": "string"}}}}});
    let mut req = request();
    req.tools = vec![read];
    let mut repair = llm::profiles::ModelProfile::minimal("openai-compatible", "gpt-x");
    repair.tool_repair = true;

    let llama = fake::serve(vec![
        fake::json(
            200,
            &json!({"default_generation_settings": {"n_ctx": 4096}}),
        ),
        ok("{}"),
    ]);
    let mut remote = backend(endpoint(&format!("{}/v1", llama.url))).with_profile(repair.clone());
    remote.chat(None, &req, 5, None).unwrap();
    let body = fake::body(&llama.requests()[1]);
    assert_eq!(body["response_format"]["type"], "json_schema");
    assert!(body.get("tools").is_none());

    // `/props` and `/v1/models` (vLLM/SGLang detection) both answer 404.
    let plain = fake::serve(vec![
        fake::json(404, &json!({})),
        fake::json(404, &json!({})),
        ok("{}"),
    ]);
    let mut remote = backend(endpoint(&format!("{}/v1", plain.url))).with_profile(repair.clone());
    remote.chat(None, &req, 5, None).unwrap();
    let body = fake::body(&plain.requests()[2]);
    assert!(body.get("response_format").is_none(), "{body}");
    assert!(body.get("tools").is_some());

    // A vLLM server (its model list names it) gets the same json_schema retry.
    let vllm = fake::serve(vec![
        fake::json(404, &json!({})),
        fake::json(
            200,
            &json!({"data": [{"id": "gpt-x", "owned_by": "vllm", "max_model_len": 8192}]}),
        ),
        ok("{}"),
    ]);
    let mut remote = backend(endpoint(&format!("{}/v1", vllm.url))).with_profile(repair);
    remote.chat(None, &req, 5, None).unwrap();
    let body = fake::body(&vllm.requests()[2]);
    assert_eq!(body["response_format"]["type"], "json_schema");
    assert!(body.get("tools").is_none());
}

/// A first attempt on a detected llama-server sends `tools` with no `response_format`, `grammar`,
/// `json_schema` or forced `tool_choice`: llama.cpp then applies its lazy tool-call grammar and
/// leaves plain answers free. A template whose `/props` caps lack native tools gets one notice per
/// conversation; a template with them gets none.
#[test]
fn first_attempt_on_llama_server_keeps_answers_free_and_flags_tool_less_templates() {
    use llm::local_hints::LocalHints;
    let read = json!({"type": "function", "function": {"name": "read_file", "parameters": {
        "type": "object", "properties": {"path": {"type": "string"}}}}});
    let mut req = request();
    req.tools = vec![read];
    let props = |native: bool| {
        fake::json(
            200,
            &json!({"default_generation_settings": {"n_ctx": 4096},
                "chat_template_caps": {"supports_tools": native, "supports_tool_calls": native}}),
        )
    };
    let run = |native: bool| {
        // One connection for the /props probe (made by local detection), then one per chat.
        let llama = fake::serve(vec![props(native), ok("{}"), ok("{}")]);
        let mut local = backend(endpoint(&format!("{}/v1", llama.url))).with_session_id("one");
        local.set_local_hints(LocalHints {
            prompt_progress: true,
            ..Default::default()
        });
        let mut notices = Vec::new();
        for _ in 0..2 {
            local
                .chat_with_control(
                    None,
                    &req,
                    5,
                    None,
                    &mut |n| notices.push(n.to_owned()),
                    Arc::new(AtomicBool::new(false)),
                )
                .unwrap();
        }
        let body = fake::body(&llama.requests()[1]);
        assert!(body["tools"].as_array().is_some_and(|t| t.len() == 1));
        for field in ["response_format", "grammar", "json_schema", "tool_choice"] {
            assert!(body.get(field).is_none(), "{field}: {body}");
        }
        notices
    };
    let notices = run(false);
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(notices[0].contains("--chat-template-file"), "{notices:?}");
    assert!(run(true).is_empty());
}

/// llama-server without Jinja refuses tools with HTTP 500; Dial stops at once with the flag to add
/// instead of retrying the same request.
#[test]
fn llama_server_without_jinja_fails_once_with_the_flag_to_add() {
    let mut req = request();
    req.tools = vec![json!({"type": "function", "function": {"name": "read_file",
        "parameters": {"type": "object", "properties": {}}}})];
    let server = fake::serve(vec![fake::json(
        500,
        &json!({"error": {"code": 500, "message": "tools param requires --jinja flag",
            "type": "server_error"}}),
    )]);
    let mut remote = backend(endpoint(&format!("{}/v1", server.url)));
    let error = remote.chat(None, &req, 5, None).unwrap_err();
    assert_eq!(
        llm::errors::classify(&error),
        llm::errors::ErrorClass::Fatal
    );
    assert!(
        format!("{error:#}").contains("restart it with --jinja"),
        "{error:#}"
    );
    assert_eq!(server.requests().len(), 1);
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
            &request(),
            5,
            &mut on_text,
            Arc::new(AtomicBool::new(true)),
            Some(&profile),
            &mut |_| true,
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

/// Writes a synthetic, unexpired OAuth grant for `id` in the store's on-disk layout.
fn write_grant(user_dir: &Path, id: &str, extra: serde_json::Value) {
    let grant = json!({
        "access": "tok",
        "refresh": "",
        "expires_at_ms": 4_102_444_800_000u64,
        "extra": extra,
    });
    crate::config::settings_store::write_private(
        &user_dir.join(format!("oauth-{id}.json")),
        grant.to_string().as_bytes(),
    )
    .unwrap();
}

#[test]
fn oauth_grant_is_never_attached_to_a_non_canonical_endpoint() {
    let dir = tempfile::tempdir().unwrap();
    let user = dir.path().join("user");
    std::fs::create_dir_all(&user).unwrap();
    write_grant(&user, "kimi-code", json!({}));
    let binding = llm::oauth::Binding::for_provider(&user, "kimi-code").unwrap();
    // The configured route is a different server than the grant's canonical origin. The refusal
    // happens before dispatch, so this server is never sent a request or the bearer token.
    let server = fake::serve(vec![ok("pong")]);
    let mut remote = backend(endpoint(&format!("{}/v1", server.url))).with_oauth(Some(binding));
    let error = remote
        .chat(None, &request(), 5, None)
        .unwrap_err()
        .to_string();
    assert!(error.contains("bound to its own endpoint"), "{error}");
    assert!(!error.contains("tok"), "{error}");
}

#[test]
fn invalid_grant_identifiers_fail_before_any_request_and_not_as_placeholders() {
    let dir = tempfile::tempdir().unwrap();
    let user = dir.path().join("user");
    std::fs::create_dir_all(&user).unwrap();
    write_grant(
        &user,
        "cloudflare-ai-gateway",
        json!({"accountId": "bad/account", "gatewayId": "gw"}),
    );
    let binding = llm::oauth::Binding::for_provider(&user, "cloudflare-ai-gateway").unwrap();
    let mut remote = backend(ProviderKind::AnthropicEndpoint {
        base_url: "https://gateway.ai.cloudflare.com/v1/<account>/<gateway>/anthropic".into(),
        model: "claude-x".into(),
        api_key: None,
    })
    .with_oauth(Some(binding));
    let error = remote
        .chat(None, &request(), 5, None)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("Cloudflare AI Gateway account or gateway ID is invalid"),
        "{error}"
    );
    assert!(!error.contains("placeholder"), "{error}");
}

#[test]
fn endpoint_key_is_read_at_each_dispatch_not_at_construction() {
    let dir = tempfile::tempdir().unwrap();
    let user = dir.path().join("user");
    std::fs::create_dir_all(&user).unwrap();
    let base = "https://key-rotation.example/v1";
    llm::catalog::save_credential(&user, base, "sk-first").unwrap();
    let remote = backend(endpoint(base)).with_credential_source(&user, base, None);
    let source = remote
        .credential
        .as_ref()
        .expect("key-authenticated endpoints read their key at dispatch");
    assert_eq!(source.resolve().unwrap().as_deref(), Some("sk-first"));
    llm::catalog::save_credential(&user, base, "sk-second").unwrap();
    assert_eq!(source.resolve().unwrap().as_deref(), Some("sk-second"));
    llm::catalog::remove_credential(&user, base).unwrap();
    assert_eq!(source.resolve().unwrap(), None);
}

#[test]
fn endpoint_retry_resolves_rotated_or_removed_key_without_stale_fallback() {
    for anthropic in [false, true] {
        for replacement in [Some("sk-replacement"), None] {
            let dir = tempfile::tempdir().unwrap();
            let server = fake::serve(vec![
                fake::json(
                    503,
                    &json!({"error": {"message": "temporarily unavailable"}}),
                ),
                if anthropic {
                    fake::json(
                        200,
                        &json!({
                            "id": "msg_test", "type": "message", "role": "assistant",
                            "content": [{"type": "text", "text": "retried"}],
                            "stop_reason": "end_turn", "usage": {"input_tokens": 1, "output_tokens": 1}
                        }),
                    )
                } else {
                    ok("retried")
                },
            ]);
            let base = format!("{}/v1", server.url);
            llm::catalog::save_credential(dir.path(), &base, "sk-original").unwrap();
            let kind = if anthropic {
                anthropic_endpoint(&base)
            } else {
                endpoint(&base)
            };
            let mut remote = backend(kind).with_credential_source(dir.path(), &base, None);
            let mut changed = false;
            let mut notices = Vec::new();
            let reply = remote
                .chat_with_control_events(
                    None,
                    &request(),
                    llm::Limits {
                        timeout_secs: 5,
                        interrupt: Arc::new(AtomicBool::new(false)),
                    },
                    None,
                    &mut |notice| notices.push(notice.to_owned()),
                    &mut |event| {
                        if matches!(event, llm::StreamEvent::Retry { waiting: true }) {
                            match replacement {
                                Some(key) => {
                                    llm::catalog::save_credential(dir.path(), &base, key).unwrap()
                                }
                                None => llm::catalog::remove_credential(dir.path(), &base).unwrap(),
                            }
                            changed = true;
                        }
                        true
                    },
                )
                .unwrap();
            assert!(changed);
            assert_eq!(reply.text, "retried");
            let requests = server.requests();
            assert_eq!(requests.len(), 2);
            let name = if anthropic {
                "x-api-key"
            } else {
                "authorization"
            };
            let expected = |key: &str| {
                if anthropic {
                    key.to_owned()
                } else {
                    format!("Bearer {key}")
                }
            };
            assert!(
                header(&requests[0], name).as_deref() == Some(expected("sk-original").as_str())
            );
            assert!(header(&requests[1], name) == replacement.map(expected));
            for secret in ["sk-original", "sk-replacement", "sk-secret", "anth-secret"] {
                assert!(!notices.iter().any(|notice| notice.contains(secret)));
            }
        }
    }
}

// All account/transport fixtures are local; these tests never refresh a token or contact ChatGPT.
fn rotation_backend(dir: &Path, url: &str) -> Backend {
    llm::chatgpt::test_account(dir, false);
    let path = llm::chatgpt::credential_path(dir);
    let mut state: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let mut other = state["accounts"]["oaiapp_test"].clone();
    other["subject"] = json!("oaiapp_other");
    other["tokens"]["access_token"] = json!(llm::chatgpt::test_access("oaiapp_other"));
    state["accounts"]["oaiapp_other"] = other;
    crate::config::settings_store::write_private(&path, state.to_string().as_bytes()).unwrap();
    let mut remote = backend(ProviderKind::ChatGpt {
        user_dir: dir.into(),
        model: "account-model".into(),
    })
    .with_account("oaiapp_test".into());
    remote.chatgpt_url = Some(url.into());
    remote
}

fn codex_rotation_success() -> Script {
    Script::Sse(format!(
        "data: {}\n\n",
        json!({"type":"response.completed","response":{"status":"completed","output":[
            {"type":"message","id":"msg_rotated","role":"assistant","content":[{"type":"output_text","text":"rotated"}]}
        ]}})
    ))
}

#[test]
fn responses_upstream_503_retries_the_same_route_body_and_account() {
    for subscription in [false, true] {
        let server = fake::serve(vec![
            Script::HttpHeaders {
                status: 503,
                headers: vec![],
                body: b"upstream connect error or disconnect/reset before headers. retried and the latest reset reason: remote connection failure".to_vec(),
            },
            codex_rotation_success(),
        ]);
        let dir = tempfile::tempdir().unwrap();
        let _first_party = llm::responses::test_first_party(&server.url);
        let mut remote = if subscription {
            rotation_backend(dir.path(), &format!("{}/codex/responses", server.url))
        } else {
            backend(endpoint(&format!("{}/v1", server.url)))
                .with_protocol(Some(ApiProtocol::Responses))
        };
        let reply = remote.chat(None, &request(), 5, None).unwrap();
        assert_eq!(reply.text, "rotated");
        let requests = server.requests();
        assert_eq!(requests.len(), 2);
        let path = if subscription {
            "/codex/responses"
        } else {
            "/v1/responses"
        };
        for raw in &requests {
            assert_eq!(request_line(raw), format!("POST {path} HTTP/1.1"));
            assert_eq!(
                header(raw, "chatgpt-account-id").as_deref(),
                subscription.then_some("oaiapp_test")
            );
        }
        assert_eq!(fake::body(&requests[0]), fake::body(&requests[1]));
    }
}

#[test]
fn chatgpt_portable_failover_pins_backend_and_replays_next_request() {
    let dir = tempfile::tempdir().unwrap();
    let server = fake::serve(vec![
        fake::json(401, &json!({"error":{"message":"rejected"}})),
        codex_rotation_success(),
        codex_rotation_success(),
    ]);
    let mut remote = rotation_backend(dir.path(), &server.url);
    // Constructors generate transport affinity IDs even without an owning session.
    // Such an ID must not make a portable request look persistently bound.
    assert!(remote.session_id().is_some());
    assert!(!remote.session_bound);
    let mut chat = request();
    let reply = remote.chat(None, &chat, 5, None).unwrap();
    assert_eq!(reply.text, "rotated");
    assert!(!reply.provider_content.is_empty());
    assert_eq!(remote.account_id(), Some("oaiapp_other"));
    chat.messages.push(llm::assistant_message(&reply));
    chat.messages
        .push(json!({"role":"user","content":"continue"}));
    remote.chat(None, &chat, 5, None).unwrap();
    let requests = server.requests();
    assert_eq!(requests.len(), 3);
    for (raw, expected) in requests
        .iter()
        .zip(["oaiapp_test", "oaiapp_other", "oaiapp_other"])
    {
        assert_eq!(header(raw, "chatgpt-account-id").as_deref(), Some(expected));
        assert_eq!(
            header(raw, "authorization"),
            Some(format!("Bearer {}", llm::chatgpt::test_access(expected)))
        );
    }
}

/// An access token for `oaiapp_test` on `plan`.
fn plan_token(plan: &str) -> String {
    use base64::Engine;
    let encode = |value: String| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(value);
    format!(
        "{}.{}.sig",
        encode("{}".into()),
        encode(
            json!({"https://api.openai.com/auth":{"chatgpt_account_id":"oaiapp_test","chatgpt_plan_type":plan}})
                .to_string()
        )
    )
}

#[test]
fn chatgpt_refusal_after_a_plan_upgrade_renews_the_sign_in_instead_of_failing() {
    for (status, body) in [
        (401, json!({"error":{"message":"rejected"}})),
        (
            429,
            json!({"error":{"type":"usage_limit_reached","message":"The usage limit has been reached"}}),
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let server = fake::serve(vec![fake::json(status, &body), codex_rotation_success()]);
        let upgraded = plan_token("plus");
        let tokens = fake::serve(vec![fake::json(
            200,
            &json!({"access_token":upgraded,"refresh_token":"rotated","token_type":"Bearer","expires_in":3600}),
        )]);
        let mut remote = rotation_backend(dir.path(), &server.url);
        remote.chatgpt_token_url = Some(tokens.url.clone());
        let mut notices = Vec::new();
        let reply = remote
            .chat_with_control(
                None,
                &request(),
                5,
                None,
                &mut |notice| notices.push(notice.to_owned()),
                Arc::new(AtomicBool::new(false)),
            )
            .unwrap();
        assert_eq!(reply.text, "rotated", "HTTP {status}");
        assert!(
            notices
                .iter()
                .any(|n| n.contains("ChatGPT plan changed to plus")),
            "HTTP {status}: {notices:?}"
        );
        // The same account retries with the renewed token; nothing failed over or signed out.
        assert_eq!(remote.account_id(), Some("oaiapp_test"));
        let requests = server.requests();
        assert_eq!(requests.len(), 2);
        assert_eq!(
            header(&requests[1], "authorization"),
            Some(format!("Bearer {upgraded}"))
        );
        assert_eq!(tokens.requests().len(), 1);
    }
}

#[test]
fn chatgpt_failover_refuses_bound_cache_and_existing_native_history() {
    for binding in ["session", "cache", "native"] {
        let dir = tempfile::tempdir().unwrap();
        let server = fake::serve(vec![fake::json(
            401,
            &json!({"error":{"message":"rejected"}}),
        )]);
        let mut remote = rotation_backend(dir.path(), &server.url);
        let mut chat = request();
        match binding {
            "session" => remote = remote.with_session_id("existing-session"),
            "cache" => remote.prompt_cache_key = Some("existing-namespace".into()),
            "native" => {
                let scope = llm::model_config::native_replay_scope(
                    "responses",
                    &server.url,
                    None,
                    Some("oaiapp_test"),
                    None,
                    &[],
                );
                chat.messages.push(json!({"role":"assistant","content":"prior reply",
                    "dial_provider_content":[{"type":"dial_response_item","scope":scope,
                        "item":{"type":"reasoning","id":"rs_A","summary":[],"encrypted_content":"opaque-A"}}]}));
            }
            _ => unreachable!(),
        }
        let error = remote.chat(None, &chat, 5, None).unwrap_err();
        assert!(
            error.to_string().contains("account failover refused"),
            "{error:#}"
        );
        assert_eq!(remote.account_id(), Some("oaiapp_test"));
        assert_eq!(
            server.requests().len(),
            1,
            "must not dispatch as B: {binding}"
        );
    }
}

#[test]
fn chatgpt_failover_preserves_account_allowlist() {
    let dir = tempfile::tempdir().unwrap();
    let server = fake::serve(vec![fake::json(
        401,
        &json!({"error":{"message":"rejected"}}),
    )]);
    let mut remote = rotation_backend(dir.path(), &server.url);
    let config = crate::config::types::Config {
        chatgpt_allowed_accounts: Some(["oaiapp_test".to_owned()].into()),
        ..Default::default()
    };
    remote = remote.with_steering(&config);
    assert!(remote.chat(None, &request(), 5, None).is_err());
    assert_eq!(remote.account_id(), Some("oaiapp_test"));
    assert_eq!(server.requests().len(), 1);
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
fn tool_dialect_frame_table_covers_every_selectable_dialect() {
    use llm::tool_dialect::ToolDialect;
    let mut table: Vec<&str> = TOOL_DIALECT_FRAMES.iter().map(|(name, _)| *name).collect();
    let mut names = ToolDialect::NAMES.to_vec();
    table.sort_unstable();
    names.sort_unstable();
    assert_eq!(
        table, names,
        "every selectable dialect needs one captured frame"
    );
    assert_eq!(ToolDialect::ALL.len(), ToolDialect::NAMES.len());
    for dialect in ToolDialect::ALL {
        let name = serde_json::to_value(dialect).unwrap();
        assert!(
            ToolDialect::NAMES.contains(&name.as_str().unwrap()),
            "{dialect:?}"
        );
    }
}

#[test]
fn every_dialect_hides_its_frame_from_the_stream_and_replays_arguments_on_the_wire() {
    for (name, frame) in TOOL_DIALECT_FRAMES {
        let dialect = dialect_named(name);
        let tools = vec![read_tool_definition()];
        let text = format!("{}{frame}", reasoning_frame(dialect));
        let stream = sse_stream(&text.chars().map(String::from).collect::<Vec<_>>());
        let server = fake::serve(vec![Script::Sse(stream), ok("the file says apricot")]);
        let mut local =
            backend(endpoint(&format!("{}/v1", server.url))).with_profile(dialect_profile(dialect));
        let mut req = request();
        req.tools = tools;
        let mut visible = String::new();
        let reply = local
            .chat(
                None,
                &req,
                5,
                Some(&mut |piece| {
                    visible.push_str(piece);
                    true
                }),
            )
            .unwrap();
        assert!(
            visible.trim().is_empty(),
            "{name}: frame leaked: {visible:?}"
        );
        assert!(reply.text_calls_lifted, "{name}");
        assert_eq!(
            reply.reasoning, "plan",
            "{name}: reasoning mixed with calls"
        );
        assert_eq!(reply.tool_calls.len(), 1, "{name}: {reply:?}");
        assert_eq!(reply.tool_calls[0].name, "read", "{name}");
        assert_eq!(
            reply.tool_calls[0].arguments,
            json!({"path":"<think>file","limit":2}),
            "{name}"
        );
        assert_eq!(
            reply.wire_form,
            llm::messages::WireForm::Dialect(dialect),
            "{name}"
        );
        req.messages.push(llm::assistant_message(&reply));
        req.messages
            .push(llm::tool_message(&reply.tool_calls[0].id, "apricot"));
        assert_eq!(
            local.chat(None, &req, 5, None).unwrap().text,
            "the file says apricot",
            "{name}"
        );
        let requests = server.requests();
        let first = fake::body(&requests[0]);
        assert_eq!(first["tools"], json!([]), "{name}");
        assert!(
            first["messages"][0]["content"]
                .as_str()
                .unwrap()
                .contains("read"),
            "{name}"
        );
        let second = fake::body(&requests[1]);
        let messages = second["messages"].as_array().unwrap();
        assert_eq!(second["tools"], json!([]), "{name}");
        assert!(
            messages
                .iter()
                .all(|m| m.get("tool_calls").is_none() && m["role"] != "tool"),
            "{name}"
        );
        assert_eq!(messages.last().unwrap()["role"], "user", "{name}");
        assert!(
            messages.last().unwrap()["content"]
                .as_str()
                .unwrap()
                .contains("apricot"),
            "{name}"
        );
        let replayed = messages
            .iter()
            .find(|m| m["role"] == "assistant")
            .and_then(|m| m["content"].as_str())
            .unwrap();
        assert!(
            replayed.contains("<think>file"),
            "{name}: arguments lost on replay: {replayed}"
        );
        assert_eq!(
            req.messages.last().unwrap()["role"],
            "tool",
            "{name}: history rewritten"
        );
    }
}

#[test]
fn every_dialect_keeps_plain_answers_as_text_on_streamed_and_plain_chat() {
    let answer = "the file says apricot";
    for (name, _) in TOOL_DIALECT_FRAMES {
        let dialect = dialect_named(name);
        let pieces: Vec<String> = answer.chars().map(String::from).collect();
        let server = fake::serve(vec![Script::Sse(sse_stream(&pieces)), ok(answer)]);
        let mut local =
            backend(endpoint(&format!("{}/v1", server.url))).with_profile(dialect_profile(dialect));
        let mut req = request();
        req.tools = vec![read_tool_definition()];
        let mut visible = String::new();
        let streamed = local
            .chat(
                None,
                &req,
                5,
                Some(&mut |piece| {
                    visible.push_str(piece);
                    true
                }),
            )
            .unwrap();
        let plain = local.chat(None, &req, 5, None).unwrap();
        for reply in [&streamed, &plain] {
            assert_eq!(reply.text, answer, "{name}");
            assert!(
                reply.tool_calls.is_empty() && !reply.text_calls_lifted,
                "{name}: {reply:?}"
            );
        }
        assert_eq!(visible, answer, "{name}");
    }
}

#[test]
fn every_dialect_delivers_an_unoffered_frame_as_text_and_never_executes_it() {
    for (name, frame) in TOOL_DIALECT_FRAMES {
        let dialect = dialect_named(name);
        let frame = frame.replace("read", "not_offered");
        let server = fake::serve(vec![Script::Sse(sse_stream(std::slice::from_ref(&frame)))]);
        let mut local =
            backend(endpoint(&format!("{}/v1", server.url))).with_profile(dialect_profile(dialect));
        let mut req = request();
        req.tools = vec![read_tool_definition()];
        let mut visible = String::new();
        let reply = local
            .chat(
                None,
                &req,
                5,
                Some(&mut |piece| {
                    visible.push_str(piece);
                    true
                }),
            )
            .unwrap();
        assert_eq!(reply.text, frame, "{name}");
        assert_eq!(visible, reply.text, "{name}");
        assert!(reply.tool_calls.is_empty(), "{name}");
    }
}

#[test]
fn unoffered_frame_after_leading_unicode_whitespace_stays_text_across_chunks() {
    let pieces = [
        "\u{3000}",
        "<tool",
        "_call>{\"name\":\"not_offered\",\"arguments\":{}}</tool_call>",
    ];
    let server = fake::serve(vec![Script::Sse(sse_stream(&pieces.map(String::from)))]);
    let mut local = backend(endpoint(&format!("{}/v1", server.url)))
        .with_profile(dialect_profile(llm::tool_dialect::ToolDialect::Qwen3));
    let mut req = request();
    req.tools = vec![read_tool_definition()];
    let mut visible = String::new();
    let reply = local
        .chat(
            None,
            &req,
            5,
            Some(&mut |piece| {
                visible.push_str(piece);
                true
            }),
        )
        .unwrap();
    assert_eq!(reply.text, pieces.concat());
    assert_eq!(visible, reply.text);
    assert!(reply.tool_calls.is_empty());
}

#[test]
fn every_dialect_training_example_extends_the_request_sent_on_the_wire() {
    for (name, frame) in TOOL_DIALECT_FRAMES {
        let dialect = dialect_named(name);
        let server = fake::serve(vec![ok(frame)]);
        let mut local =
            backend(endpoint(&format!("{}/v1", server.url))).with_profile(dialect_profile(dialect));
        let mut req = request();
        req.tools = vec![read_tool_definition()];
        let reply = local.chat(None, &req, 5, None).unwrap();
        assert_eq!(
            reply.wire_form,
            llm::messages::WireForm::Dialect(dialect),
            "{name}"
        );
        let example = reply
            .wire_form
            .training_example(&req.messages, &req.tools, llm::assistant_message(&reply))
            .unwrap_or_else(|error| panic!("{name}: {error:#}"));
        let captured = fake::body(&server.requests()[0]);
        let sent = captured["messages"].as_array().unwrap();
        let trained = example["messages"].as_array().unwrap();
        assert_eq!(&trained[..sent.len()], sent.as_slice(), "{name}");
        assert_eq!(example["tools"], captured["tools"], "{name}");
    }
}

/// Reference frames, one per selectable dialect, as an illustrative example of the emitted text
/// for `read {"path": "<think>file", "limit": 2}`. They are hand-written from each dialect's
/// documented grammar, not recorded from a model. Adding a dialect requires a row here; the
/// coverage test fails until the table names every entry of `ToolDialect::NAMES`.
const TOOL_DIALECT_FRAMES: &[(&str, &str)] = &[
    (
        "qwen3",
        "<tool_call>\n{\"name\": \"read\", \"arguments\": {\"path\": \"<think>file\", \"limit\": 2}}\n</tool_call>",
    ),
    (
        "qwen3-coder",
        "<tool_call>\n<function=read>\n<parameter=path>\n<think>file\n</parameter>\n<parameter=limit>\n2\n</parameter>\n</function>\n</tool_call>",
    ),
    (
        "mistral",
        r#"[TOOL_CALLS][{"name": "read", "arguments": {"path": "<think>file", "limit": 2}}]"#,
    ),
    (
        "llama-json",
        r#"<|python_tag|>{"name": "read", "parameters": {"path": "<think>file", "limit": 2}}"#,
    ),
    (
        "deep-seek",
        "<｜tool▁calls▁begin｜><｜tool▁call▁begin｜>function<｜tool▁sep｜>read\n```json\n{\"path\": \"<think>file\", \"limit\": 2}\n```<｜tool▁call▁end｜><｜tool▁calls▁end｜>",
    ),
    (
        "kimi",
        r#"<|tool_calls_section_begin|><|tool_call_begin|>functions.read:0<|tool_call_argument_begin|>{"path": "<think>file", "limit": 2}<|tool_call_end|><|tool_calls_section_end|>"#,
    ),
    (
        "inkling",
        r#"<|message_model|>read<|content_invoke_tool_json|>{"name":"read","args":{"path":"<think>file","limit":2}}<|end_message|>"#,
    ),
    (
        "harmony",
        r#"<|start|>assistant to=functions.read<|channel|>commentary json<|message|>{"path": "<think>file", "limit": 2}<|call|>"#,
    ),
    (
        "glm",
        "<tool_call>read\n<arg_key>path</arg_key>\n<arg_value><think>file</arg_value>\n<arg_key>limit</arg_key>\n<arg_value>2</arg_value>\n</tool_call>",
    ),
    ("pythonic", r#"[read(path="<think>file", limit=2)]"#),
    (
        "fenced-json",
        "```json\n{\"name\": \"read\", \"arguments\": {\"path\": \"<think>file\", \"limit\": 2}}\n```",
    ),
];

fn dialect_named(name: &str) -> llm::tool_dialect::ToolDialect {
    serde_json::from_value(json!(name)).unwrap()
}

/// Reasoning the model emits before its frame. Inkling has its own thinking frame; every other
/// dialect uses the generic `<think>` tags, which the healer turns into reasoning.
fn reasoning_frame(dialect: llm::tool_dialect::ToolDialect) -> &'static str {
    if dialect == llm::tool_dialect::ToolDialect::Inkling {
        "<|message_model|><|content_thinking|>plan<|end_message|>"
    } else {
        "<think>plan</think>"
    }
}

fn dialect_profile(dialect: llm::tool_dialect::ToolDialect) -> llm::profiles::ModelProfile {
    let mut profile = llm::profiles::ModelProfile::minimal("llama-cpp", "gpt-x");
    profile.tool_dialect = Some(dialect);
    profile
}

fn read_tool_definition() -> serde_json::Value {
    json!({"type":"function","function":{"name":"read","parameters":{"type":"object","properties":{"path":{"type":"string"},"limit":{"type":"integer"}}}}})
}

/// An SSE body with one chunk per piece and a final `stop`.
fn sse_stream(pieces: &[String]) -> String {
    let mut stream = String::new();
    for piece in pieces {
        stream += &format!(
            "data: {}\n\n",
            json!({"choices":[{"delta":{"content":piece}}]})
        );
    }
    stream += "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
    stream
}

#[test]
fn image_references_reach_both_provider_wire_formats() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let root = tempfile::tempdir().unwrap();
    let png = STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aY4cAAAAASUVORK5CYII=").unwrap();
    std::fs::write(root.path().join("tiny.png"), &png).unwrap();
    let mut reference =
        llm::images::user_attachment(root.path(), std::path::Path::new("tiny.png")).unwrap();
    reference["show_path"] = json!(true);
    let label = r#"[Attached image file: "tiny.png"]"#;
    let message = json!({
        "role": "user",
        "content": "Describe @tiny.png",
        "dial_images": [reference],
    });
    assert!(!message.to_string().contains("base64"));
    for (anthropic, vision) in [
        (false, Some(true)),
        (true, Some(true)),
        (false, None),
        (true, None),
    ] {
        let response = if anthropic {
            fake::json(
                200,
                &json!({"content":[{"type":"text","text":"pixel"}],"stop_reason":"end_turn"}),
            )
        } else {
            ok("pixel")
        };
        let server = fake::serve(vec![response]);
        let kind = if anthropic {
            anthropic_endpoint(&server.url)
        } else {
            endpoint(&server.url)
        };
        let mut remote = backend(kind).with_metadata(llm::catalog::ModelMetadata {
            vision,
            ..Default::default()
        });
        let mut req = request();
        req.messages = vec![message.clone()];
        assert_eq!(remote.chat(None, &req, 5, None).unwrap().text, "pixel");
        let body = fake::body(&server.requests()[0]);
        let parts = body["messages"][0]["content"].as_array().unwrap();
        assert_eq!(parts[1]["text"], label);
        let image = &parts[2];
        let observation = remote.wire_observation().unwrap();
        assert_eq!(observation.boundary, "final_provider_wire");
        assert!(observation.payload_bytes > png.len());
        assert_eq!(
            observation.payload_sha256,
            format!(
                "{:x}",
                <sha2::Sha256 as sha2::Digest>::digest(serde_json::to_vec(&body).unwrap())
            )
        );
        if anthropic {
            assert_eq!(image["type"], "image");
            assert_eq!(image["source"]["media_type"], "image/png");
            assert_eq!(image["source"]["data"], STANDARD.encode(&png));
        } else {
            assert_eq!(image["type"], "image_url");
            assert_eq!(
                image["image_url"]["url"],
                format!("data:image/png;base64,{}", STANDARD.encode(&png))
            );
        }
        assert!(!body.to_string().contains("dial_images"));
    }
    let server = fake::serve(vec![ok("text only")]);
    let mut remote = backend(endpoint(&server.url)).with_metadata(llm::catalog::ModelMetadata {
        vision: Some(false),
        ..Default::default()
    });
    let mut req = request();
    req.messages = vec![message];
    let mut notices = Vec::new();
    remote
        .chat_with_control(
            None,
            &req,
            5,
            None,
            &mut |text| notices.push(text.to_owned()),
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
    assert!(
        notices
            .iter()
            .any(|notice| notice.contains("cannot view images"))
    );
    let content = fake::body(&server.requests()[0])["messages"][0]["content"].clone();
    assert!(content.as_str().unwrap().starts_with("Describe @tiny.png"));
    let text = content.as_str().unwrap();
    assert!(
        text.contains("not viewable by this model") && text.contains("image/png"),
        "{text}"
    );
    assert!(!content.to_string().contains("image_url"));
    assert!(!text.contains("Attached image file"));
}
#[test]
fn anthropic_opus_receives_screenshot_pixels_after_tool_results() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_pixel(32, 32, image::Rgb([12u8, 143, 201]))
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let png = png.into_inner();
    let screenshot = llm::images::inline_attachment(&png).unwrap();
    let endpoint_reply =
        json!({"content":[{"type":"text","text":"received"}],"stop_reason":"end_turn"});
    let server = fake::serve(vec![
        Script::Sse(anthropic_sse(&thinking_tool_events())),
        fake::json(200, &endpoint_reply),
        fake::json(200, &endpoint_reply),
    ]);
    let mut remote = backend(ProviderKind::AnthropicEndpoint {
        base_url: server.url.clone(),
        model: "claude-opus-4-6".into(),
        api_key: None,
    });
    let mut req = request();
    req.tools = vec![read_tool_definition()];
    let reply = remote.chat(None, &req, 5, Some(&mut |_| true)).unwrap();
    let call = &reply.tool_calls[0];
    let mut result = llm::tool_message(&call.id, "Screenshot captured");
    result["dial_images"] = json!([screenshot]);
    req.messages.push(llm::assistant_message(&reply));
    req.messages.push(result);

    remote.chat(None, &req, 5, None).unwrap();
    let mut text_only = remote.with_metadata(llm::catalog::ModelMetadata {
        vision: Some(false),
        ..Default::default()
    });
    let mut notices = Vec::new();
    text_only
        .chat_with_control(
            None,
            &req,
            5,
            None,
            &mut |notice| notices.push(notice.to_owned()),
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
    assert!(notices.iter().any(|n| n.contains("cannot view images")));

    let requests = server.requests();
    assert_eq!(requests.len(), 3);
    for (request, vision) in requests[1..].iter().zip([true, false]) {
        let body = fake::body(request);
        let messages = body["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 4);
        assert_eq!(messages[1]["content"][0]["signature"], "signed-block");
        assert_eq!(messages[2]["role"], "user");
        let result = &messages[2]["content"][0];
        assert_eq!(result["type"], "tool_result");
        assert_eq!(result["tool_use_id"], call.id);
        assert_eq!(result["content"], "Screenshot captured");
        assert_eq!(messages[3]["role"], "user");
        let content = &messages[3]["content"];
        if vision {
            assert_eq!(content.as_array().unwrap().len(), 1);
            assert_eq!(content[0]["type"], "image");
            assert_eq!(content[0]["source"]["type"], "base64");
            assert_eq!(content[0]["source"]["media_type"], "image/png");
            let sent = STANDARD
                .decode(content[0]["source"]["data"].as_str().unwrap())
                .unwrap();
            assert_eq!(sent, png);
        } else {
            // Anthropic's cache marker can wrap plain text in a text block.
            let text = if let Some(blocks) = content.as_array() {
                assert_eq!(blocks.len(), 1);
                assert_eq!(blocks[0]["type"], "text");
                blocks[0]["text"].as_str().unwrap()
            } else {
                content.as_str().unwrap()
            };
            assert!(text.contains("not viewable by this model"));
        }
        assert!(!body.to_string().contains("dial_images"));
    }
}
#[test]
fn stale_image_notice_is_once_per_conversation_with_stable_wire_history() {
    let root = tempfile::tempdir().unwrap();
    let image = root.path().join("shot.png");
    std::fs::write(&image, b"\x89PNG\r\n\x1a\noriginal").unwrap();
    let reference = llm::images::attachment(root.path(), Path::new("shot.png")).unwrap();
    std::fs::write(&image, b"\x89PNG\r\n\x1a\nreplacement").unwrap();
    let server = fake::serve(vec![ok("first"), ok("second"), ok("third")]);
    let mut remote = backend(endpoint(&server.url)).with_session_id("one");
    let mut req = request();
    req.messages = vec![json!({"role":"user","content":"inspect","dial_images":[reference]})];
    let mut notices = Vec::new();
    // Compaction and ordinary requests share notice state.
    remote.prepare_compaction_request(&req, &mut |n| notices.push(n.to_owned()));
    for _ in 0..2 {
        remote
            .chat_with_control(
                None,
                &req,
                5,
                None,
                &mut |n| notices.push(n.to_owned()),
                Arc::new(AtomicBool::new(false)),
            )
            .unwrap();
    }
    assert_eq!(notices.len(), 1);
    remote = remote.with_session_id("two");
    remote
        .chat_with_control(
            None,
            &req,
            5,
            None,
            &mut |n| notices.push(n.to_owned()),
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
    assert_eq!(notices.len(), 2, "a new conversation gets its own warning");
    let requests = server.requests();
    assert_eq!(
        fake::body(&requests[0])["messages"],
        fake::body(&requests[1])["messages"]
    );
    let content = fake::body(&requests[0])["messages"][0]["content"].clone();
    assert_eq!(
        content,
        "inspect\n\n[Image unavailable: shot.png; changed; reattach]"
    );
    assert!(!fake::body(&requests[0]).to_string().contains("image_url"));
}

#[cfg(unix)]
#[test]
fn local_chat_projects_system_messages_without_rewriting_the_request() {
    let root = tempfile::tempdir().unwrap();
    let model = root.path().join("model");
    std::fs::create_dir(&model).unwrap();
    let mut local = Backend::new(
        ProviderKind::Local {
            model_dir: model.to_string_lossy().into_owned(),
        },
        server::fixtures::fake_python(root.path()),
        30,
    );
    local
        .prepare_local_model(Arc::new(AtomicBool::new(false)))
        .unwrap();
    let origin = local.server.as_ref().unwrap().base_url().to_owned();
    let mut req = request();
    req.messages = vec![
        json!({"role":"system","content":"policy"}),
        json!({"role":"system","content":"workspace"}),
        json!({"role":"user","content":"hello"}),
        json!({"role":"system","content":"guidance","dial_transient":true}),
    ];
    let original = req.messages.clone();
    for streaming in [false, true] {
        let mut on_text = |_: &str| true;
        local
            .chat(None, &req, 5, streaming.then_some(&mut on_text))
            .unwrap();
    }
    assert_eq!(local.server.as_ref().unwrap().base_url(), origin);
    let info: serde_json::Value =
        serde_json::from_slice(&std::fs::read(model.join("info.json")).unwrap()).unwrap();
    let requests = info["requests"].as_array().unwrap();
    assert_eq!(
        requests.len(),
        3,
        "warmup plus plain and streaming requests"
    );
    for wire in &requests[1..] {
        assert_eq!(
            wire["messages"],
            json!([
                {"role":"system","content":"policy\n\nworkspace"},
                {"role":"user","content":"hello"},
                {"role":"user","content":"guidance"},
            ])
        );
    }
    assert_eq!(req.messages, original);
}

/// A loopback Chat Completions endpoint (LM Studio, llama-server) gets the same local projection
/// as a managed local model: one merged initial system prefix, later instructions as users at
/// their original boundary, tool history untouched, and the canonical request unmodified. Plain
/// and streaming dispatch both go through the projection.
#[test]
fn local_endpoint_chat_projects_system_messages_on_plain_and_streaming_requests() {
    let tool_call = json!({
        "role": "assistant",
        "content": null,
        "tool_calls": [{"id": "call_1", "type": "function",
            "function": {"name": "read", "arguments": "{\"path\":\"a.rs\"}"}}]
    });
    let tool_result = json!({"role": "tool", "tool_call_id": "call_1", "content": "file body"});
    let mut req = request();
    req.messages = vec![
        json!({"role":"system","content":"policy"}),
        json!({"role":"developer","content":"workspace"}),
        json!({"role":"user","content":"hello"}),
        json!({"role":"system","content":"guidance","dial_transient":true}),
        tool_call.clone(),
        tool_result.clone(),
        json!({"role":"system","content":"late note"}),
    ];
    let original = req.messages.clone();
    let expected = json!([
        {"role":"system","content":"policy\n\nworkspace"},
        {"role":"user","content":"hello"},
        {"role":"user","content":"guidance"},
        tool_call,
        tool_result,
        {"role":"user","content":"late note"},
    ]);
    let ok_stream = format!(
        "data: {}\n\ndata: [DONE]\n\n",
        json!({"choices": [{"delta": {"content": "ok"}, "finish_reason": "stop"}]})
    );
    for streaming in [false, true] {
        let script = if streaming {
            Script::Sse(ok_stream.clone())
        } else {
            ok("ok")
        };
        let server = fake::serve(vec![script]);
        let mut remote = backend(endpoint(&format!("{}/v1", server.url)));
        let mut on_text = |_: &str| true;
        let reply = remote
            .chat(None, &req, 5, streaming.then_some(&mut on_text))
            .unwrap();
        assert_eq!(reply.text, "ok");
        let requests = server.requests();
        assert_eq!(requests.len(), 1, "streaming={streaming}: one dispatch");
        assert_eq!(
            fake::body(&requests[0])["messages"],
            expected,
            "streaming={streaming}"
        );
        assert_eq!(req.messages, original, "streaming={streaming}");
    }
}

#[test]
fn osaurus_streamed_tools_keep_dial_in_control_and_preserve_cache_prefix() {
    let frames = [
        json!({"choices":[{"delta":{"role":"assistant"}}]}),
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","type":"function"}]}}]}),
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"name":"lookup"}}]}}]}),
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"{\"key\":"}}]}}]}),
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"x\"}"}}]}}]}),
        json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]}),
    ];
    let stream = frames
        .iter()
        .map(|frame| format!("data: {frame}\n\n"))
        .collect::<String>()
        + "data: [DONE]\n\n";
    let server = fake::serve(vec![Script::Sse(stream), ok("done")]);
    let mut remote = backend(endpoint(&format!("{}/v1", server.url)))
        .with_profile(llm::profiles::ModelProfile::minimal("osaurus", "gpt-x"));
    let mut req = request();
    req.messages = vec![
        json!({"role":"system","content":"Stable policy"}),
        json!({"role":"developer","content":"Stable workspace"}),
        json!({"role":"user","content":"Look up x"}),
    ];
    req.tools = vec![json!({"type":"function","function":{"name":"lookup",
        "parameters":{"type":"object","properties":{"key":{"type":"string"}},"required":["key"]}}})];
    let original = req.messages.clone();
    let reply = remote.chat(None, &req, 5, Some(&mut |_| true)).unwrap();
    assert_eq!(reply.tool_calls.len(), 1);
    let call = &reply.tool_calls[0];
    assert_eq!(call.name, "lookup");
    assert_eq!(call.arguments, json!({"key":"x"}));
    assert!(!call.malformed_arguments);
    assert_eq!(req.messages, original);
    req.messages.push(json!({"role":"assistant","content":null,"tool_calls":[{
        "id":call.id,"type":"function","function":{"name":call.name,"arguments":call.arguments.to_string()}
    }]}));
    req.messages
        .push(json!({"role":"tool","tool_call_id":call.id,"content":"Dial-approved result"}));
    assert_eq!(remote.chat(None, &req, 5, None).unwrap().text, "done");
    let requests = server.requests();
    assert_eq!(
        requests.len(),
        2,
        "one dispatch per Dial turn, no autonomous tool loop"
    );
    for request in &requests {
        assert!(request_line(request).starts_with("POST /v1/chat/completions "));
        let body = fake::body(request);
        for extension in [
            "session_id",
            "cache_prompt",
            "id_slot",
            "chat_template_kwargs",
            "ttl",
        ] {
            assert!(body.get(extension).is_none(), "no speculative {extension}");
        }
    }
    let first = fake::body(&requests[0]);
    let second = fake::body(&requests[1]);
    assert_eq!(first["tools"], second["tools"]);
    let prefix = first["messages"].as_array().unwrap();
    assert_eq!(
        second["messages"].as_array().unwrap()[..prefix.len()],
        prefix[..]
    );
}

#[test]
fn osaurus_stream_callback_cancellation_is_not_replayed() {
    let server = fake::serve(vec![Script::Sse(format!(
        "data: {}\n\ndata: [DONE]\n\n",
        json!({"choices":[{"delta":{"content":"hello"},"finish_reason":"stop"}]})
    ))]);
    let mut remote = backend(endpoint(&format!("{}/v1", server.url)))
        .with_profile(llm::profiles::ModelProfile::minimal("osaurus", "gpt-x"));
    let error = remote
        .chat(None, &request(), 5, Some(&mut |_| false))
        .unwrap_err();
    assert!(error.is::<llm::Interrupted>(), "{error:#}");
    assert_eq!(
        server.requests().len(),
        1,
        "cancellation must not replay inference"
    );
}

#[cfg(unix)]
#[test]
fn managed_mlx_template_thinking_reaches_chat_without_local_hints() {
    for vision in [true, false] {
        for thinking in [Some(true), Some(false), None] {
            let root = tempfile::tempdir().unwrap();
            let model = root.path().join("model");
            std::fs::create_dir(&model).unwrap();
            let config = if vision {
                json!({"vision_config": {}})
            } else {
                json!({})
            };
            std::fs::write(model.join("config.json"), config.to_string()).unwrap();
            let model_dir = model.to_string_lossy().into_owned();
            let mut kwargs = serde_json::Map::from_iter([("other".into(), json!(1))]);
            if let Some(thinking) = thinking {
                kwargs.insert("enable_thinking".into(), json!(thinking));
            }
            let mut profile = llm::profiles::ModelProfile::minimal("mlx", &model_dir);
            profile.local_sampling = Some(llm::local_sampling::LocalSampling {
                chat_template_kwargs: Some(kwargs.clone()),
                ..Default::default()
            });
            let mut local = Backend::new(
                ProviderKind::Local { model_dir },
                server::fixtures::fake_python(root.path()),
                30,
            )
            .with_profile(profile);
            let reply = local.chat(None, &request(), 5, None).unwrap();
            assert_eq!(reply.text, "pong");
            let info: serde_json::Value =
                serde_json::from_slice(&std::fs::read(model.join("info.json")).unwrap()).unwrap();
            local.release();
            let requests = info["requests"].as_array().unwrap();
            assert_eq!(requests.len(), 2, "one warmup and one chat request");
            let body = &requests[1];
            if vision {
                kwargs.remove("enable_thinking");
            }
            assert_eq!(
                body.get("enable_thinking"),
                thinking.filter(|_| vision).map(|v| json!(v)).as_ref(),
                "vision={vision}, thinking={thinking:?}"
            );
            assert_eq!(body["chat_template_kwargs"], json!(kwargs));
        }
    }
}

#[test]
fn endpoint_template_thinking_without_hints_does_not_probe_or_translate() {
    let server = fake::serve(vec![ok("ok")]);
    let mut profile = llm::profiles::ModelProfile::minimal("mlx", "gpt-x");
    profile.local_sampling = Some(llm::local_sampling::LocalSampling {
        chat_template_kwargs: Some(serde_json::Map::from_iter([(
            "enable_thinking".into(),
            json!(true),
        )])),
        ..Default::default()
    });
    let mut remote = backend(endpoint(&format!("{}/v1", server.url))).with_profile(profile);
    remote.chat(None, &request(), 5, None).unwrap();
    let requests = server.requests();
    assert_eq!(requests.len(), 1, "no discovery probes before chat");
    let body = fake::body(&requests[0]);
    assert_eq!(body["chat_template_kwargs"]["enable_thinking"], true);
    assert!(body.get("enable_thinking").is_none());
}

#[cfg(unix)]
#[test]
fn a_rebuilt_backend_adopts_the_resident_server_without_reloading_the_model() {
    let root = tempfile::tempdir().unwrap();
    let model = root.path().join("model");
    std::fs::create_dir(&model).unwrap();
    let python = server::fixtures::fake_python(root.path());
    let kind = || ProviderKind::Local {
        model_dir: model.to_string_lossy().into_owned(),
    };
    let info = || -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(model.join("info.json")).unwrap()).unwrap()
    };
    let mut before = Backend::new(kind(), python.clone(), 30);
    before.chat(None, &request(), 5, None).unwrap();
    let launched = info()["pid"].clone();
    let server = before.take_resident_server().expect("a resident server");
    drop(before);

    let mut after = Backend::new(kind(), python, 30);
    after.adopt_resident_server(server);
    after.chat(None, &request(), 5, None).unwrap();
    let info = info();
    assert_eq!(info["pid"], launched, "the same server process answered");
    assert_eq!(
        info["requests"].as_array().unwrap().len(),
        3,
        "one warmup, then one request from each backend"
    );
    after.release();
}

#[cfg(unix)]
#[test]
fn idle_managed_server_unloads_and_reloads_lazily() {
    let root = tempfile::tempdir().unwrap();
    let model = root.path().join("model");
    std::fs::create_dir(&model).unwrap();
    let mut backend = Backend::new(
        ProviderKind::Local {
            model_dir: model.to_string_lossy().into_owned(),
        },
        server::fixtures::fake_python(root.path()),
        5,
    );
    assert!(!backend.release_if_idle(Duration::ZERO));
    assert_eq!(
        backend.chat(None, &request(), 5, None).unwrap().text,
        "pong"
    );
    assert!(!backend.release_if_idle(Duration::from_secs(120)));
    assert!(backend.has_resident_server());
    assert!(backend.release_if_idle(Duration::ZERO));
    assert!(!backend.has_resident_server());
    assert_eq!(
        backend.chat(None, &request(), 5, None).unwrap().text,
        "pong"
    );
    assert!(backend.has_resident_server());
}

#[cfg(unix)]
#[test]
fn failed_local_inference_preserves_diagnostics_and_restarts_before_reuse() {
    let root = tempfile::tempdir().unwrap();
    let model = root.path().join("model");
    std::fs::create_dir(&model).unwrap();
    let mut local = Backend::new(
        ProviderKind::Local {
            model_dir: model.to_string_lossy().into_owned(),
        },
        server::fixtures::fake_python(root.path()),
        30,
    );
    local.chat(None, &request(), 5, None).unwrap();
    let old: serde_json::Value =
        serde_json::from_slice(&std::fs::read(model.join("info.json")).unwrap()).unwrap();
    let processes = ["pid", "child"].map(|key| {
        let pid = old[key].as_i64().unwrap() as i32;
        let identity =
            crate::platform::procinfo::ProcId::of(pid).expect("fixture process is alive");
        (key, identity)
    });
    let mut failing = request();
    failing.messages = vec![json!({"role":"user","content":"dial-test-fail"})];
    let error = local.chat(None, &failing, 5, None).unwrap_err();
    assert!(
        format!("{error:#}").contains("test inference allocation failed"),
        "{error:#}"
    );
    assert!(
        error.downcast_ref::<llm::HttpError>().is_some(),
        "classification must survive diagnostics"
    );
    assert!(!local.server.as_ref().unwrap().is_running());
    // Signal zero also succeeds for exited grandchildren awaiting reaping by init. Check the
    // original identities instead: neither process may still be executing before the retry.
    for (key, identity) in processes {
        assert!(!identity.alive(), "{key} must be stopped before retry");
    }
    local.chat(None, &request(), 5, None).unwrap();
    let new: serde_json::Value =
        serde_json::from_slice(&std::fs::read(model.join("info.json")).unwrap()).unwrap();
    assert_ne!(old["pid"], new["pid"]);
}

#[cfg(unix)]
#[test]
fn managed_process_exit_fails_a_silent_exchange() {
    let root = tempfile::tempdir().unwrap();
    let model = root.path().join("model");
    std::fs::create_dir(&model).unwrap();
    let mut backend = Backend::new(
        ProviderKind::Local {
            model_dir: model.to_string_lossy().into_owned(),
        },
        server::fixtures::fake_python(root.path()),
        10,
    );
    let mut request = request();
    request.messages = vec![json!({"role":"user","content":"dial-test-exit"})];
    let interrupt = Arc::new(AtomicBool::new(false));
    // Give a broken monitor a bounded escape hatch, without relying on the HTTP timeout.
    let (done, wait) = std::sync::mpsc::channel::<()>();
    let error = std::thread::scope(|scope| {
        let guard = Arc::clone(&interrupt);
        scope.spawn(move || {
            if wait.recv_timeout(Duration::from_secs(8)).is_err() {
                guard.store(true, Ordering::SeqCst);
            }
        });
        let mut events = Vec::new();
        let result = backend.chat_with_control_events(
            None,
            &request,
            llm::Limits {
                timeout_secs: 0,
                interrupt,
            },
            Some(&mut |_| true),
            &mut |_| {},
            &mut |event| {
                events.push(event.clone());
                true
            },
        );
        done.send(()).unwrap_or_default();
        assert_eq!(
            events,
            [
                llm::StreamEvent::Progress(llm::ModelProgress::new(llm::InferencePhase::Loading)),
                llm::StreamEvent::WaitingForResponse,
            ]
        );
        result.unwrap_err()
    });
    assert!(
        format!("{error:#}").contains("managed model server exited during the request"),
        "{error:#}"
    );
    assert!(!backend.has_resident_server());
}

#[cfg(unix)]
#[test]
fn cancelled_local_prefill_stops_engine_that_ignores_disconnect_before_retry() {
    let root = tempfile::tempdir().unwrap();
    let model = root.path().join("model");
    std::fs::create_dir(&model).unwrap();
    let mut local = Backend::new(
        ProviderKind::Local {
            model_dir: model.to_string_lossy().into_owned(),
        },
        server::fixtures::fake_python(root.path()),
        30,
    );
    let mut stalled = request();
    stalled.messages = vec![json!({"role":"user","content":"dial-test-stall"})];
    let mut observed = false;
    let started = std::time::Instant::now();
    let error = local
        .chat_with_control_events(
            None,
            &stalled,
            llm::Limits {
                timeout_secs: 5,
                interrupt: Arc::new(AtomicBool::new(false)),
            },
            Some(&mut |_| true),
            &mut |_| {},
            &mut |event| {
                if matches!(event, llm::StreamEvent::Progress(p) if p.prompt_tokens == Some(42)) {
                    observed = true;
                    false
                } else {
                    true
                }
            },
        )
        .unwrap_err();
    assert!(observed, "cancel only after the engine has begun prefill");
    assert!(
        error.downcast_ref::<llm::Interrupted>().is_some(),
        "{error:#}"
    );
    assert!(started.elapsed() < Duration::from_secs(10));
    assert!(!local.server.as_ref().unwrap().is_running());
    local.chat(None, &request(), 5, None).unwrap();
}

#[cfg(unix)]
#[test]
fn local_vision_model_receives_pixels_and_uses_one_supervised_vlm_server() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let root = tempfile::tempdir().unwrap();
    let model = root.path().join("vision-model");
    std::fs::create_dir(&model).unwrap();
    std::fs::write(
        model.join("config.json"),
        r#"{"vision_config":{},"text_config":{}}"#,
    )
    .unwrap();
    // A real 1x1 PNG: image attachments are decoded for dimensions before they reach a model.
    let png = base64::Engine::decode(
        &base64::engine::general_purpose::STANDARD,
        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aY4cAAAAASUVORK5CYII=",
    )
    .unwrap();
    std::fs::write(root.path().join("image.png"), &png).unwrap();
    let mut local = Backend::new(
        ProviderKind::Local {
            model_dir: model.to_string_lossy().into_owned(),
        },
        server::fixtures::fake_python(root.path()),
        30,
    );
    assert!(local.accepts_image_input());
    let mut req = request();
    req.messages[0]["dial_images"] =
        json!([llm::images::attachment(root.path(), Path::new("image.png")).unwrap()]);
    let mut notices = Vec::new();
    for _ in 0..2 {
        assert_eq!(
            local
                .chat_with_control(
                    None,
                    &req,
                    5,
                    None,
                    &mut |notice| notices.push(notice.to_owned()),
                    Arc::new(AtomicBool::new(false))
                )
                .unwrap()
                .text,
            "pong"
        );
    }
    assert!(notices.is_empty(), "{notices:?}");
    let info: serde_json::Value =
        serde_json::from_slice(&std::fs::read(model.join("info.json")).unwrap()).unwrap();
    assert_eq!(info["engine"], "mlx-vlm");
    assert_eq!(info["apc"], "1");
    assert_eq!(
        info["apc_config"],
        json!({
            "APC_DISK_ENABLED": "0", "APC_NUM_BLOCKS": "256",
            "APC_MEMORY_MAX_GB": server::vision_prefix_cache_gib(),
            "APC_MEMORY_RESERVE_GB": "0.25", "APC_CHECKPOINT_ENTRIES": "4",
        })
    );
    let budget: f64 = server::vision_prefix_cache_gib().parse().unwrap();
    assert!(
        budget > 1.0,
        "a long-context snapshot must not evict the reusable checkpoint"
    );
    assert!(
        info["argv"]
            .as_array()
            .unwrap()
            .contains(&json!("--vision-cache-size=1"))
    );
    assert!(!info["argv"].as_array().unwrap().iter().any(|a| {
        a.as_str()
            .is_some_and(|s| s.starts_with("--prompt-cache-bytes="))
    }));
    let requests = info["requests"].as_array().unwrap();
    assert_eq!(
        requests.len(),
        3,
        "one warmup and two requests reuse the same server"
    );
    for wire in &requests[1..] {
        assert_eq!(wire["model"], model.to_string_lossy().as_ref());
        assert_eq!(
            wire["messages"][0]["content"][1]["image_url"]["url"],
            format!("data:image/png;base64,{}", STANDARD.encode(&png))
        );
        assert!(!wire.to_string().contains("dial_images"));
    }
    let disabled = llm::profiles::ModelProfile {
        capabilities: llm::profiles::ModelCapabilities {
            vision: Some(false),
            ..Default::default()
        },
        ..Default::default()
    };
    assert!(!local.image_input_for(Some(&disabled)));
    drop(local);
    let text = backend(ProviderKind::Local {
        model_dir: root.path().to_string_lossy().into_owned(),
    });
    assert!(!text.accepts_image_input());
}

#[cfg(unix)]
#[test]
fn vision_steering_status_and_notice_respect_manual_automatic_and_disabled_settings() {
    let shared = tempfile::tempdir().unwrap();
    let python = server::fixtures::fake_python(shared.path());
    let python = &python;
    std::thread::scope(|scope| {
        for (enabled, automatic, strength, state, notice_count) in [
            (true, false, 0.5, "bypassed", 1),
            (false, true, 0.5, "disabled", 0),
            (true, true, 0.0, "disabled", 0),
            (false, false, 0.5, "disabled", 0),
        ] {
            scope.spawn(move || {
                let root = tempfile::tempdir().unwrap();
                let model = root.path().join("vision-model");
                std::fs::create_dir(&model).unwrap();
                std::fs::write(model.join("config.json"), r#"{"vision_config":{}}"#).unwrap();
                let config = crate::config::types::Config {
                    model: model.to_string_lossy().into_owned(),
                    user_dir: root.path().join("user"),
                    state_dir: root.path().join("state"),
                    steering: crate::config::steering::Config {
                        enabled,
                        automatic,
                        strength,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                let mut local = Backend::new(
                    ProviderKind::Local {
                        model_dir: config.model.clone(),
                    },
                    python.clone(),
                    30,
                )
                .with_steering(&config);
                let mut notices = Vec::new();
                for _ in 0..2 {
                    assert_eq!(
                        local
                            .chat_with_control(
                                None,
                                &request(),
                                5,
                                None,
                                &mut |notice| notices.push(notice.to_owned()),
                                Arc::new(AtomicBool::new(false)),
                            )
                            .unwrap()
                            .text,
                        "pong"
                    );
                }
                assert_eq!(local.steering_runtime()["state"], state);
                assert_eq!(local.steering_runtime()["uses"], 0);
                assert_eq!(notices.len(), notice_count, "{notices:?}");
                assert!(!crate::llm::steering::vector_path(&config).exists());
            });
        }
    });
}

#[test]
fn costs_require_complete_usage_supported_prices_and_remote_provider() {
    let metadata = llm::catalog::ModelMetadata {
        vision: None,
        pricing: Some(llm::catalog::TokenPricing {
            prompt: 0.000001,
            completion: 0.000003,
            cache_read: None,
            cache_write: None,
        }),
        ..Default::default()
    };
    let remote = backend(endpoint("https://api.example.com")).with_metadata(metadata);
    let reply = Reply {
        text: String::new(),
        tool_calls: vec![],
        finish_reason: "stop".into(),
        prompt_tokens: Some(1000),
        completion_tokens: Some(500),
        ..Default::default()
    };
    assert!((remote.reply_cost(&reply).unwrap() - 0.0025).abs() < 1e-12);
    let local = backend(endpoint("http://localhost:1234")).with_metadata(metadata);
    assert_eq!(local.reply_cost(&reply), None);
    let mut missing = reply.clone();
    missing.prompt_tokens = None;
    assert_eq!(remote.reply_cost(&missing), None);
    assert_eq!(
        backend(endpoint("https://api.example.com")).reply_cost(&reply),
        None
    );
}

/// A hangup before any response gets a fresh connection after the bounded initial backoff.
#[test]
fn a_connection_failure_gets_a_prompt_first_retry() {
    let server = fake::serve(vec![Script::Hangup, ok("recovered")]);
    let mut remote = backend(endpoint(&server.url));
    remote.retry_backoff = Duration::from_secs(300);
    let mut notices = Vec::new();
    let started = Instant::now();
    let reply = remote
        .chat_with_control(
            None,
            &request(),
            5,
            None,
            &mut |notice| notices.push(notice.to_owned()),
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
    assert_eq!(reply.text, "recovered");
    assert_eq!(notices.len(), 1, "{notices:?}");
    let delay: f64 = notices[0]
        .split("retrying in ")
        .nth(1)
        .unwrap()
        .split('s')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    assert!((2.0..=2.5).contains(&delay), "{notices:?}");
    assert!(started.elapsed() < Duration::from_secs(60));
    assert_eq!(server.requests().len(), 2);
}

#[test]
fn bad_record_mac_alerts_retry_on_fresh_tls_connections_and_stop_at_the_bound() {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("https://{}", listener.local_addr().unwrap());
    listener.set_nonblocking(true).unwrap();
    let peer = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut connections = 0;
        while connections < 10 && Instant::now() < deadline {
            let mut stream = match listener.accept() {
                Ok((stream, _)) => stream,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                }
                Err(error) => panic!("TLS fixture accept: {error}"),
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            stream
                .set_write_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            // Consume the ClientHello, then send a real TLS fatal BadRecordMac alert.
            // No certificate is accepted and no HTTP prompt or credentials reach the peer.
            let mut header = [0u8; 5];
            stream.read_exact(&mut header).unwrap();
            assert_eq!(header[0], 0x16);
            let length = usize::from(u16::from_be_bytes([header[3], header[4]]));
            stream.read_exact(&mut vec![0; length]).unwrap();
            stream
                .write_all(&[0x15, 0x03, 0x03, 0x00, 0x02, 0x02, 0x14])
                .unwrap();
            connections += 1;
        }
        connections
    });
    let mut remote = backend(endpoint(&url));
    let mut notices = Vec::new();
    let error = remote
        .chat_with_control(
            None,
            &request(),
            5,
            None,
            &mut |notice| notices.push(notice.to_owned()),
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap_err();
    assert_eq!(peer.join().unwrap(), 10, "{error:#}");
    assert_eq!(notices.len(), 9);
    assert!(format!("{error:#}").contains("received fatal alert: BadRecordMac"));
    assert!(error.to_string().contains("failed after 10 attempts"));
}

#[test]
fn connection_failures_retry_but_healthy_silence_keeps_the_same_stream() {
    let server = fake::serve(vec![Script::Hangup, ok("reconnected")]);
    let mut remote = backend(endpoint(&server.url));
    assert_eq!(
        remote.chat(None, &request(), 5, None).unwrap().text,
        "reconnected"
    );
    assert_eq!(server.requests().len(), 2);

    let pieces = vec![
        ": thinking\n\n".into(),
        format!(
            "data: {}\n\ndata: [DONE]\n\n",
            json!({"choices":[{"delta":{"content":"after silence"},"finish_reason":"stop"}]})
        ),
    ];
    let server = fake::serve(vec![Script::SseSlow {
        pieces,
        pause: Duration::from_millis(350),
    }]);
    let mut remote = backend(endpoint(&server.url));
    let mut text = String::new();
    let mut request = request();
    request.messages[0]["content"] = json!("long prompt ".repeat(2000));
    let reply = remote
        .chat(
            None,
            &request,
            3600,
            Some(&mut |piece| {
                text.push_str(piece);
                true
            }),
        )
        .unwrap();
    assert_eq!(reply.text, "after silence");
    assert_eq!(text, "after silence");
    assert_eq!(server.requests().len(), 1);
}

#[test]
fn transient_failures_retry_with_visible_notices_and_stop_at_the_bound() {
    for status in [408, 409, 425, 429, 500, 502, 503, 504, 529] {
        let first = Script::HttpHeaders {
            status,
            headers: vec![("Retry-After", "0".into())],
            body: b"{\"error\":\"busy\"}".to_vec(),
        };
        let server = fake::serve(vec![first, ok("recovered")]);
        let mut remote = backend(endpoint(&server.url));
        let mut notices = Vec::new();
        let mut notify = |text: &str| notices.push(text.to_owned());
        assert_eq!(
            remote
                .chat_with_control(
                    None,
                    &request(),
                    5,
                    None,
                    &mut notify,
                    Arc::new(AtomicBool::new(false))
                )
                .unwrap()
                .text,
            "recovered"
        );
        assert_eq!(notices.len(), 1);
        assert_eq!(server.requests().len(), 2);
    }
    let server = fake::serve(
        (0..10)
            .map(|_| fake::json(503, &json!({"error":"busy"})))
            .collect(),
    );
    let mut remote = backend(endpoint(&server.url));
    let error = remote.chat(None, &request(), 5, None).unwrap_err();
    assert!(
        error.to_string().contains("failed after 10 attempts")
            && error.to_string().contains("Say \"continue\" to retry"),
        "{error:#}"
    );
    assert_eq!(error.downcast_ref::<llm::HttpError>().unwrap().status, 503);
    assert_eq!(server.requests().len(), 10);
}

#[test]
fn explicit_retry_limits_survive_dropping_the_steering_configuration() {
    let server = fake::serve(vec![fake::json(503, &json!({"error":"busy"}))]);
    let mut config = crate::config::types::Config::default();
    config.retry.max_attempts = 3;
    let single = crate::config::types::RetryConfig {
        max_attempts: 1,
        ..Default::default()
    };
    // Bounded probes drop steering but keep their own single-attempt limit.
    let mut probe = backend(endpoint(&server.url))
        .with_steering(&config)
        .without_steering()
        .with_retry(single);
    let error = probe.chat(None, &request(), 5, None).unwrap_err();
    assert!(
        error.to_string().contains("failed after 1 attempts"),
        "{error:#}"
    );
    assert_eq!(server.requests().len(), 1);
}

#[test]
fn manual_retry_skips_automatic_and_explicit_waits_without_leaking_into_other_attempts() {
    let server = fake::serve(vec![
        fake::json(503, &json!({"error":"busy"})),
        Script::HttpHeaders {
            status: 429,
            headers: vec![("Retry-After", "300".into())],
            body: b"{}".to_vec(),
        },
        ok("recovered"),
    ]);
    // Exercise the production interval; test builds default to a short one.
    let mut remote = Backend::new(endpoint(&server.url), PathBuf::new(), 5).with_retry(
        crate::config::types::RetryConfig {
            max_elapsed_secs: 0,
            ..Default::default()
        },
    );
    remote.retry_backoff = Duration::from_secs(300);
    let control = remote.retry_control();
    assert!(!control.request_now());
    let mut notices = Vec::new();
    let mut phases = Vec::new();
    let reply = remote
        .chat_with_control_events(
            None,
            &request(),
            llm::Limits {
                timeout_secs: 5,
                interrupt: Arc::new(AtomicBool::new(false)),
            },
            None,
            &mut |notice| notices.push(notice.to_owned()),
            &mut |event| {
                if let llm::StreamEvent::Retry { waiting } = event {
                    phases.push(*waiting);
                    assert_eq!(control.request_now(), *waiting);
                    assert!(
                        !control.request_now(),
                        "no duplicate or future retry requests"
                    );
                }
                true
            },
        )
        .unwrap();
    assert_eq!(reply.text, "recovered");
    assert_eq!(phases, [true, false, true, false]);
    assert_eq!(server.requests().len(), 3);
    assert_eq!(notices.len(), 2);
    assert!(notices[0].contains("(automatic backoff): "), "{notices:?}");
    assert!(notices[1].contains("(provider hint): "), "{notices:?}");
    let automatic_delay: f64 = notices[0]
        .split("retrying in ")
        .nth(1)
        .unwrap()
        .split('s')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    assert!((2.0..=2.5).contains(&automatic_delay), "{notices:?}");
    assert!(notices[1].contains("retrying in 300.0s"), "{notices:?}");
    assert!(
        !control.request_now(),
        "finished requests cannot be retried by this handle"
    );
}

#[test]
fn backoff_is_interruptible_and_obeys_retry_after() {
    let server = fake::serve(vec![Script::HttpHeaders {
        status: 429,
        headers: vec![("Retry-After", "4".into())],
        body: b"{}".to_vec(),
    }]);
    let mut remote = backend(endpoint(&server.url));
    let cancelled = Arc::new(AtomicBool::new(false));
    let mut notice = String::new();
    let start = Instant::now();
    let error = remote
        .chat_with_control(
            None,
            &request(),
            5,
            None,
            &mut |text| {
                notice = text.into();
                cancelled.store(true, Ordering::SeqCst);
            },
            Arc::clone(&cancelled),
        )
        .unwrap_err();
    assert!(error.downcast_ref::<llm::Interrupted>().is_some());
    assert!(notice.contains("4.0s"));
    assert!(start.elapsed() < Duration::from_secs(1));
    assert_eq!(server.requests().len(), 1);
}

#[test]
fn throttle_cooldown_is_shared_without_blocking_a_different_model_or_key() {
    use crate::config::types::{FallbackOn, RetryConfig};

    let server = fake::serve(vec![
        Script::HttpHeaders {
            status: 429,
            headers: vec![("Retry-After", "90".into())],
            body: b"{}".to_vec(),
        },
        ok("via another model"),
        ok("via another key"),
        ok("via retry now"),
    ]);
    let base = format!("{}/shared-throttle-test/v1", server.url);
    let make = || backend(endpoint(&base));
    let first = make()
        .with_retry(RetryConfig {
            max_attempts: 1,
            ..Default::default()
        })
        .chat(None, &request(), 5, None)
        .unwrap_err();
    assert_eq!(first.downcast_ref::<llm::HttpError>().unwrap().status, 429);

    for (config, failover, explanation) in [
        (
            RetryConfig {
                max_elapsed_secs: 1,
                ..Default::default()
            },
            None,
            "elapsed-time budget",
        ),
        (
            RetryConfig {
                max_delay_secs: 1,
                ..Default::default()
            },
            None,
            "retry.max_delay_secs",
        ),
        (
            RetryConfig::default(),
            Some(FallbackOn::UsageLimit),
            "fallback model",
        ),
        (RetryConfig::default(), None, "request timeout"),
    ] {
        let mut peer = make().with_retry(config);
        peer.next_request_failover(failover);
        let error = peer.chat(None, &request(), 5, None).unwrap_err();
        assert!(matches!(
            llm::errors::classify(&error),
            llm::errors::ErrorClass::RateLimited { .. }
        ));
        assert!(error.to_string().contains(explanation), "{error:#}");
        assert!(!format!("{error:#}").contains("sk-secret"));
    }

    for (model, key, text) in [
        ("other-model", "sk-secret", "via another model"),
        ("gpt-x", "different-key", "via another key"),
    ] {
        let mut alternate = backend(ProviderKind::Endpoint {
            base_url: base.clone(),
            model: model.into(),
            api_key: Some(key.into()),
        });
        assert_eq!(
            alternate.chat(None, &request(), 5, None).unwrap().text,
            text
        );
    }
    let mut peer = make();
    let control = peer.retry_control();
    let interrupt = Arc::new(AtomicBool::new(false));
    let cancelled = peer
        .chat_with_control_events(
            None,
            &request(),
            llm::Limits {
                timeout_secs: 120,
                interrupt: Arc::clone(&interrupt),
            },
            None,
            &mut |_| {},
            &mut |event| {
                match event {
                    llm::StreamEvent::Retry { waiting: true } => assert!(control.request_now()),
                    llm::StreamEvent::Retry { waiting: false } => {
                        interrupt.store(true, Ordering::SeqCst)
                    }
                    _ => {}
                }
                true
            },
        )
        .unwrap_err();
    assert!(cancelled.downcast_ref::<llm::Interrupted>().is_some());

    // An explicit skip affects only the dispatch that requested it.
    let mut peer = make();
    let control = peer.retry_control();
    let mut phases = Vec::new();
    let reply = peer
        .chat_with_control_events(
            None,
            &request(),
            llm::Limits {
                timeout_secs: 120,
                interrupt: Arc::new(AtomicBool::new(false)),
            },
            None,
            &mut |_| {},
            &mut |event| {
                if let llm::StreamEvent::Retry { waiting } = event {
                    phases.push(*waiting);
                    assert_eq!(control.request_now(), *waiting);
                }
                true
            },
        )
        .unwrap();
    assert_eq!(reply.text, "via retry now");
    assert_eq!(phases, [true, false]);
    assert!(matches!(
        llm::errors::classify(&make().chat(None, &request(), 2, None).unwrap_err()),
        llm::errors::ErrorClass::RateLimited { .. }
    ));
    assert_eq!(server.requests().len(), 4);
}

#[test]
fn permanent_statuses_never_retry() {
    for status in [400, 401, 403, 404, 501] {
        let server = fake::serve(vec![fake::json(status, &json!({"error":"permanent"}))]);
        let mut remote = backend(endpoint(&server.url));
        assert_eq!(
            remote
                .chat(None, &request(), 5, None)
                .unwrap_err()
                .downcast_ref::<llm::HttpError>()
                .unwrap()
                .status,
            status
        );
        assert_eq!(server.requests().len(), 1);
    }
}

#[test]
fn disconnected_streams_retry_with_fresh_replies_and_identical_requests() {
    for delta in [
        json!({"content":"partial"}),
        json!({"tool_calls":[{"index":0,"id":"call","function":{"name":"read","arguments":"{"}}]}),
    ] {
        for disconnect in [false, true] {
            let partial = format!("data: {}\n\n", json!({"choices":[{"delta":delta}]}));
            let server = fake::serve(vec![
                if disconnect {
                    Script::SseDisconnect(partial)
                } else {
                    Script::Sse(partial)
                },
                Script::Sse(format!(
                    "data: {}\n\ndata: [DONE]\n\n",
                    json!({"choices":[{"delta":{"content":"recovered"},"finish_reason":"stop"}]})
                )),
            ]);
            let mut remote = backend(endpoint(&server.url));
            let mut notices = Vec::new();
            let reply = remote
                .chat_with_control(
                    None,
                    &request(),
                    5,
                    Some(&mut |_| true),
                    &mut |text| notices.push(text.to_owned()),
                    Arc::new(AtomicBool::new(false)),
                )
                .unwrap();
            assert_eq!(reply.text, "recovered");
            assert!(reply.tool_calls.is_empty());
            assert!(
                notices
                    .iter()
                    .any(|n| n.contains("discarding the partial reply"))
            );
            let requests = server.requests();
            assert_eq!(requests.len(), 2);
            assert_eq!(fake::body(&requests[0]), fake::body(&requests[1]));
        }
    }
}

#[test]
fn disconnected_stream_retries_are_bounded_and_cancellable() {
    let server = fake::serve(
        (0..10)
            .map(|_| Script::SseDisconnect(String::new()))
            .collect(),
    );
    let error = backend(endpoint(&server.url))
        .chat(None, &request(), 5, Some(&mut |_| true))
        .unwrap_err();
    assert!(error.to_string().contains("after 10 attempts"), "{error:#}");
    assert_eq!(server.requests().len(), 10);

    let server = fake::serve(vec![Script::SseDisconnect(String::new())]);
    let cancelled = Arc::new(AtomicBool::new(false));
    let error = backend(endpoint(&server.url))
        .chat_with_control(
            None,
            &request(),
            5,
            Some(&mut |_| true),
            &mut |_| cancelled.store(true, Ordering::SeqCst),
            Arc::clone(&cancelled),
        )
        .unwrap_err();
    assert!(error.downcast_ref::<llm::Interrupted>().is_some());
    assert_eq!(server.requests().len(), 1);
}

#[test]
fn disconnect_after_chat_finish_reason_does_not_regenerate_the_reply() {
    let body = format!(
        "data: {}\n\n",
        json!({"choices":[{"delta":{"content":"complete"},"finish_reason":"stop"}]})
    );
    let server = fake::serve(vec![Script::SseDisconnect(body)]);
    let reply = backend(endpoint(&server.url))
        .chat(None, &request(), 5, Some(&mut |_| true))
        .unwrap();
    assert_eq!(reply.text, "complete");
    assert_eq!(server.requests().len(), 1);
}

#[test]
fn client_errors_and_interruptions_are_not_retried() {
    let server = fake::serve(vec![fake::json(401, &json!({"error": "no"}))]);
    let mut remote = backend(endpoint(&format!("{}/v1", server.url)));
    let error = remote.chat(None, &request(), 5, None).unwrap_err();
    assert_eq!(
        error.downcast_ref::<llm::HttpError>().map(|e| e.status),
        Some(401)
    );

    let pieces = (0..20)
        .map(|i| {
            format!(
                "data: {}\n\n",
                json!({"choices": [{"delta": {"content": format!("w{i}")}}]})
            )
        })
        .collect();
    let server = fake::serve(vec![Script::SseSlow {
        pieces,
        pause: Duration::from_millis(50),
    }]);
    let mut remote = backend(endpoint(&format!("{}/v1", server.url)));
    let mut stop = |_: &str| false;
    let error = remote
        .chat(None, &request(), 10, Some(&mut stop))
        .unwrap_err();
    assert!(
        error.downcast_ref::<llm::Interrupted>().is_some(),
        "{error:#}"
    );
}

#[test]
fn context_window_from_local_metadata_not_endpoint_name_guesses() {
    let dir = tempfile::tempdir().unwrap();
    let local = ProviderKind::Local {
        model_dir: dir.path().to_str().unwrap().into(),
    };
    assert_eq!(context_window_hint(&local), None, "missing config.json");
    std::fs::write(
        dir.path().join("config.json"),
        r#"{"max_position_embeddings": 8192}"#,
    )
    .unwrap();
    assert_eq!(context_window_hint(&local), Some(8192));
    std::fs::write(
        dir.path().join("config.json"),
        r#"{"text_config": {"max_position_embeddings": 32768}}"#,
    )
    .unwrap();
    assert_eq!(context_window_hint(&local), Some(32768));
    std::fs::write(dir.path().join("config.json"), "{broken").unwrap();
    assert_eq!(context_window_hint(&local), None);

    assert_eq!(
        context_window_hint(&endpoint("https://e.com")),
        None,
        "unknown model"
    );
    let known = ProviderKind::Endpoint {
        base_url: "https://openrouter.ai/api/v1".into(),
        model: "openai/gpt-4o-mini".into(),
        api_key: None,
    };
    assert_eq!(
        context_window_hint(&known),
        Some(128000),
        "bundled context metadata is grounded for catalogued remote models"
    );
}

#[test]
fn gguf_prefix_warming_accepts_installed_files_not_empty_directories() {
    let dir = tempfile::tempdir().unwrap();
    let available = |path: &Path| {
        backend(ProviderKind::Local {
            model_dir: path.to_string_lossy().into_owned(),
        })
        .local_prefix_available()
    };
    assert!(!available(dir.path()));
    let first = dir.path().join("m-00001-of-00002.gguf");
    std::fs::write(&first, b"GGUF").unwrap();
    assert!(!available(&first));
    std::fs::write(dir.path().join("m-00002-of-00002.gguf"), b"GGUF").unwrap();
    assert!(available(&first));
    assert!(available(dir.path()));
}

#[test]
fn release_without_a_server_is_a_no_op() {
    let mut local = backend(ProviderKind::Local {
        model_dir: "/models/x".into(),
    });
    local.release();
    local.release();
}
fn anthropic_sse(events: &[serde_json::Value]) -> String {
    events
        .iter()
        .map(|event| {
            format!(
                "event: {}\ndata: {event}\n\n",
                event["type"].as_str().unwrap()
            )
        })
        .collect()
}

fn thinking_tool_events() -> Vec<serde_json::Value> {
    vec![
        json!({"type":"message_start","message":{"usage":{"input_tokens":7,"output_tokens":0,"cache_read_input_tokens":11,"cache_creation_input_tokens":13}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"","signature":""}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"consider "}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"the file"}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"signed-block"}}),
        json!({"type":"content_block_stop","index":0}),
        json!({"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}),
        json!({"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Reading "}}),
        json!({"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"now."}}),
        json!({"type":"content_block_stop","index":1}),
        json!({"type":"content_block_start","index":2,"content_block":{"type":"tool_use","id":"call-a","name":"read","input":{}}}),
        json!({"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"{\"path\":"}}),
        json!({"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"\"a.rs\"}"}}),
        json!({"type":"content_block_stop","index":2}),
        json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":19}}),
        json!({"type":"message_stop"}),
    ]
}

#[test]
fn native_anthropic_streams_text_thinking_tools_usage_and_preserves_signed_replay() {
    let server = fake::serve(vec![Script::Sse(anthropic_sse(&thinking_tool_events()))]);
    let mut remote = backend(anthropic_endpoint(&server.url));
    let mut text = Vec::new();
    let mut events = Vec::new();
    let reply = remote
        .chat_with_control_events(
            None,
            &request(),
            crate::llm::Limits {
                timeout_secs: 5,
                interrupt: Arc::new(AtomicBool::new(false)),
            },
            Some(&mut |piece| {
                text.push(piece.to_owned());
                true
            }),
            &mut |_| {},
            &mut |event| {
                events.push(event.clone());
                true
            },
        )
        .unwrap();
    assert_eq!(text, ["Reading ", "now."]);
    assert_eq!(reply.text, "Reading now.");
    assert_eq!(reply.reasoning, "consider the file");
    assert_eq!(reply.tool_calls[0].arguments, json!({"path":"a.rs"}));
    assert_eq!(reply.finish_reason, "tool_calls");
    assert_eq!(
        (reply.prompt_tokens, reply.completion_tokens),
        (Some(31), Some(19))
    );
    assert_eq!(
        (reply.cached_prompt_tokens, reply.cache_creation_tokens),
        (Some(11), Some(13))
    );
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, llm::StreamEvent::Reasoning(_)))
            .count(),
        2
    );
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, llm::StreamEvent::ToolArguments { .. }))
            .count(),
        2
    );
    let body = fake::body(&server.requests()[0]);
    assert_eq!(body["stream"], true);
    let mut req = request();
    req.messages = vec![
        llm::assistant_message(&reply),
        llm::tool_message("call-a", "contents"),
    ];
    let replay = anthropic_request("claude-test", &req).unwrap();
    assert_eq!(
        replay["messages"][0]["content"][0]["signature"],
        "signed-block"
    );
    assert_eq!(replay["messages"][1]["content"][0]["tool_use_id"], "call-a");
}

#[test]
fn incomplete_anthropic_stream_retries_without_returning_partial_calls() {
    let events = thinking_tool_events();
    let mut missing_reason = events.clone();
    missing_reason.remove(missing_reason.len() - 2);
    let mut open_call = events[..12].to_vec();
    open_call.push(json!({"type":"message_stop"}));
    for incomplete in [
        events[..events.len() - 1].to_vec(),
        missing_reason,
        open_call,
    ] {
        let server = fake::serve(vec![
            Script::Sse(anthropic_sse(&incomplete)),
            Script::Sse(anthropic_sse(&events)),
        ]);
        let mut remote = backend(anthropic_endpoint(&server.url));
        let mut notices = Vec::new();
        let reply = remote
            .chat_with_control(
                None,
                &request(),
                5,
                Some(&mut |_| true),
                &mut |n| notices.push(n.to_owned()),
                Arc::new(AtomicBool::new(false)),
            )
            .unwrap();
        let requests = server.requests();
        assert_eq!(requests.len(), 2);
        assert_eq!(reply.tool_calls.len(), 1);
        assert_eq!(reply.tool_calls[0].arguments, json!({"path":"a.rs"}));
        assert!(
            notices
                .iter()
                .any(|n| n.contains("discarding the partial reply"))
        );
        assert_eq!(fake::body(&requests[0]), fake::body(&requests[1]));
    }
}

#[test]
fn incomplete_anthropic_stream_stops_at_existing_retry_bound() {
    let events = thinking_tool_events();
    let server = fake::serve(
        (0..10)
            .map(|_| Script::Sse(anthropic_sse(&events[..events.len() - 1])))
            .collect(),
    );
    let mut remote = backend(anthropic_endpoint(&server.url));
    let error = remote
        .chat(None, &request(), 5, Some(&mut |_| true))
        .unwrap_err();
    assert!(error.to_string().contains("after 10 attempts"), "{error:#}");
    assert_eq!(server.requests().len(), 10);
}

#[test]
fn native_anthropic_stalls_and_ping_only_streams_retry() {
    Patience::with_test_idle_limit(Duration::from_millis(200));
    let events = thinking_tool_events();
    let ping = anthropic_sse(&[json!({"type":"ping"})]);
    for first in [None, Some(anthropic_sse(&events[..1]))] {
        let phase = if first.is_some() {
            "after message start"
        } else {
            "before message start"
        };
        let mut pieces = vec![first.unwrap_or_default()];
        // Long enough to outlast the setup budget, so a ping-only stream ends by the idle limit, not EOF.
        pieces.extend(std::iter::repeat_n(ping.clone(), 250));
        let server = fake::serve(vec![
            Script::SseSlow {
                pieces,
                pause: Duration::from_millis(10),
            },
            Script::Sse(anthropic_sse(&events)),
        ]);
        let mut remote = backend(anthropic_endpoint(&server.url));
        let mut notices = Vec::new();
        let reply = remote
            .chat_with_control(
                None,
                &request(),
                1,
                Some(&mut |_| true),
                &mut |n| notices.push(n.to_owned()),
                Arc::new(AtomicBool::new(false)),
            )
            .unwrap();
        assert_eq!(reply.tool_calls.len(), 1);
        assert!(
            notices.iter().any(|n| n.contains("idle limit")),
            "{notices:?}"
        );
        assert!(
            notices
                .iter()
                .any(|n| n.contains(phase) && n.contains("ping received")),
            "{notices:?}"
        );
        assert_eq!(server.requests().len(), 2);
    }
    for script in [
        Script::Stall {
            // Silence beyond the setup budget: the client's deadline, not end-of-stream, ends this attempt.
            silence: Duration::from_millis(2000),
        },
        Script::StallAfter {
            first: anthropic_sse(&events[..12]),
            silence: Duration::from_millis(320),
        },
    ] {
        let server = fake::serve(vec![script, Script::Sse(anthropic_sse(&events))]);
        let mut remote = backend(anthropic_endpoint(&server.url));
        let reply = remote
            .chat(None, &request(), 1, Some(&mut |_| true))
            .unwrap();
        assert_eq!(reply.tool_calls.len(), 1);
        assert_eq!(reply.tool_calls[0].arguments, json!({"path":"a.rs"}));
        assert_eq!(server.requests().len(), 2);
    }
}

#[test]
fn native_anthropic_keepalives_hold_an_open_tool_call_past_the_idle_limit() {
    // Anthropic may buffer a large tool call's input and send only pings until it is complete.
    // Advance the request's clock only after the parser acknowledges the previous event: scheduler
    // delays and TCP packet coalescing must not compete with a 200 ms wall-clock idle deadline.
    let idle = Duration::from_millis(200);
    let (clock, progress) = llm::cancel::TestClock::new();
    let (send, pieces) = std::sync::mpsc::channel();
    let server = fake::serve(vec![Script::SseControlled(pieces)]);
    let url = server.url.clone();
    let (reply, notices) = std::thread::scope(move |scope| {
        let request_clock = clock.clone();
        let call = scope.spawn(move || {
            Patience::with_test_idle_limit(idle);
            request_clock.install();
            let mut remote = backend(anthropic_endpoint(&url));
            let mut notices = Vec::new();
            let reply = remote.chat_with_control(
                None,
                &request(),
                1,
                Some(&mut |_| true),
                &mut |n| notices.push(n.to_owned()),
                Arc::new(AtomicBool::new(false)),
            );
            (reply, notices)
        });
        let events = thinking_tool_events();
        let acknowledge = || {
            progress
                .recv_timeout(Duration::from_secs(10))
                .expect("the stream parser must acknowledge progress before the next clock step");
        };
        for event in &events[..11] {
            send.send(anthropic_sse(std::slice::from_ref(event)))
                .unwrap();
            acknowledge();
        }
        let step = Duration::from_millis(100);
        let pings = 12;
        assert!(
            step * pings > idle,
            "ping-only silence must cross the idle limit"
        );
        for _ in 0..pings {
            clock.advance(step);
            send.send(anthropic_sse(&[json!({"type":"ping"})])).unwrap();
            acknowledge();
        }
        send.send(anthropic_sse(&events[11..])).unwrap();
        drop(send);
        call.join().expect("provider call thread")
    });
    let reply = reply.unwrap_or_else(|error| panic!("{error:#}; notices: {notices:?}"));
    assert_eq!(reply.tool_calls[0].arguments, json!({"path":"a.rs"}));
    assert!(notices.is_empty(), "{notices:?}");
    assert_eq!(
        server.requests().len(),
        1,
        "an open tool call is not retried"
    );
}

#[test]
fn native_anthropic_noop_events_cannot_keep_a_failed_tool_round_waiting() {
    Patience::with_test_idle_limit(Duration::from_millis(200));
    let events = thinking_tool_events();
    // Stall after an open tool call, with valid but output-free events arriving.
    // The failed browser result is already in the request for this model round.
    for (prefix, noise) in [
        (
            12,
            json!({"type":"content_block_delta","index":2,
            "delta":{"type":"input_json_delta","partial_json":""}}),
        ),
        (
            8,
            json!({"type":"content_block_delta","index":1,
            "delta":{"type":"text_delta","text":""}}),
        ),
        (
            4,
            json!({"type":"content_block_delta","index":0,
            "delta":{"type":"thinking_delta","thinking":""}}),
        ),
        (
            4,
            json!({"type":"content_block_delta","index":0,
            "delta":{"type":"signature_delta","signature":""}}),
        ),
        (
            12,
            json!({"type":"message_delta","delta":{},"usage":{"output_tokens":0}}),
        ),
    ] {
        let mut pieces = vec![anthropic_sse(&events[..prefix])];
        // The noise must outlast the 200ms idle limit. A stream that closes first is an incomplete-stream
        // retry, not the idle path this case asserts, so the two would race on a loaded machine.
        pieces.extend(std::iter::repeat_n(anthropic_sse(&[noise]), 60));
        let server = fake::serve(vec![
            Script::SseSlow {
                pieces,
                pause: Duration::from_millis(10),
            },
            Script::Sse(anthropic_sse(&events)),
        ]);
        let mut remote = backend(anthropic_endpoint(&server.url));
        let mut req = request();
        req.messages
            .push(json!({"role":"assistant","content":null,"tool_calls":[
                {"id":"browser-failed","type":"function","function":{
                    "name":"browser","arguments":"{}"}}
            ]}));
        req.messages.push(llm::tool_message(
            "browser-failed",
            "Connection refused (os error 61)",
        ));
        let mut notices = Vec::new();
        let reply = remote
            .chat_with_control(
                None,
                &req,
                1,
                Some(&mut |_| true),
                &mut |n| notices.push(n.to_owned()),
                Arc::new(AtomicBool::new(false)),
            )
            .unwrap();
        assert!(
            notices.iter().any(|n| n.contains("idle limit")),
            "{notices:?}"
        );
        assert_eq!(server.requests().len(), 2);
        assert_eq!(reply.tool_calls.len(), 1);
        assert_eq!(reply.tool_calls[0].arguments, json!({"path":"a.rs"}));
    }
}

#[test]
fn native_anthropic_meaningful_deltas_extend_idle_deadline() {
    // Leave scheduling headroom on shared runners while keeping the complete stream
    // longer than the idle budget: meaningful deltas must extend it to finish once.
    Patience::with_test_idle_limit(Duration::from_secs(1));
    let events = thinking_tool_events();
    let mut pieces = vec![anthropic_sse(&events[..12])];
    pieces.extend(std::iter::repeat_n(
        anthropic_sse(&[json!({
            "type":"content_block_delta","index":2,
            "delta":{"type":"input_json_delta","partial_json":" "}
        })]),
        40,
    ));
    pieces.push(anthropic_sse(&events[12..]));
    let server = fake::serve(vec![Script::SseSlow {
        pieces,
        pause: Duration::from_millis(50),
    }]);
    let mut remote = backend(anthropic_endpoint(&server.url));
    let mut notices = Vec::new();
    let reply = remote
        .chat_with_control(
            None,
            &request(),
            1,
            Some(&mut |_| true),
            &mut |n| notices.push(n.to_owned()),
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
    assert!(
        !notices.iter().any(|n| n.contains("idle limit")),
        "{notices:?}"
    );
    assert_eq!(server.requests().len(), 1);
    assert_eq!(reply.tool_calls[0].arguments, json!({"path":"a.rs"}));
}

#[test]
fn native_anthropic_transient_stream_errors_retry_and_remain_bounded() {
    let events = thinking_tool_events();
    for kind in ["overloaded_error", "api_error", "rate_limit_error"] {
        let mut partial = events[..12].to_vec();
        partial.push(json!({"type":"error","error":{
            "type":kind,"message":"anth-secret SECRET-PROMPT"
        }}));
        let server = fake::serve(vec![
            Script::Sse(anthropic_sse(&partial)),
            Script::Sse(anthropic_sse(&events)),
        ]);
        let mut remote = backend(anthropic_endpoint(&server.url));
        let mut notices = Vec::new();
        let reply = remote
            .chat_with_control(
                None,
                &request(),
                5,
                Some(&mut |_| true),
                &mut |n| notices.push(n.to_owned()),
                Arc::new(AtomicBool::new(false)),
            )
            .unwrap();
        assert_eq!(reply.tool_calls.len(), 1);
        assert!(
            notices
                .iter()
                .any(|n| n.contains("discarding the partial reply"))
        );
        assert!(!notices.join(" ").contains("anth-secret"));
        assert!(!notices.join(" ").contains("SECRET-PROMPT"));
        let requests = server.requests();
        assert_eq!(requests.len(), 2);
        assert_eq!(fake::body(&requests[0]), fake::body(&requests[1]));
    }
    let error_event = anthropic_sse(&[json!({"type":"error","error":{
        "type":"overloaded_error","message":"anth-secret SECRET-PROMPT"
    }})]);
    let server = fake::serve((0..10).map(|_| Script::Sse(error_event.clone())).collect());
    let mut remote = backend(anthropic_endpoint(&server.url));
    let error = remote
        .chat(None, &request(), 5, Some(&mut |_| true))
        .unwrap_err();
    assert!(error.to_string().contains("after 10 attempts"));
    assert!(!error.to_string().contains("anth-secret"));
    assert!(!error.to_string().contains("SECRET-PROMPT"));
    assert_eq!(server.requests().len(), 10);
}

#[test]
fn native_anthropic_post_response_failures_never_replay_and_cancel_is_typed() {
    let events = thinking_tool_events();
    for script in [
        Script::Sse("data: not-json\n\n".into()),
        Script::Sse("data: {\"type\":\"error\",\"error\":{\"type\":\"invalid_request_error\",\"message\":\"anth-secret SECRET-PROMPT\"}}\n\n".into()),
    ] {
        let server = fake::serve(vec![script]);
        let mut remote = backend(anthropic_endpoint(&server.url));
        let error = remote.chat(None, &request(), 5, Some(&mut |_| true)).unwrap_err();
        assert!(!llm::is_transient(&error));
        assert!(!error.to_string().contains("anth-secret") && !error.to_string().contains("SECRET-PROMPT"));
        assert_eq!(server.requests().len(), 1);
    }
    let server = fake::serve(vec![Script::Sse(anthropic_sse(&events))]);
    let mut remote = backend(anthropic_endpoint(&server.url));
    let error = remote
        .chat_with_control_events(
            None,
            &request(),
            crate::llm::Limits {
                timeout_secs: 5,
                interrupt: Arc::new(AtomicBool::new(false)),
            },
            Some(&mut |_| true),
            &mut |_| {},
            &mut |_| false,
        )
        .unwrap_err();
    assert!(error.downcast_ref::<llm::Interrupted>().is_some());
    assert_eq!(server.requests().len(), 1);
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
fn native_anthropic_history_caching_and_transient_guidance_reach_the_wire() {
    use llm::profiles::*;
    for enabled in [None, Some(false)] {
        let response = || {
            fake::json(
                200,
                &json!({"content":[{"type":"text","text":"ok"}],"stop_reason":"end_turn"}),
            )
        };
        let server = fake::serve(vec![response(), response()]);
        let mut remote = backend(anthropic_endpoint(&server.url));
        if enabled.is_some() {
            remote = remote.with_profile(ModelProfile {
                provider: "anthropic".into(),
                model: "claude-test".into(),
                prompt_cache: enabled,
                ..Default::default()
            });
        }
        let mut req = request();
        req.messages
            .insert(0, json!({"role":"system","content":"stable"}));
        req.messages
            .push(json!({"role":"user","content":"contract one","dial_transient":true}));
        remote.chat(None, &req, 5, None).unwrap();
        req.messages.pop();
        req.messages
            .push(json!({"role":"assistant","content":"ok"}));
        req.messages
            .push(json!({"role":"user","content":"contract two","dial_transient":true}));
        remote.chat(None, &req, 5, None).unwrap();
        let seen = server.requests();
        let first = fake::body(&seen[0]);
        let next = fake::body(&seen[1]);
        assert_eq!(first["system"], next["system"]);
        assert_eq!(first["messages"][0], next["messages"][0]);
        assert_eq!(first["messages"][1]["content"], "contract one");
        assert_eq!(next["messages"][2]["content"], "contract two");
        assert!(next["messages"][2].get("dial_transient").is_none());
        if enabled == Some(false) {
            assert_eq!(next["messages"][0]["content"], "SECRET-PROMPT");
            assert_eq!(next["system"], "stable");
        } else {
            assert_eq!(
                next["messages"][0]["content"][0]["cache_control"]["type"],
                "ephemeral"
            );
            assert_eq!(
                next["messages"][1]["content"][0]["cache_control"]["type"],
                "ephemeral"
            );
        }
    }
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

#[test]
fn cache_cost_never_fabricates_missing_discount_prices() {
    let pricing = llm::catalog::TokenPricing {
        prompt: 1.0,
        completion: 2.0,
        cache_read: None,
        cache_write: None,
    };
    let reply = Reply {
        prompt_tokens: Some(100),
        completion_tokens: Some(5),
        cached_prompt_tokens: Some(80),
        ..Default::default()
    };
    assert_eq!(pricing.reply_cost(&reply), None);
    assert_eq!(
        llm::catalog::TokenPricing {
            cache_read: Some(0.1),
            ..pricing
        }
        .reply_cost(&reply),
        Some(38.0)
    );
}

#[test]
fn native_anthropic_interrupt_abandons_one_live_stream() {
    let server = fake::serve(vec![Script::Drip {
        pause: Duration::from_millis(20),
        count: 100,
    }]);
    let mut remote = backend(anthropic_endpoint(&server.url));
    let interrupt = Arc::new(AtomicBool::new(false));
    let flag = interrupt.clone();
    let trigger = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(150));
        flag.store(true, Ordering::SeqCst);
    });
    let started = Instant::now();
    let error = remote
        .chat_with_control(
            None,
            &request(),
            3600,
            Some(&mut |_| true),
            &mut |_| {},
            interrupt,
        )
        .unwrap_err();
    trigger.join().unwrap();
    assert!(error.downcast_ref::<llm::Interrupted>().is_some());
    assert!(started.elapsed() < Duration::from_secs(2));
    assert_eq!(server.requests().len(), 1);
}

#[test]
fn interrupted_openai_usage_chunk_is_retained_but_never_accepted_or_priced() {
    let server = fake::serve(vec![Script::Sse(
        "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":42,\"completion_tokens\":7,\"prompt_tokens_details\":{\"cached_tokens\":10}}}\n\n".into(),
    )]);
    let mut remote = backend(endpoint(&server.url));
    remote.set_usage_scope(Some(llm::usage::Scope::default().next_turn(0).unwrap()));
    let error = remote.chat_with_control_events(
        None, &request(), llm::Limits { timeout_secs: 5, interrupt: Arc::new(AtomicBool::new(false)) },
        Some(&mut |_| true), &mut |_| {}, &mut |event| !matches!(event, llm::StreamEvent::Progress(p) if p.output_tokens == Some(7)),
    ).unwrap_err();
    assert!(error.downcast_ref::<llm::Interrupted>().is_some());
    let counts = remote.usage_scope_snapshot().all;
    assert_eq!(
        (counts.input, counts.output, counts.cache_read),
        (42, 7, 10)
    );
    assert_eq!(counts.partial_reported_attempts, 1);
    assert_eq!(counts.failed_requests, 1);
    assert_eq!(counts.reported_responses, 0);
    assert_eq!(counts.unreported_attempts, 1);
    assert_eq!(counts.observed_cost_usd, None);
    assert_eq!(server.requests().len(), 1);
}

#[test]
fn disconnected_anthropic_start_retains_only_reported_usage() {
    let server = fake::serve(vec![Script::SseDisconnect(
        "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":20,\"cache_read_input_tokens\":30}}}\n\n".into(),
    )]);
    let mut remote = backend(anthropic_endpoint(&server.url));
    remote.set_usage_scope(Some(llm::usage::Scope::default().next_turn(0).unwrap()));
    assert!(
        remote
            .chat(None, &request(), 5, Some(&mut |_| true))
            .is_err()
    );
    let counts = remote.usage_scope_snapshot().all;
    assert_eq!(
        (counts.input, counts.output, counts.cache_read),
        (50, 0, 30)
    );
    assert_eq!(counts.partial_reported_attempts, 1);
    assert_eq!(counts.reported_responses, 0);
    // Disconnect recovery may retry; every attempt still lacks complete terminal usage.
    assert!(counts.transport_attempts >= 1);
    assert_eq!(counts.unreported_attempts, counts.transport_attempts);
    assert_eq!(counts.failed_requests, 1);
    assert_eq!(counts.observed_cost_usd, None);
    assert_eq!(server.requests().len(), 1);
}

fn notices_of(remote: &mut Backend) -> (Result<Reply>, Vec<String>) {
    let mut notices = Vec::new();
    let result = remote.chat_with_control(
        None,
        &request(),
        5,
        None,
        &mut |notice| notices.push(notice.to_owned()),
        Arc::new(AtomicBool::new(false)),
    );
    (result, notices)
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

// Environment writes are unsafe in a multithreaded test runner, even for unique names: native
// libraries can enumerate the environment concurrently. Give these fixtures a fresh process's
// initial environment instead; the child runs only the selected test and never mutates it.
fn key_pool_subprocess(test: &str, variables: &[(&str, Option<&str>)]) -> bool {
    const CHILD: &str = "DIAL_KEY_POOL_TEST_CHILD";
    if std::env::var(CHILD).as_deref() == Ok(test) {
        return false;
    }
    let module = module_path!().split_once("::").unwrap().1;
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    command.args(["--exact", &format!("{module}::{test}"), "--nocapture"]);
    command.env(CHILD, test);
    for &(name, value) in variables {
        match value {
            Some(value) => {
                command.env(name, value);
            }
            None => {
                command.env_remove(name);
            }
        }
    }
    assert!(
        command.status().unwrap().success(),
        "key-pool child failed: {test}"
    );
    true
}

#[test]
fn a_throttled_api_key_is_blocked_and_the_next_key_serves_with_affinity() {
    let (first, second) = ("DIAL_TEST_POOL_KEY_A", "DIAL_TEST_POOL_KEY_B");
    if key_pool_subprocess(
        "a_throttled_api_key_is_blocked_and_the_next_key_serves_with_affinity",
        &[(first, Some("pool-key-a")), (second, Some("pool-key-b"))],
    ) {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let throttle = Script::HttpHeaders {
        status: 429,
        headers: vec![("Retry-After", "30".into())],
        body: b"{\"error\":\"slow down\"}".to_vec(),
    };
    let server = fake::serve(vec![throttle, ok("via b"), ok("still b")]);
    let base = format!("{}/v1", server.url);
    let mut remote = backend(endpoint(&base))
        .with_credential_source(dir.path(), &base, Some(first))
        .with_key_pool([first.to_owned(), second.to_owned()]);
    let (reply, notices) = notices_of(&mut remote);
    assert_eq!(reply.unwrap().text, "via b");
    assert!(
        notices.iter().any(|n| n.contains("next configured key")),
        "{notices:?}"
    );
    assert_eq!(
        remote.chat(None, &request(), 5, None).unwrap().text,
        "still b"
    );
    let seen = server.requests();
    let auth = |i: usize| header(&seen[i], "authorization");
    assert_eq!(auth(0).as_deref(), Some("Bearer pool-key-a"));
    assert_eq!(auth(1).as_deref(), Some("Bearer pool-key-b"));
    assert_eq!(auth(2).as_deref(), Some("Bearer pool-key-b"));
    // A second backend in this process starts on the blocked key's successor.
    let other = backend(endpoint(&base))
        .with_credential_source(dir.path(), &base, Some(first))
        .with_key_pool([first.to_owned(), second.to_owned()]);
    let mut other = other;
    other.settle_key_pool();
    assert_eq!(
        other.endpoint_api_key().unwrap().as_deref(),
        Some("pool-key-b")
    );
}

#[test]
fn a_pool_with_every_other_key_unavailable_surfaces_the_ordinary_retry() {
    let (only, missing) = ("DIAL_TEST_POOL_ONLY", "DIAL_TEST_POOL_UNSET");
    if key_pool_subprocess(
        "a_pool_with_every_other_key_unavailable_surfaces_the_ordinary_retry",
        &[(only, Some("only-key")), (missing, None)],
    ) {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let throttle = Script::HttpHeaders {
        status: 429,
        headers: vec![("Retry-After", "0".into())],
        body: b"{}".to_vec(),
    };
    let server = fake::serve(vec![throttle, ok("same key")]);
    let base = format!("{}/v1", server.url);
    let mut remote = backend(endpoint(&base))
        .with_credential_source(dir.path(), &base, Some(only))
        .with_key_pool([only.to_owned(), missing.to_owned()]);
    let (reply, notices) = notices_of(&mut remote);
    assert_eq!(reply.unwrap().text, "same key");
    assert!(
        notices.iter().all(|n| !n.contains("next configured key")),
        "{notices:?}"
    );
    let seen = server.requests();
    assert_eq!(
        header(&seen[1], "authorization").as_deref(),
        Some("Bearer only-key")
    );
}

#[test]
fn credential_rotation_honors_the_fallback_attempt_budget() {
    let keys = [
        "DIAL_TEST_BUDGET_KEY_A",
        "DIAL_TEST_BUDGET_KEY_B",
        "DIAL_TEST_BUDGET_KEY_C",
    ];
    if key_pool_subprocess(
        "credential_rotation_honors_the_fallback_attempt_budget",
        &[
            (keys[0], Some("budget-key-a")),
            (keys[1], Some("budget-key-b")),
            (keys[2], Some("budget-key-c")),
        ],
    ) {
        return;
    }
    let throttled = || Script::HttpHeaders {
        status: 429,
        headers: vec![("Retry-After", "0".into())],
        body: b"{\"error\":\"slow down\"}".to_vec(),
    };
    // With a ready fallback, rotation cannot spend more than the two attempts the fallback
    // budget allows. Without one, every configured key is tried before the request gives up.
    let cases = [
        (
            Some(crate::config::types::FallbackOn::Any),
            vec![throttled(), throttled()],
            2,
        ),
        (
            None,
            vec![throttled(), throttled(), throttled(), ok("third key")],
            4,
        ),
    ];
    for (failover, scripts, primary_requests) in cases {
        let dir = tempfile::tempdir().unwrap();
        let server = fake::serve(scripts);
        let base = format!("{}/v1", server.url);
        let mut remote = backend(endpoint(&base))
            .with_credential_source(dir.path(), &base, Some(keys[0]))
            .with_key_pool(keys.map(str::to_owned));
        remote.retry_backoff = Duration::from_millis(1);
        remote.next_request_failover(failover);
        let result = remote.chat(None, &request(), 5, None);
        let seen = server.requests();
        assert_eq!(seen.len(), primary_requests, "failover {failover:?}");
        match failover {
            Some(_) => {
                let error = result.unwrap_err();
                assert!(
                    error
                        .to_string()
                        .contains("moving to the configured fallback model"),
                    "{error:#}"
                );
            }
            None => assert_eq!(result.unwrap().text, "third key"),
        }
        assert_eq!(
            header(&seen[0], "authorization").as_deref(),
            Some("Bearer budget-key-a")
        );
        assert_eq!(
            header(&seen[1], "authorization").as_deref(),
            Some("Bearer budget-key-b")
        );
    }
}

/// A masking backend sends placeholders, never the secret, and the tool call that comes back
/// carries the real value again. A local route is never masked.
#[test]
fn secrets_are_masked_on_the_wire_and_restored_in_tool_calls() {
    let dir = tempfile::tempdir().unwrap();
    let config = crate::config::secrets::Config {
        enabled: true,
        env: false,
        values: vec!["hunter2-hunter2".into()],
    };
    let placeholder = llm::secrets::Masker::from_config(&config, dir.path())
        .unwrap()
        .unwrap()
        .placeholder("hunter2-hunter2");
    let reply = json!({"choices": [{"finish_reason": "tool_calls", "message": {
        "content": format!("using {placeholder}"),
        "tool_calls": [{"id": "c1", "type": "function", "function": {
            "name": "bash", "arguments": json!({"cmd": format!("login {placeholder}")}).to_string()}}]}}]});
    let server = fake::serve(vec![fake::json(200, &reply)]);
    let mut backend = backend(endpoint(&format!("{}/v1", server.url)))
        .with_secrets(&config, dir.path())
        .unwrap();
    let mut chat = request();
    chat.messages = vec![json!({"role":"user","content":"password is hunter2-hunter2"})];
    let reply = backend.chat(None, &chat, 5, None).unwrap();
    assert_eq!(reply.text, "using hunter2-hunter2");
    assert_eq!(
        reply.tool_calls[0].arguments["cmd"],
        "login hunter2-hunter2"
    );
    let sent = String::from_utf8(server.requests().remove(0)).unwrap();
    assert!(!sent.contains("hunter2-hunter2"), "{sent}");
    assert!(sent.contains(&placeholder), "{sent}");
    assert_eq!(chat.messages[0]["content"], "password is hunter2-hunter2");

    let local = backend_for_local_route(&config, dir.path());
    assert!(local.secrets.is_none());
}

fn backend_for_local_route(config: &crate::config::secrets::Config, dir: &Path) -> Backend {
    backend(ProviderKind::Local {
        model_dir: "/nonexistent/model".into(),
    })
    .with_secrets(config, dir)
    .unwrap()
}

#[test]
fn anthropic_cache_refusal_retries_without_markers_and_latches_for_later_requests() {
    let refusal = json!({
        "type": "error",
        "error": {
            "type": "invalid_request_error",
            "message": "messages.0.content.0.cache_control: Extra inputs are not permitted"
        }
    });
    let ok = json!({
        "content": [{"type": "text", "text": "hello"}],
        "stop_reason": "end_turn",
        "usage": {"input_tokens": 2, "output_tokens": 1}
    });
    let server = fake::serve(vec![
        fake::json(400, &refusal),
        fake::json(200, &ok),
        fake::json(200, &ok),
    ]);
    let mut remote = backend(anthropic_endpoint(&format!("{}/v1", server.url)));
    for _ in 0..2 {
        let reply = remote.chat(None, &request(), 5, None).unwrap();
        assert_eq!(reply.text, "hello");
        assert_eq!(reply.cache_warm_tier, None);
    }
    let seen = server.requests();
    assert_eq!(seen.len(), 3);
    let first = fake::body(&seen[0]);
    assert_eq!(
        first["messages"][0]["content"][0]["cache_control"]["type"],
        "ephemeral"
    );
    assert!(
        fake::body(&seen[1])["messages"][0]["content"][0]
            .get("cache_control")
            .is_none()
    );
    assert!(
        fake::body(&seen[2])["messages"][0]["content"][0]
            .get("cache_control")
            .is_none()
    );
}

#[test]
fn anthropic_cache_warm_tier_and_head_ttl_track_latched_fallback() {
    use llm::cache_warmer::Tier;
    for refused in [false, true] {
        let ok = json!({
            "content": [{"type":"text", "text":"hello"}],
            "stop_reason":"end_turn",
            "usage":{"input_tokens":2,"output_tokens":1}
        });
        let mut scripts = Vec::new();
        if refused {
            scripts.push(fake::json(
                400,
                &json!({"error": {
                    "message":"cache_control.ttl: Extra inputs are not permitted"
                }}),
            ));
        }
        scripts.extend([fake::json(200, &ok), fake::json(200, &ok)]);
        let server = fake::serve(scripts);
        let mut remote = backend(anthropic_endpoint(&format!("{}/v1", server.url))).with_profile(
            llm::profiles::ModelProfile {
                provider: "anthropic".into(),
                model: "claude-test".into(),
                cache_retention: llm::profiles::CacheRetention::Long,
                ..Default::default()
            },
        );
        let mut chat = request();
        chat.messages
            .insert(0, json!({"role":"system","content":"rules"}));
        for _ in 0..2 {
            let reply = remote.chat(None, &chat, 5, None).unwrap();
            assert_eq!(
                reply.cache_warm_tier,
                Some(if refused { Tier::Short } else { Tier::Long })
            );
        }
        let seen = server.requests();
        let last = fake::body(seen.last().unwrap());
        let head = &last["system"][0]["cache_control"];
        assert_eq!(head["type"], "ephemeral");
        assert_eq!(head["ttl"].as_str(), (!refused).then_some("1h"));
        let rolling = &last["messages"][0]["content"][0]["cache_control"];
        assert_eq!(rolling, &json!({"type":"ephemeral"}));
    }
}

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
fn ollama_context_is_sent_only_when_the_operator_configures_a_limit() {
    let mut config = crate::config::types::Config {
        context_window: 8192,
        ..Default::default()
    };
    let local = ProviderKind::Local {
        model_dir: "/nonexistent/model".into(),
    };
    let automatic = backend(local.clone()).with_steering(&config);
    // Automatic context (no operator limit) must not force num_ctx on the host.
    assert_eq!(automatic.explicit_context_cap(), None);
    config.context_limit = crate::config::types::ContextWindow::Tokens(8192);
    assert_eq!(
        backend(local.clone())
            .with_steering(&config)
            .explicit_context_cap(),
        Some(8192)
    );
    config.context_limit = crate::config::types::ContextWindow::Auto;
    config.local_context_window = crate::config::types::ContextWindow::Tokens(4096);
    config.context_window = 4096;
    assert_eq!(
        backend(local).with_steering(&config).explicit_context_cap(),
        Some(4096)
    );
    // No steering config at all: nothing is requested explicitly.
    assert_eq!(
        backend(ProviderKind::Local {
            model_dir: "/x".into()
        })
        .explicit_context_cap(),
        None
    );
}

#[test]
fn retry_elapsed_budget_bounds_a_server_wait_without_replaying_or_losing_its_cause() {
    let server = fake::serve(vec![Script::HttpHeaders {
        status: 429,
        headers: vec![("Retry-After", "300".into())],
        body: b"quota limited".to_vec(),
    }]);
    let mut config = crate::config::types::Config::default();
    config.retry.max_elapsed_secs = 1;
    let mut remote = backend(endpoint(&server.url)).with_steering(&config);
    let (result, notices) = notices_of(&mut remote);
    let error = result.unwrap_err();
    assert!(
        format!("{error:#}").contains("elapsed-time budget"),
        "{error:#}"
    );
    assert_eq!(error.downcast_ref::<llm::HttpError>().unwrap().status, 429);
    assert!(
        notices.is_empty(),
        "an impossible wait was started: {notices:?}"
    );
    assert!(matches!(
        llm::errors::classify(&error),
        llm::errors::ErrorClass::RateLimited { .. }
    ));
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
    assert_eq!(unknown["temperature"], 0.0);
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
fn cache_warm_replays_use_max_tokens_zero_and_keep_adaptive_thinking() {
    let mut adaptive = anthropic_request_body("claude-opus-5-5", &request(), false, None).unwrap();
    let thinking = adaptive["thinking"].clone();
    prewarm_body(&mut adaptive);
    assert_eq!(adaptive["max_tokens"], 0);
    assert_eq!(adaptive["thinking"], thinking);
    // `max_tokens: 0` rejects budget thinking, so the replay drops it.
    let mut budget = json!({"max_tokens":4096,"thinking":{"type":"enabled","budget_tokens":2048}});
    prewarm_body(&mut budget);
    assert_eq!(budget, json!({"max_tokens":0}));
}

#[test]
fn cache_warm_purpose_sends_the_prewarm_form_on_the_wire() {
    let ok = json!({"content":[],"stop_reason":"max_tokens",
        "usage":{"input_tokens":2,"output_tokens":0,"cache_read_input_tokens":40}});
    let server = fake::serve(vec![fake::json(200, &ok)]);
    let mut remote = backend(anthropic_endpoint(&format!("{}/v1", server.url)));
    let scope = llm::usage::Scope::default().next_turn(2).unwrap();
    remote.set_usage_scope(Some(scope.for_purpose(llm::usage::Purpose::CacheWarm)));
    let mut replay = request();
    replay.max_tokens = 1;
    let reply = remote.chat(None, &replay, 5, None).unwrap();
    assert_eq!(reply.cached_prompt_tokens, Some(40));
    let sent = fake::body(&server.requests()[0]);
    assert_eq!(sent["max_tokens"], 0);
    assert_eq!(sent["stream"], false);
}

#[test]
fn system_bands_become_blocks_with_the_breakpoint_after_the_stable_band() {
    use llm::prompt::{Band, system};
    let mut chat = request();
    chat.messages.splice(
        0..0,
        [
            system(Band::Frozen, "policy"),
            system(Band::Stable, "environment"),
            json!({"role":"system","content":"AGENTS.md"}),
            system(Band::Dynamic, "turn notes"),
            system(Band::Dynamic, "memory"),
        ],
    );
    let mut body = anthropic_request("claude-test", &chat).unwrap();
    llm::anthropic_cache::apply(&mut body, None, false, llm::anthropic_cache::Level::Full);
    assert_eq!(
        body["system"],
        json!([
            {"type":"text","text":"policy"},
            {"type":"text","text":"environment\n\nAGENTS.md","cache_control":{"type":"ephemeral"}},
            {"type":"text","text":"turn notes\n\nmemory"}
        ])
    );
    // An unbanded prompt keeps its single plain-string system.
    let mut plain = request();
    plain
        .messages
        .insert(0, json!({"role":"system","content":"Follow rules"}));
    assert_eq!(
        anthropic_request("claude-test", &plain).unwrap()["system"],
        "Follow rules"
    );
}

#[test]
fn subscription_system_keeps_leading_blocks_and_anchors_on_the_stable_band() {
    use llm::prompt::{Band, system};
    let mut chat = request();
    chat.messages.splice(
        0..0,
        [
            system(Band::Stable, "environment"),
            system(Band::Dynamic, "notes"),
        ],
    );
    let mut body = anthropic_request_variant("claude-test", &chat, true).unwrap();
    llm::anthropic_cache::apply(&mut body, None, true, llm::anthropic_cache::Level::Full);
    let system = body["system"].as_array().unwrap();
    assert_eq!(system.len(), 4);
    assert!(
        system[0]["text"]
            .as_str()
            .unwrap()
            .starts_with(CLAUDE_BILLING_PREFIX)
    );
    assert!(system[0].get("cache_control").is_none());
    assert!(system[1].get("cache_control").is_none());
    assert_eq!(system[2]["text"], "environment");
    assert_eq!(system[2]["cache_control"]["ttl"], "1h");
    assert!(system[3].get("cache_control").is_none());
    assert!(!body.to_string().contains(llm::anthropic_cache::BAND_TAG));
    attest_claude_code_body(&mut body).unwrap();
    assert!(
        !body["system"][0]["text"]
            .as_str()
            .unwrap()
            .contains(CCH_PLACEHOLDER)
    );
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

/// A load on a cache-stable surface: `read` and `tool_load` are the loaded core, `lsp` and `git`
/// are deferred catalog tools, and `loaded` says whether `tool_load` already made `lsp` callable
/// (its result then references it).
fn tool_surface_request(loaded: bool) -> Chat {
    use llm::tool_offer::{Mark, mark};
    let tool = |name: &str| json!({"type":"function","function":{"name":name,"description":format!("{name} tool"),"parameters":{"type":"object","properties":{}}}});
    let mut lsp = tool("lsp");
    mark(
        &mut lsp,
        Mark {
            callable: loaded,
            deferred: true,
        },
    );
    let mut git = tool("git");
    mark(
        &mut git,
        Mark {
            callable: false,
            deferred: true,
        },
    );
    let mut messages = vec![
        json!({"role":"system","content":"sys"}),
        json!({"role":"user","content":"find the symbol"}),
    ];
    if loaded {
        messages.push(json!({"role":"assistant","content":"","tool_calls":[{"id":"call-load","type":"function","function":{"name":"tool_load","arguments":"{\"names\":[\"lsp\"]}"}}]}));
        messages.push(json!({"role":"tool","tool_call_id":"call-load","content":"Selection persisted. Next request: offered [lsp]; not offered [].",llm::tool_offer::REFERENCES:["lsp"]}));
    }
    Chat {
        messages,
        tools: vec![tool("read"), tool("tool_load"), lsp, git],
        temperature: 0.0,
        max_tokens: 16,
        seed: None,
    }
}

fn anthropic_ok() -> Script {
    fake::json(
        200,
        &json!({"content":[{"type":"text","text":"ok"}],"stop_reason":"end_turn","usage":{"input_tokens":2,"output_tokens":1}}),
    )
}

fn first_party_anthropic(server: &fake::Fake, model: &str) -> Backend {
    backend(ProviderKind::AnthropicEndpoint {
        base_url: format!("{}/v1", server.url),
        model: model.into(),
        api_key: Some("anth-secret".into()),
    })
}

#[test]
fn fine_grained_tool_definitions_stay_stable_on_first_party_streaming_and_replays() {
    for (first_party, streaming) in [(true, true), (true, false), (false, true)] {
        let script = if streaming {
            Script::Sse(anthropic_sse(&thinking_tool_events()))
        } else {
            anthropic_ok()
        };
        let server = fake::serve(vec![script]);
        let _first_party = first_party.then(|| llm::anthropic::test_first_party(&server.url));
        let mut remote = first_party_anthropic(&server, "claude-sonnet-4-6");
        let mut req = request();
        req.tools = vec![
            json!({"type":"function","function":{"name":"read","parameters":{"type":"object","properties":{"path":{"type":"string"}},"required":["path"]}}}),
        ];
        let mut on_text = |_: &str| true;
        remote
            .chat(
                None,
                &req,
                5,
                if streaming { Some(&mut on_text) } else { None },
            )
            .unwrap();
        let body = fake::body(&server.requests()[0]);
        for tool in body["tools"].as_array().unwrap() {
            assert_eq!(tool["eager_input_streaming"] == true, first_party, "{body}");
        }
    }
}

#[test]
fn tool_exposure_follows_exact_first_party_hosts_and_documented_models() {
    use llm::tool_offer::Exposure;
    let anthropic = |base_url: &str, model: &str| {
        backend(ProviderKind::AnthropicEndpoint {
            base_url: base_url.into(),
            model: model.into(),
            api_key: Some("anth-secret".into()),
        })
        .tool_exposure()
    };
    assert_eq!(
        anthropic("https://api.anthropic.com/v1", "claude-opus-5-5"),
        Exposure::Deferred
    );
    assert_eq!(
        anthropic("https://api.anthropic.com/v1", "claude-haiku-4-5"),
        Exposure::Deferred
    );
    // Opus 4.1 predates tool search; proxies and look-alike hosts are never first-party.
    for (base_url, model) in [
        ("https://api.anthropic.com/v1", "claude-opus-4-1"),
        ("https://proxy.example.com/v1", "claude-opus-5-5"),
        (
            "https://api.anthropic.com.example.com/v1",
            "claude-opus-5-5",
        ),
    ] {
        assert_eq!(anthropic(base_url, model), Exposure::Plain, "{base_url}");
    }
    let responses = |base_url: &str| {
        backend(endpoint(base_url))
            .with_protocol(Some(ApiProtocol::Responses))
            .tool_exposure()
    };
    assert_eq!(
        responses("https://api.openai.com/v1"),
        Exposure::AllowedTools
    );
    assert_eq!(responses("https://openrouter.ai/api/v1"), Exposure::Plain);
    assert_eq!(
        backend(endpoint("https://api.openai.com/v1")).tool_exposure(),
        Exposure::Plain
    );
}

#[test]
fn claude_52_first_party_requests_defer_unloaded_tools() {
    for model in ["claude-fable-5-2", "claude-mythos-5-2"] {
        let server = fake::serve(vec![anthropic_ok()]);
        let _first_party = llm::anthropic::test_first_party(&server.url);
        first_party_anthropic(&server, model)
            .chat(None, &tool_surface_request(false), 5, None)
            .unwrap();
        let body = fake::body(&server.requests()[0]);
        assert!(
            body["tools"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["name"] == "git" && t["defer_loading"] == true),
            "{model}"
        );
    }
}

#[test]
fn first_party_anthropic_tools_stay_byte_stable_across_a_tool_load() {
    let server = fake::serve(vec![anthropic_ok(), anthropic_ok()]);
    let _first_party = llm::anthropic::test_first_party(&server.url);
    let mut remote = first_party_anthropic(&server, "claude-opus-5-5");
    for loaded in [false, true] {
        remote
            .chat(None, &tool_surface_request(loaded), 5, None)
            .unwrap();
    }
    let seen = server.requests();
    let (before, after) = (fake::body(&seen[0]), fake::body(&seen[1]));
    assert_eq!(
        serde_json::to_string(&before["tools"]).unwrap(),
        serde_json::to_string(&after["tools"]).unwrap(),
        "a tool load must not change the tools array"
    );
    let tools = before["tools"].as_array().unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["read", "tool_load", "git", "lsp"]);
    for tool in tools {
        let deferred = matches!(tool["name"].as_str(), Some("git" | "lsp"));
        assert_eq!(tool["defer_loading"] == true, deferred, "{tool}");
        // The cache marker sits on the last loaded tool; deferred tools never carry one.
        assert_eq!(
            tool.get("cache_control").is_some(),
            tool["name"] == "tool_load",
            "{tool}"
        );
        assert!(tool.get(llm::tool_offer::MARK).is_none());
    }
    // The loading result returns the loaded definition by reference.
    let result = after["messages"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|message| message["content"].as_array().cloned().unwrap_or_default())
        .find(|block| block["type"] == "tool_result")
        .unwrap();
    assert_eq!(
        result["content"],
        json!([{"type":"tool_reference","tool_name":"lsp"}])
    );
    assert!(!String::from_utf8_lossy(&seen[1]).contains(llm::tool_offer::REFERENCES));
}

#[test]
fn anthropic_routes_without_tool_search_receive_only_the_callable_tools() {
    for (first_party, model) in [(false, "claude-opus-5-5"), (true, "claude-opus-4-1")] {
        let server = fake::serve(vec![anthropic_ok()]);
        let _first_party = first_party.then(|| llm::anthropic::test_first_party(&server.url));
        let mut remote = first_party_anthropic(&server, model);
        remote
            .chat(None, &tool_surface_request(true), 5, None)
            .unwrap();
        let body = fake::body(&server.requests()[0]);
        let names: Vec<&str> = body["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["lsp", "read", "tool_load"], "{model}");
        let raw = String::from_utf8_lossy(&server.requests()[0]).into_owned();
        assert!(!raw.contains("defer_loading") && !raw.contains("tool_reference"));
        assert!(raw.contains("Selection persisted"));
    }
}

#[test]
fn refused_deferral_resends_the_plain_callable_set_and_latches() {
    let refusal = json!({"type":"error","error":{"type":"invalid_request_error","message":"tools.2.defer_loading: Extra inputs are not permitted"}});
    let server = fake::serve(vec![
        fake::json(400, &refusal),
        anthropic_ok(),
        anthropic_ok(),
    ]);
    let _first_party = llm::anthropic::test_first_party(&server.url);
    let mut remote = first_party_anthropic(&server, "claude-sonnet-5-5");
    for _ in 0..2 {
        let reply = remote
            .chat(None, &tool_surface_request(true), 5, None)
            .unwrap();
        assert_eq!(reply.text, "ok");
    }
    let seen = server.requests();
    assert_eq!(seen.len(), 3);
    assert!(String::from_utf8_lossy(&seen[0]).contains("defer_loading"));
    for raw in &seen[1..] {
        let raw = String::from_utf8_lossy(raw);
        assert!(!raw.contains("defer_loading") && !raw.contains("tool_reference"));
        assert!(
            !raw.contains("\"git\""),
            "uncallable tools are not sent plain"
        );
    }
}

#[test]
fn responses_narrow_with_allowed_tools_only_on_the_openai_api() {
    use llm::tool_offer::{Mark, mark};
    let completed = || {
        Script::Sse(format!(
            "data: {}\n\n",
            json!({"type":"response.completed","response":{"status":"completed","output":[{"type":"message","id":"m","role":"assistant","content":[{"type":"output_text","text":"ok"}]}],"usage":{"input_tokens":1,"output_tokens":1}}})
        ))
    };
    let tool = |name: &str| json!({"type":"function","function":{"name":name,"description":name,"parameters":{"type":"object","properties":{}}}});
    let narrowed = |todo_only: bool| {
        let mut read = tool("read");
        mark(
            &mut read,
            Mark {
                callable: !todo_only,
                deferred: false,
            },
        );
        let mut exit_plan = tool("exit_plan");
        mark(
            &mut exit_plan,
            Mark {
                callable: false,
                deferred: false,
            },
        );
        Chat {
            tools: vec![exit_plan, read, tool("todo")],
            ..request()
        }
    };
    let server = fake::serve(vec![completed(), completed(), completed()]);
    let _first_party = llm::responses::test_first_party(&server.url);
    let mut remote = backend(endpoint(&format!("{}/v1", server.url)))
        .with_protocol(Some(ApiProtocol::Responses));
    for todo_only in [false, true] {
        remote.chat(None, &narrowed(todo_only), 5, None).unwrap();
    }
    // Any other Responses host receives the callable set, without `tool_choice`.
    drop(_first_party);
    remote.chat(None, &narrowed(true), 5, None).unwrap();
    let seen = server.requests();
    let (full, gated) = (fake::body(&seen[0]), fake::body(&seen[1]));
    assert_eq!(
        serde_json::to_string(&full["tools"]).unwrap(),
        serde_json::to_string(&gated["tools"]).unwrap(),
        "narrowing must not change the tools array"
    );
    assert_eq!(full["tools"].as_array().unwrap().len(), 3);
    assert_eq!(
        full["tool_choice"],
        json!({"type":"allowed_tools","mode":"auto","tools":[{"type":"function","name":"read"},{"type":"function","name":"todo"}]})
    );
    assert_eq!(
        gated["tool_choice"]["tools"],
        json!([{"type":"function","name":"todo"}])
    );
    assert!(!String::from_utf8_lossy(&seen[0]).contains(llm::tool_offer::MARK));
    let plain = fake::body(&seen[2]);
    let names: Vec<&str> = plain["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["todo"]);
    assert!(plain.get("tool_choice").is_none());
}

#[test]
fn strict_tools_keep_the_edit_guidance_tool_unpromoted() {
    let schema = json!({"type":"object","properties":{"input":{"type":"string"}},"required":["input"],"additionalProperties":false});
    let req = Chat {
        messages: vec![json!({"role":"user","content":"hi"})],
        tools: vec![
            json!({"type":"function","function":{"name":"edit","description":"e","parameters":schema.clone()}}),
            json!({"type":"function","function":{"name":"write_notes","description":"w","parameters":schema.clone()}}),
        ],
        temperature: 0.0,
        max_tokens: 64,
        seed: None,
    };
    let mut profile = llm::profiles::ModelProfile::minimal("anthropic", "claude-test");
    profile.capabilities.strict_tools = true;
    let body = anthropic_request_body("claude-test", &req, false, Some(&profile)).unwrap();
    assert_eq!(body["tools"][0]["name"], "edit");
    assert!(body["tools"][0].get("strict").is_none());
    assert_eq!(body["tools"][0]["input_schema"], schema);
    assert_eq!(body["tools"][1]["name"], "write_notes");
    assert_eq!(body["tools"][1]["strict"], true);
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
