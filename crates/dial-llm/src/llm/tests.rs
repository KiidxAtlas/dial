use super::*;
use std::io::Write;
use std::net::TcpListener;
use std::thread::JoinHandle;

#[test]
fn local_json_accepts_exact_limit_but_never_parses_a_truncated_prefix() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    assert!(read_json_within(&path, 4).is_none());
    for (bytes, expected) in [("null", Some(Value::Null)), ("null ", None), ("nope", None)] {
        std::fs::write(&path, bytes).unwrap();
        assert_eq!(read_json_within(&path, 4), expected);
    }
}

/// Serve exactly one HTTP request with a canned response; returns the base
/// URL and a handle yielding the raw request bytes the client sent.
fn serve_once(status: u16, body: Vec<u8>) -> (String, JoinHandle<Vec<u8>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let handle = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = Vec::new();
        let mut chunk = [0u8; 4096];
        let header_end = loop {
            let count = stream.read(&mut chunk).unwrap();
            assert!(count > 0, "client closed before sending a request");
            request.extend_from_slice(&chunk[..count]);
            if let Some(at) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                break at + 4;
            }
        };
        let headers = String::from_utf8_lossy(&request[..header_end]).to_ascii_lowercase();
        let length: usize = headers
            .lines()
            .find_map(|line| line.strip_prefix("content-length:"))
            .map(|value| value.trim().parse().unwrap())
            .unwrap_or(0);
        while request.len() < header_end + length {
            let count = stream.read(&mut chunk).unwrap();
            assert!(count > 0, "client closed mid-body");
            request.extend_from_slice(&chunk[..count]);
        }
        let head = format!(
            "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        // The client may hang up early (oversized responses); that is fine.
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(&body);
        let _ = stream.flush();
        request
    });
    (url, handle)
}

fn request(tools: Vec<Value>, seed: Option<u64>) -> Chat {
    Chat {
        messages: vec![json!({"role": "user", "content": "SECRET-PROMPT"})],
        tools,
        temperature: 0.0,
        max_tokens: 16,
        seed,
    }
}

fn body_of(raw: &[u8]) -> Value {
    let at = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
    serde_json::from_slice(&raw[at..]).unwrap()
}

#[test]
fn text_reply_and_request_shape() {
    let reply = json!({
        "choices": [{"finish_reason": "stop", "message": {"role": "assistant", "content": "hello"}}],
        "usage": {"prompt_tokens": 7, "completion_tokens": 2}
    });
    let (url, server) = serve_once(200, reply.to_string().into_bytes());
    let reply = chat(&url, SERVER_MODEL, &request(vec![], Some(9)), 5).unwrap();
    assert_eq!(reply.text, "hello");
    assert!(reply.tool_calls.is_empty());
    assert_eq!(reply.finish_reason, "stop");
    assert_eq!(
        (reply.prompt_tokens, reply.completion_tokens),
        (Some(7), Some(2))
    );
    let sent = body_of(&server.join().unwrap());
    assert_eq!(sent["model"], SERVER_MODEL);
    assert_eq!(sent["seed"], 9);
    assert_eq!(sent["stream"], false);
    assert_eq!(sent["max_tokens"], 16);
    assert_eq!(sent.get("tools"), Some(&json!([])));
}

#[test]
fn tool_call_with_string_arguments() {
    let reply = json!({
        "choices": [{"finish_reason": "tool_calls", "message": {
            "role": "assistant", "content": null,
            "tool_calls": [{"id": "abc", "type": "function",
                "function": {"name": "read_file", "arguments": "{\"path\": \"a.txt\"}"}}]
        }}],
    });
    let (url, server) = serve_once(200, reply.to_string().into_bytes());
    let tool = json!({"type": "function", "function": {"name": "read_file", "parameters": {"type": "object"}}});
    let reply = chat(&url, SERVER_MODEL, &request(vec![tool], None), 5).unwrap();
    assert_eq!(reply.text, "");
    assert_eq!(reply.finish_reason, "tool_calls");
    assert_eq!(
        reply.tool_calls,
        vec![ToolCall {
            id: "abc".into(),
            name: "read_file".into(),
            arguments: json!({"path": "a.txt"}),
            malformed_arguments: false,
        }]
    );
    assert_eq!(reply.prompt_tokens, None);
    let sent = body_of(&server.join().unwrap());
    assert_eq!(sent["tools"][0]["function"]["name"], "read_file");
    assert!(sent.get("seed").is_none());
}

