use super::*;

mod schema_fit;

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
    let chat = llm::request_body("gpt", &req, 10, false).unwrap();
    let messages = anthropic_request_body("claude-test", &req, false, None).unwrap();
    let mut profile = llm::profiles::ModelProfile::minimal("openai", "gpt");
    profile.capabilities.strict_tools = true;
    let responses = llm::responses::request("gpt", &req, Some(&profile)).unwrap();
    let response_tool = &responses["tools"][0]["tools"][0];
    assert_eq!(response_tool["strict"], false);
    // Responses also states the object type on each branch, which xAI requires.
    let mut typed = parameters.clone();
    for branch in typed["oneOf"].as_array_mut().unwrap() {
        branch["type"] = json!("object");
    }
    for (tool, expected) in [
        (&chat["tools"][0]["function"], &parameters),
        (response_tool, &typed),
    ] {
        assert_eq!(tool["name"], "search");
        assert_eq!(&tool["parameters"], expected);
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
fn messages_widens_factored_properties_before_discarding_root_branches() {
    let mut req = request();
    let branch = |choice| {
        json!({"properties":{
            "mode":{"type":"string","enum":[choice]},"count":{"type":"string"}
        }})
    };
    let schema = json!({
        "properties":{"mode":{},"count":{"type":"integer"},"other":{"description":"keep"}},
        "oneOf":[branch("one")],"allOf":[branch("all")],"anyOf":[branch("any")]
    });
    req.tools = vec![json!({"function":{"name":"test","parameters":schema}})];
    let body = anthropic_request_body("claude-test", &req, false, None).unwrap();
    assert_eq!(
        body["tools"][0]["input_schema"],
        json!({"properties":{
            "mode":{"type":"string","enum":["one","any","all"]},
            "count":{"type":"integer"},"other":{"description":"keep"}
        }})
    );
    assert_eq!(req.tools[0]["function"]["parameters"], schema);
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
fn new_claude_releases_defer_unloaded_tools_without_a_dial_update() {
    for model in ["claude-mythos-5-2", "claude-opus-5-6", "claude-newfamily-9"] {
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
fn first_party_anthropic_needs_both_loaded_and_deferred_tools_to_send_references() {
    let server = fake::serve(vec![anthropic_ok(), anthropic_ok()]);
    let _first_party = llm::anthropic::test_first_party(&server.url);
    let mut remote = first_party_anthropic(&server, "claude-opus-5-5");
    for deferred in [false, true] {
        let mut req = tool_surface_request(true);
        for tool in &mut req.tools {
            let mut mark = llm::tool_offer::mark_of(tool);
            mark.deferred = deferred;
            llm::tool_offer::mark(tool, mark);
        }
        remote.chat(None, &req, 5, None).unwrap();
    }
    let seen = server.requests();
    assert_eq!(seen.len(), 2);
    for raw in &seen {
        assert_plain_anthropic_tools(raw);
    }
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
        assert_plain_anthropic_tools(&server.requests()[0]);
    }
}

fn assert_plain_anthropic_tools(raw: &[u8]) {
    let body = fake::body(raw);
    let names: Vec<&str> = body["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["lsp", "read", "tool_load"]);
    let raw = String::from_utf8_lossy(raw);
    assert!(!raw.contains("defer_loading") && !raw.contains("tool_reference"));
    assert!(raw.contains("Selection persisted"));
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
fn only_bound_api_key_sessions_on_the_openai_api_try_a_websocket_and_a_refusal_uses_http() {
    let completed = || {
        Script::Sse(format!(
            "data: {}\n\n",
            json!({"type":"response.completed","response":{"id":"r","status":"completed","output":[{"type":"message","id":"m","role":"assistant","content":[{"type":"output_text","text":"ok"}]}],"usage":{"input_tokens":1,"output_tokens":1}}})
        ))
    };
    let upgrades = |server: &fake::Fake| {
        server
            .requests()
            .iter()
            .map(|raw| raw.starts_with(b"GET "))
            .collect::<Vec<_>>()
    };
    let remote = |server: &fake::Fake| {
        backend(endpoint(&format!("{}/v1", server.url)))
            .with_protocol(Some(ApiProtocol::Responses))
            .with_codex_websocket(true)
    };

    let server = fake::serve(vec![
        fake::json(404, &json!({"error":"no upgrade"})),
        completed(),
        completed(),
    ]);
    let first_party = llm::responses::test_first_party(&server.url);
    let mut bound = remote(&server).with_session_id(format!("api-socket-{}", server.url));
    for _ in 0..2 {
        assert_eq!(bound.chat(None, &request(), 5, None).unwrap().text, "ok");
    }
    assert_eq!(
        upgrades(&server),
        [true, false, false],
        "one refused upgrade, then HTTP for good"
    );
    drop(first_party);

    for (case, first_party, bind, enabled) in [
        ("another host", false, true, true),
        ("no bound session", true, false, true),
        ("setting off", true, true, false),
    ] {
        let server = fake::serve(vec![completed()]);
        let _first_party = first_party.then(|| llm::responses::test_first_party(&server.url));
        let mut plain = remote(&server).with_codex_websocket(enabled);
        if bind {
            plain = plain.with_session_id(format!("api-http-{}", server.url));
        }
        assert_eq!(plain.chat(None, &request(), 5, None).unwrap().text, "ok");
        assert_eq!(upgrades(&server), [false], "{case}");
    }
}
