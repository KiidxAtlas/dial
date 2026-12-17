use super::*;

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