#[test]
fn malformed_and_missing_fields_are_tolerated() {
    let body = json!({
        "choices": [{"message": {"content": "", "tool_calls": [
            {"function": {"name": "a", "arguments": "{not json"}},
            {"function": {"name": "b", "arguments": "[1, 2]"}},
            {"id": "dup", "function": {"name": "c", "arguments": {"x": 1}}},
            {"id": "dup", "function": {"name": "d"}},
            {"function": {"name": "e", "arguments": ""}},
            {"function": {"arguments": 7}}
        ]}}]
    });
    let reply = parse_reply(body.to_string().as_bytes()).unwrap();
    let calls = &reply.tool_calls;
    assert_eq!(calls[0].id, "call_0");
    assert!(calls[0].malformed_arguments && calls[0].arguments == json!("{not json"));
    assert!(
        calls[1].malformed_arguments,
        "non-object arguments are malformed"
    );
    assert_eq!(
        (calls[2].id.as_str(), calls[2].arguments.clone()),
        ("dup", json!({"x": 1}))
    );
    assert_eq!(calls[3].id, "call_3", "repeated ids are replaced");
    assert!(!calls[3].malformed_arguments && calls[3].arguments == json!({}));
    assert!(!calls[4].malformed_arguments && calls[4].arguments == json!({}));
    assert_eq!(calls[5].name, "");
    assert!(calls[5].malformed_arguments);
    assert_eq!(reply.finish_reason, "");
}

#[test]
fn malformed_arguments_round_trip_over_http() {
    let reply = json!({"choices": [{"finish_reason": "tool_calls", "message": {"content": null, "tool_calls": [
        {"id": "t1", "function": {"name": "bash", "arguments": "{\"cmd\": "}}]}}]});
    let (url, _server) = serve_once(200, reply.to_string().into_bytes());
    let reply = chat(&url, SERVER_MODEL, &request(vec![], None), 5).unwrap();
    assert!(reply.tool_calls[0].malformed_arguments);
    // History replay must stay valid for the server's json.loads.
    let message = assistant_message(&reply);
    assert_eq!(message["tool_calls"][0]["function"]["arguments"], "{}");
    assert_eq!(message["content"], Value::Null);
}

#[test]
fn http_error_status_and_bounded_body() {
    let (url, server) = serve_once(500, "x".repeat(100_000).into_bytes());
    let error = chat(&url, SERVER_MODEL, &request(vec![], None), 5)
        .unwrap_err()
        .to_string();
    server.join().unwrap();
    assert!(error.contains("HTTP 500"), "{error}");
    assert!(
        error.len() < 700,
        "error not bounded: {} bytes",
        error.len()
    );
    assert!(error.ends_with('…'));
    assert!(!error.contains("SECRET-PROMPT"));
}

#[test]
fn template_rejection_is_not_reported_as_a_missing_model() {
    for (status, message, missing) in [
        (404, "System message must be at the beginning.", false),
        (400, "System message must be at the beginning.", false),
        (404, "Model not found", true),
    ] {
        let body = json!({"error": {"message": message}}).to_string();
        let (url, server) = serve_once(status, body.into_bytes());
        let error = chat(&url, SERVER_MODEL, &request(vec![], None), 5)
            .unwrap_err()
            .to_string();
        server.join().unwrap();
        assert!(error.contains(message), "{error}");
        assert_eq!(error.contains("refresh /models"), missing, "{error}");
        assert_eq!(error.contains("chat template"), !missing, "{error}");
    }
}

