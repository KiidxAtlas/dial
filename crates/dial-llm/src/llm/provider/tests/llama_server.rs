use super::*;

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