#[test]
fn oversized_success_response_is_rejected() {
    let filler = "y".repeat(MAX_RESPONSE_BYTES + 10);
    let body = json!({"choices": [{"message": {"content": filler}}]}).to_string();
    let (url, _server) = serve_once(200, body.into_bytes());
    let error = chat(&url, SERVER_MODEL, &request(vec![], None), 10)
        .unwrap_err()
        .to_string();
    assert!(error.contains("exceeds"), "{error}");
}

#[test]
fn unreachable_server_error_has_no_prompt() {
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let error = chat(
        &format!("http://127.0.0.1:{port}"),
        SERVER_MODEL,
        &request(vec![], None),
        2,
    )
    .unwrap_err()
    .to_string();
    assert!(!error.contains("SECRET-PROMPT"), "{error}");
}

#[test]
fn local_text_call_repair_cannot_turn_a_truncation_into_an_action() {
    let tools = vec![json!({"type":"function","function":{"name":"read"}})];
    let call = r#"<tool_call>{"name":"read","arguments":{"path":"a"}}</tool_call>"#;
    for (reason, lifted) in [("length", false), ("content_filter", false), ("stop", true)] {
        let mut reply = Reply {
            text: call.into(),
            finish_reason: reason.into(),
            ..Default::default()
        };
        lift_text_calls(&mut reply, "http://localhost/v1/chat/completions", &tools);
        assert_eq!(reply.text_calls_lifted, lifted, "{reason}");
        assert_eq!(!reply.tool_calls.is_empty(), lifted, "{reason}");
        if !lifted {
            assert_eq!(reply.finish_reason, reason);
        }
    }
}

#[test]
fn thinking_tool_handoff_uses_the_first_enabled_complete_call() {
    let local = "http://localhost/v1/chat/completions";
    let read = json!({"type":"function","function":{"name":"read"}});
    let req = request(vec![read], None);
    let empty = request(vec![], None);
    let mut enabled = profiles::ModelProfile::minimal("endpoint", SERVER_MODEL);
    enabled.thinking_tool_calls = true;
    let mut forced = enabled.clone();
    forced.force_tool_choice_none = true;
    let mut repair = enabled.clone();
    repair.tool_repair = true;
    let marker = r#"@tool {"name":"read","arguments":{"path":"a"}}"#;
    let reply = |thinking: &str| Reply {
        finish_reason: "stop".into(),
        reasoning: thinking.into(),
        ..Default::default()
    };
    let mut accepted = reply(marker);
    finish_chat_tools(&mut accepted, local, &req, Some(&enabled), None).unwrap();
    assert!(accepted.text_calls_lifted && accepted.reasoning.is_empty());
    assert_eq!(accepted.tool_calls[0].arguments, json!({"path":"a"}));

    for (req, profile) in [
        (&req, None),
        (&empty, Some(&enabled)),
        (&req, Some(&forced)),
        (&req, Some(&repair)),
    ] {
        let mut refused = reply(marker);
        finish_chat_tools(&mut refused, local, req, profile, None).unwrap();
        assert_eq!(refused, reply(marker));
    }
    let mut native = reply(marker);
    native.tool_calls = accepted.tool_calls;
    let mut answer = Reply {
        text: "speculative answer".into(),
        ..reply(&format!(
            "Need a lookup.\n{marker}\nMore thinking.\n{}",
            marker.replace("\"a\"", "\"b\"")
        ))
    };
    assert!(finish_chat_tools(&mut answer, local, &req, Some(&enabled), None).unwrap());
    assert!(answer.text.is_empty());
    assert_eq!(answer.reasoning, "Need a lookup.");
    assert_eq!(answer.tool_calls.len(), 1);
    assert_eq!(answer.tool_calls[0].arguments, json!({"path":"a"}));
    let mut after_example = reply(&format!(
        "````json\n```\n{marker}\n````\n{}",
        marker.replace("\"a\"", "\"b\"")
    ));
    assert!(finish_chat_tools(&mut after_example, local, &req, Some(&enabled), None).unwrap());
    assert_eq!(after_example.tool_calls[0].arguments, json!({"path":"b"}));
    let visible_marker = Reply {
        text: marker.into(),
        ..reply("")
    };
    let truncated = Reply {
        finish_reason: "length".into(),
        ..reply(marker)
    };
    let no_finish = Reply {
        finish_reason: String::new(),
        ..reply(marker)
    };
    for mut refused in [
        native,
        visible_marker,
        truncated,
        no_finish,
        reply(&format!("```json\n{marker}")),
        reply(&format!("~~~json\n{marker}\n~~~")),
        reply(&format!("> {marker}")),
        reply(&marker.replace("read", "edit")),
        reply(&marker.replace(r#"{"path":"a"}"#, "[]")),
    ] {
        let original = refused.clone();
        finish_chat_tools(&mut refused, local, &req, Some(&enabled), None).unwrap();
        assert_eq!(refused, original);
    }
    let build = |url, req, profile| profiled_chat_body(url, SERVER_MODEL, req, 5, true, profile);
    let (body, _) = build(local, &req, Some(&enabled)).unwrap();
    assert!(
        body["messages"][0]["content"]
            .as_str()
            .unwrap()
            .contains("@tool")
    );
    assert_eq!(body["tools"], json!(req.tools));
    for (req, profile) in [
        (&req, None),
        (&empty, Some(&enabled)),
        (&req, Some(&forced)),
        (&req, Some(&repair)),
    ] {
        let (body, _) = build(local, req, profile).unwrap();
        assert_eq!(body["messages"], json!(req.messages));
    }
    assert!(build("https://example.com/v1", &req, Some(&enabled)).is_err());
}

/// A single-call request does not make a second text call a transport error: like two native
/// calls under `parallel_tool_calls: false`, both reach the agent, whose one-call contract answers
/// the surplus call.
#[test]
fn dialect_reply_with_a_surplus_call_on_a_single_call_request_keeps_every_call() {
    let url = "http://localhost/v1/chat/completions";
    let req = request(
        vec![
            json!({"type":"function","function":{"name":"read","parameters":{
            "type":"object","properties":{"path":{"type":"string"}}}}}),
        ],
        None,
    );
    let mut profile = profiles::ModelProfile::minimal("llama-cpp", SERVER_MODEL);
    profile.capabilities.parallel_tool_calls = Some(false);
    let native_calls = ["a", "b"].map(|path| ToolCall {
        id: format!("call_{path}"),
        name: "read".into(),
        arguments: json!({"path": path}),
        malformed_arguments: false,
    });
    let mut native = Reply {
        tool_calls: native_calls.to_vec(),
        finish_reason: "tool_calls".into(),
        ..Default::default()
    };
    finish_chat_tools(&mut native, url, &req, Some(&profile), None).unwrap();
    assert_eq!(native.tool_calls.len(), 2);

    profile.tool_dialect = Some(tool_dialect::ToolDialect::Qwen3);
    let mut lifted = Reply {
        text: native_calls
            .iter()
            .map(|call| {
                format!(
                    "<tool_call>\n{}\n</tool_call>",
                    json!({"name": call.name, "arguments": call.arguments})
                )
            })
            .collect::<Vec<_>>()
            .join("\n"),
        finish_reason: "stop".into(),
        ..Default::default()
    };
    finish_chat_tools(&mut lifted, url, &req, Some(&profile), profile.tool_dialect).unwrap();
    assert!(lifted.text_calls_lifted && lifted.text.is_empty());
    let pairs = |reply: &Reply| -> Vec<(String, Value)> {
        reply
            .tool_calls
            .iter()
            .map(|call| (call.name.clone(), call.arguments.clone()))
            .collect()
    };
    assert_eq!(pairs(&lifted), pairs(&native));
}

#[test]
fn server_dropped_tool_call_is_detectable() {
    let body = json!({"choices": [{"finish_reason": "tool_calls", "message": {"role": "assistant", "content": null}}]});
    let reply = parse_reply(body.to_string().as_bytes()).unwrap();
    assert!(reply.dropped_tool_call());
    let text = json!({"choices": [{"finish_reason": "stop", "message": {"content": "done"}}]});
    assert!(
        !parse_reply(text.to_string().as_bytes())
            .unwrap()
            .dropped_tool_call()
    );
}

#[test]
fn history_helpers_match_openai_shape() {
    let reply = Reply {
        text: "thinking".into(),
        tool_calls: vec![ToolCall {
            id: "c1".into(),
            name: "ls".into(),
            arguments: json!({"dir": "."}),
            malformed_arguments: false,
        }],
        finish_reason: "tool_calls".into(),
        prompt_tokens: None,
        completion_tokens: None,
        ..Default::default()
    };
    let message = assistant_message(&reply);
    assert_eq!(message["content"], "thinking");
    assert_eq!(
        message["tool_calls"][0]["function"]["arguments"],
        "{\"dir\":\".\"}"
    );
    assert_eq!(message["tool_calls"][0]["type"], "function");
    assert_eq!(
        tool_message("c1", "out"),
        json!({"role": "tool", "tool_call_id": "c1", "content": "out"})
    );
    let plain = assistant_message(&Reply {
        tool_calls: vec![],
        text: String::new(),
        ..reply
    });
    assert_eq!(plain, json!({"role": "assistant", "content": ""}));
}

#[test]
fn docker_desktop_names_are_local_hosts() {
    assert!(is_local_host("model-runner.docker.internal"));
    assert!(is_local_host("host.docker.internal"));
    assert!(is_local_host("172.17.0.1"));
    assert!(!is_local_host("docker.internal.example.com"));
    assert!(!is_local_host("evildocker.internal"));
}

#[test]
fn sampler_grammar_rejection_explains_backend_fault_without_weakening_validation() {
    for (status, message, grammar_hint) in [
        (
            400,
            "Failed to initialize samplers: failed to parse grammar",
            true,
        ),
        (
            400,
            "Failed to initialize samplers: not enough memory",
            false,
        ),
        (
            500,
            "Failed to initialize samplers: failed to parse grammar",
            false,
        ),
    ] {
        let body = json!({"error": {"message": message}}).to_string();
        let (url, server) = serve_once(status, body.into_bytes());
        let error = chat(&url, SERVER_MODEL, &request(vec![], None), 5)
            .unwrap_err()
            .to_string();
        server.join().unwrap();
        assert!(error.contains(message), "{error}");
        assert_eq!(
            error.contains("server/schema compatibility fault"),
            grammar_hint,
            "{error}"
        );
        assert_eq!(
            error.contains("If this endpoint is Docker Model Runner"),
            grammar_hint,
            "Docker-specific advice must be conditional: {error}"
        );
        assert_eq!(
            error.contains("If that provider is already selected"),
            grammar_hint,
            "the hint must also cover an already selected Docker route: {error}"
        );
        assert_eq!(
            error.contains("Do not retry an unchanged request"),
            grammar_hint,
            "{error}"
        );
    }
}

#[test]
fn unprofiled_openai_reasoning_models_get_max_completion_tokens() {
    let shaped = |url: &str, model: &str| {
        let mut body = request_body(model, &request(vec![], None), 5, false).unwrap();
        apply_openai_reasoning_limit(&mut body, url, model);
        body
    };
    let openai = "https://api.openai.com/v1/chat/completions";
    for model in ["o3", "gpt-5"] {
        let body = shaped(openai, model);
        assert_eq!(body["max_completion_tokens"], 16, "{model}");
        assert!(body.get("max_tokens").is_none(), "{model}");
    }
    // Non-reasoning models and other OpenAI-compatible hosts keep `max_tokens`.
    assert_eq!(shaped(openai, "gpt-4o")["max_tokens"], 16);
    let other = shaped("https://compatible.example.com/v1/chat/completions", "o3");
    assert_eq!(other["max_tokens"], 16);
    assert!(other.get("max_completion_tokens").is_none());
}

#[test]
fn x_should_retry_false_marks_a_retryable_failure_as_not_resendable() {
    let body = Bounded {
        data: br#"{"error":{"type":"overloaded_error","message":"Overloaded"}}"#.to_vec(),
        truncated: false,
    };
    let refused = retry::ServerHints {
        should_retry: Some(false),
        ..Default::default()
    };
    let error = http_error(529, &body, None, refused);
    let http = error.downcast_ref::<HttpError>().unwrap();
    assert!(http.retry_refused);
    assert!(http.class.is_retryable(), "the class still drives fallback");
    assert!(!is_transient(&error));
    let ordinary = http_error(529, &body, None, retry::ServerHints::default());
    assert!(is_transient(&ordinary));
}
#[test]
fn http_policy_preserves_explicit_redirect_proxy_and_deadline_choices() {
    let agent = agent_with_policy(
        HttpPolicy {
            redirects: RedirectPolicy::Refuse,
            proxy: ProxyPolicy::Direct,
            deadline: HttpDeadline::WholeRequest(Some(Duration::from_secs(3))),
        },
        None,
    );
    assert_eq!(agent.config().max_redirects(), 0);
    assert!(agent.config().proxy().is_none());
    assert_eq!(
        agent.config().timeouts().global,
        Some(Duration::from_secs(3))
    );
    let download = agent_with_policy(
        HttpPolicy {
            redirects: RedirectPolicy::Follow(10),
            proxy: ProxyPolicy::Direct,
            deadline: HttpDeadline::WholeRequest(None),
        },
        None,
    );
    assert_eq!(download.config().max_redirects(), 10);
    assert_eq!(download.config().timeouts().global, None);
    let streaming = agent_with(
        30,
        false,
        None,
        Some(Patience::new(
            Some(Duration::from_secs(30)),
            Duration::from_secs(5),
        )),
    );
    assert_eq!(streaming.config().timeouts().global, None);
    assert_eq!(streaming.config().max_redirects(), 0);
}

#[test]
fn reasoning_details_replay_only_to_the_route_that_produced_them() {
    let url = "https://openrouter.ai/api/v1/chat/completions";
    let model = "anthropic/claude-x";
    let details = vec![json!({"type": "reasoning.encrypted", "index": 0, "data": "opaque"})];
    // The non-streamed parser merges the message's blocks; dispatch then scopes them.
    let mut reply = parse_reply(
        json!({"choices": [{"finish_reason": "stop", "message": {
            "role": "assistant", "content": "hi", "reasoning_details": details
        }}]})
        .to_string()
        .as_bytes(),
    )
    .unwrap();
    scope_reasoning_details(&mut reply, url, model);
    assert_eq!(
        reply.reasoning_details.route,
        "openrouter.ai/anthropic/claude-x"
    );
    let mut req = request(vec![], None);
    req.messages.push(assistant_message(&reply));
    // (url, model, routed, replayed)
    for (url, model, routed, replayed) in [
        (url, model, true, true),
        (url, "openai/gpt-x", true, false),
        (
            "https://other.example/v1/chat/completions",
            model,
            true,
            false,
        ),
        (url, model, false, false),
    ] {
        let route = routed.then_some((url, policy::ChatWire::default()));
        let body = wire_body(model, &req, false, route).unwrap();
        let sent = &body["messages"][1];
        assert!(sent.get("dial_reasoning_details").is_none(), "{sent}");
        assert_eq!(
            sent.get("reasoning_details"),
            replayed.then_some(&Value::Array(details.clone())),
            "{url} {model} routed={routed}"
        );
    }
}

#[test]
fn remote_chat_tools_type_root_union_branches_and_local_prompts_stay_as_authored() {
    let branches = json!([{"required": ["code"]}, {"required": ["action"]}]);
    let tool = json!({"type": "function", "function": {"name": "eval", "parameters": {
        "type": "object", "properties": {"code": {}, "action": {}}, "anyOf": branches}}});
    let req = request(vec![tool], None);
    let sent = |url| {
        let body = wire_body("x-ai/grok", &req, false, Some((url, Default::default()))).unwrap();
        body["tools"][0]["function"]["parameters"]["anyOf"].clone()
    };
    assert_eq!(
        sent("https://openrouter.ai/api/v1/chat/completions"),
        json!([{"type": "object", "required": ["code"]}, {"type": "object", "required": ["action"]}])
    );
    assert_eq!(sent("http://127.0.0.1:1234/v1/chat/completions"), branches);
}

#[test]
fn remote_chat_tools_omit_forbidden_properties_and_local_prompts_stay_as_authored() {
    let authored = json!({"type": "object", "properties": {"call": {}, "command": {}}, "oneOf": [
        {"type": "object", "required": ["call"], "properties": {"command": false}}]});
    let tool = json!({"type": "function", "function": {"name": "jobs", "parameters": authored}});
    let req = request(vec![tool], None);
    let sent = |model, url| {
        let body = wire_body(model, &req, false, Some((url, Default::default()))).unwrap();
        body["tools"][0]["function"]["parameters"].clone()
    };
    let mut relaxed = authored.clone();
    relaxed["oneOf"][0]["properties"] = json!({});
    let remote = "https://api.x.ai/v1/chat/completions";
    assert_eq!(sent("other", remote), relaxed);
    for model in ["grok-4.7", "x-ai/grok-4.7"] {
        let params = sent(model, remote);
        assert_eq!(params["type"], "object");
        assert!(params.get("oneOf").is_none());
        assert_eq!(params["properties"], authored["properties"]);
    }
    let local = "http://127.0.0.1:1234/v1/chat/completions";
    assert_eq!(sent("grok-4", local), authored);
}

#[test]
fn chat_wire_rules_shape_stream_usage_tool_ids_and_reasoning_history() {
    let call = |id: &str| json!({"id": id, "type": "function", "function": {"name": "read", "arguments": "{}"}});
    let mut req = request(vec![], None);
    req.messages.extend([
        json!({"role": "assistant", "content": "", "reasoning_content": "why",
            "tool_calls": [call("call_abc-123_long"), call("AbC123xyz")]}),
        json!({"role": "tool", "tool_call_id": "call_abc-123_long", "content": "a"}),
        json!({"role": "tool", "tool_call_id": "AbC123xyz", "content": "b"}),
    ]);
    let build = |url| profiled_chat_body(url, "m", &req, 5, true, None).unwrap().0;

    let mistral = build("https://api.mistral.ai/v1/chat/completions");
    let messages = &mistral["messages"];
    let rewritten = messages[1]["tool_calls"][0]["id"].as_str().unwrap();
    assert_eq!(rewritten.len(), 9);
    assert!(
        rewritten.bytes().all(|b| b.is_ascii_alphanumeric()),
        "{rewritten}"
    );
    assert_eq!(
        messages[2]["tool_call_id"], rewritten,
        "call and result still match"
    );
    // An id already in Mistral's form is kept, and the rewrite is stable across requests.
    assert_eq!(messages[1]["tool_calls"][1]["id"], "AbC123xyz");
    assert_eq!(messages[3]["tool_call_id"], "AbC123xyz");
    assert_eq!(build("https://api.mistral.ai/v1/chat/completions"), mistral);
    assert!(messages[1].get("reasoning_content").is_none());
    assert_eq!(mistral["stream_options"], json!({"include_usage": true}));

    let cerebras = build("https://api.cerebras.ai/v1/chat/completions");
    assert!(cerebras.get("stream_options").is_none());

    let openai = build("https://api.openai.com/v1/chat/completions");
    assert_eq!(openai["stream_options"], json!({"include_usage": true}));
    assert_eq!(
        openai["messages"],
        json!(req.messages),
        "other hosts keep ids and reasoning"
    );
}

#[test]
fn chat_wire_rules_name_the_model_and_output_limit_as_each_host_documents() {
    let req = request(vec![], None);
    let limit = json!(req.max_tokens);
    // (url, catalog model, wire model, output-limit field)
    for (url, model, wire_model, field) in [
        (
            "https://api.fireworks.ai/inference/v1/chat/completions",
            "kimi-k2.6",
            "accounts/fireworks/models/kimi-k2p6",
            "max_tokens",
        ),
        (
            "https://api.fireworks.ai/inference/v1/chat/completions",
            "glm-5.2-fast",
            "accounts/fireworks/routers/glm-5p2-fast",
            "max_tokens",
        ),
        (
            "https://api.fireworks.ai/inference/v1/chat/completions",
            "accounts/fireworks/models/kimi-k2p6",
            "accounts/fireworks/models/kimi-k2p6",
            "max_tokens",
        ),
        (
            "https://api.cline.bot/api/v1/chat/completions",
            "kimi-k3",
            "cline-pass/kimi-k3",
            "max_tokens",
        ),
        (
            "https://api.cline.bot/api/v1/chat/completions",
            "cline-free/solar-mini4",
            "cline-free/solar-mini4",
            "max_tokens",
        ),
        (
            "https://zenmux.ai/api/v1/chat/completions",
            "openai/gpt-5",
            "openai/gpt-5",
            "max_completion_tokens",
        ),
        (
            "https://api.groq.com/openai/v1/chat/completions",
            "openai/gpt-oss-120b",
            "openai/gpt-oss-120b",
            "max_tokens",
        ),
    ] {
        let body = profiled_chat_body(url, model, &req, 5, true, None)
            .unwrap()
            .0;
        assert_eq!(body["model"], wire_model, "{url} {model}");
        assert_eq!(body[field], limit, "{url} {model}");
        let other = if field == "max_tokens" {
            "max_completion_tokens"
        } else {
            "max_tokens"
        };
        assert!(body.get(other).is_none(), "{url} {model}: {body}");
    }
}

#[test]
fn chat_reasoning_requests_are_recognized_in_every_thinking_spelling() {
    let mut reasoning_api = profiles::ModelProfile::minimal("endpoint", "gpt-x");
    reasoning_api.capabilities.reasoning = profiles::ReasoningApi::OpenaiEffort;
    for (label, body, profile, expected) in [
        ("plain", json!({}), None, false),
        (
            "openai effort",
            json!({"reasoning_effort":"high"}),
            None,
            true,
        ),
        (
            "openai off",
            json!({"reasoning_effort":"none"}),
            None,
            false,
        ),
        (
            "openrouter effort",
            json!({"reasoning":{"effort":"low"}}),
            None,
            true,
        ),
        (
            "openrouter off",
            json!({"reasoning":{"enabled":false}}),
            Some(&reasoning_api),
            false,
        ),
        ("zai on", json!({"thinking":{"type":"enabled"}}), None, true),
        (
            "zai off",
            json!({"thinking":{"type":"disabled"}}),
            Some(&reasoning_api),
            false,
        ),
        ("qwen on", json!({"enable_thinking":true}), None, true),
        (
            "qwen off",
            json!({"enable_thinking":false}),
            Some(&reasoning_api),
            false,
        ),
        (
            "template on",
            json!({"chat_template_kwargs":{"enable_thinking":true}}),
            None,
            true,
        ),
        (
            "venice off",
            json!({"reasoning_effort":"high","venice_parameters":{"disable_thinking":true}}),
            None,
            false,
        ),
        (
            "reasoning model default effort",
            json!({}),
            Some(&reasoning_api),
            true,
        ),
    ] {
        assert_eq!(requests_reasoning(&body, profile), expected, "{label}");
    }
}
