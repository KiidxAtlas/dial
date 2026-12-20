use super::*;
use crate::llm::profiles::{ModelProfile, OutputLimit};

#[test]
fn repair_format_replaces_tools_only_on_the_repair_request() {
    let endpoint = Endpoint {
        url: "http://localhost",
        auth: None,
        model: "m",
        headers: &[],
    };
    let req = Chat {
        messages: vec![serde_json::json!({"role": "user", "content": "hi"})],
        tools: vec![serde_json::json!({"type": "function", "function": {
            "name": "read",
            "parameters": {"type": "object", "properties": {"path": {"type": "string"}}}
        }})],
        temperature: 0.0,
        max_tokens: 64,
        seed: None,
    };
    let mut profile = ModelProfile::minimal("ollama", "m");
    profile.capabilities.output_limit = OutputLimit::MaxTokens;
    let plain = request(&endpoint, &req, Some(&profile), None, "main").unwrap();
    assert!(plain.get("format").is_none());
    assert!(plain.get("tools").is_some());

    profile.tool_repair = true;
    let repair = request(&endpoint, &req, Some(&profile), None, "main").unwrap();
    assert_eq!(repair["format"]["oneOf"].as_array().map(Vec::len), Some(1));
    assert!(repair.get("tools").is_none());
}

fn chat() -> Chat {
    Chat {
        messages: vec![serde_json::json!({"role": "user", "content": "hi"})],
        tools: vec![],
        temperature: 0.2,
        max_tokens: 64,
        seed: None,
    }
}

const ENDPOINT: Endpoint<'static> = Endpoint {
    url: "http://localhost",
    auth: None,
    model: "m",
    headers: &[],
};

#[test]
fn the_planned_window_is_requested_unless_a_profile_sets_its_own() {
    let unprofiled = request(&ENDPOINT, &chat(), None, Some(32768), "main").unwrap();
    assert_eq!(unprofiled["options"]["num_ctx"], 32768);
    let unknown = request(&ENDPOINT, &chat(), None, None, "main").unwrap();
    assert!(unknown["options"].get("num_ctx").is_none());
    let mut profile = ModelProfile::minimal("ollama", "m");
    profile.capabilities.output_limit = OutputLimit::MaxTokens;
    profile.context_window = Some(8192);
    let pinned = request(&ENDPOINT, &chat(), Some(&profile), Some(32768), "main").unwrap();
    assert_eq!(pinned["options"]["num_ctx"], 8192);
}

#[test]
fn host_inherited_output_limit_omits_num_predict_unless_the_profile_sets_one() {
    let mut profile = ModelProfile::minimal("ollama", "m");
    profile.capabilities.output_limit = OutputLimit::MaxTokens;
    profile.inherit_output_limit = true;
    let inherited = request(&ENDPOINT, &chat(), Some(&profile), None, "main").unwrap();
    assert!(inherited["options"].get("num_predict").is_none());
    assert!(inherited["options"].get("num_ctx").is_none());

    // A profile cap preserves an explicitly bounded request, even with the runtime flag set.
    profile.max_tokens = Some(256);
    let explicit = request(&ENDPOINT, &chat(), Some(&profile), None, "main").unwrap();
    assert_eq!(explicit["options"]["num_predict"], 64);

    // Unflagged callers keep their existing zero-as-unlimited semantics.
    let unflagged = ModelProfile::minimal("ollama", "m");
    let mut zero = chat();
    zero.max_tokens = 0;
    let body = request(&ENDPOINT, &zero, Some(&unflagged), None, "main").unwrap();
    assert_eq!(body["options"]["num_predict"], -1);
}

#[test]
fn ollama_sampling_and_keep_alive_reach_options_with_native_names() {
    let mut profile = ModelProfile::minimal("ollama", "m");
    profile.capabilities.output_limit = OutputLimit::MaxTokens;
    profile.keep_alive = Some("30m".into());
    profile.local_sampling = Some(crate::llm::local_sampling::LocalSampling {
        top_k: Some(20),
        min_p: Some(0.05),
        repetition_penalty: Some(1.05),
        repetition_context_size: Some(128),
        ..Default::default()
    });
    profile.validate().unwrap();
    let body = request(&ENDPOINT, &chat(), Some(&profile), None, "main").unwrap();
    assert_eq!(body["keep_alive"], "30m");
    let options = &body["options"];
    assert_eq!(options["top_k"], 20);
    assert_eq!(options["min_p"], 0.05);
    assert_eq!(options["repeat_penalty"], 1.05);
    assert_eq!(options["repeat_last_n"], 128);
    assert!(options.get("repetition_penalty").is_none());
    assert!(
        body.get("top_k").is_none(),
        "Ollama reads sampling from options"
    );

    profile.local_sampling.as_mut().unwrap().xtc_probability = Some(0.1);
    assert!(profile.validate().is_err());
    assert!(request(&ENDPOINT, &chat(), Some(&profile), None, "main").is_err());
}

fn ndjson(lines: &[Value]) -> Vec<u8> {
    lines
        .iter()
        .map(|line| format!("{line}\n"))
        .collect::<String>()
        .into_bytes()
}

/// One native `/api/chat` exchange against a scripted server; returns the reply and the
/// visible text pieces delivered to the caller.
fn native_exchange(
    url: &str,
    context_window: Option<u32>,
    pieces: &mut Vec<String>,
) -> Result<Reply> {
    let mut on_text_fn = |piece: &str| {
        pieces.push(piece.to_owned());
        true
    };
    let mut on_text: Option<&mut dyn FnMut(&str) -> bool> = Some(&mut on_text_fn);
    exchange(
        Endpoint {
            url,
            auth: None,
            model: "m",
            headers: &[],
        },
        &chat(),
        10,
        &mut on_text,
        Arc::new(AtomicBool::new(false)),
        None,
        context_window,
        &mut |_| true,
    )
}

#[test]
fn native_ndjson_stream_delivers_text_thinking_and_object_arguments_with_counts() {
    let server = crate::llm::fake::serve(vec![crate::llm::fake::Script::Http {
        status: 200,
        content_type: "application/x-ndjson",
        body: ndjson(&[
            json!({"model": "m", "message": {"role": "assistant", "thinking": "plan"}, "done": false}),
            json!({"model": "m", "message": {"role": "assistant", "content": "Hel"}, "done": false}),
            json!({"model": "m", "message": {"role": "assistant", "content": "lo"}, "done": false}),
            json!({"model": "m", "message": {"role": "assistant", "tool_calls": [
                {"function": {"name": "read_file", "arguments": {"path": "a.txt"}}}
            ]}, "done": false}),
            json!({"model": "m", "message": {"role": "assistant", "content": ""}, "done": true,
                "done_reason": "stop", "prompt_eval_count": 12, "eval_count": 7,
                "eval_duration": 1_000_000_000u64}),
        ]),
    }]);
    let mut pieces = Vec::new();
    let reply = native_exchange(&server.url, Some(32768), &mut pieces).unwrap();
    assert_eq!(pieces, ["Hel", "lo"]);
    assert_eq!(reply.text, "Hello");
    assert_eq!(reply.reasoning, "plan");
    assert_eq!(reply.tool_calls.len(), 1);
    assert_eq!(reply.tool_calls[0].name, "read_file");
    assert_eq!(reply.tool_calls[0].arguments, json!({"path": "a.txt"}));
    assert!(!reply.tool_calls[0].malformed_arguments);
    assert_eq!(reply.finish_reason, "tool_calls");
    assert_eq!(
        (reply.prompt_tokens, reply.completion_tokens),
        (Some(12), Some(7))
    );
    let sent = crate::llm::fake::body(&server.requests().remove(0));
    assert_eq!(sent["stream"], true);
    assert_eq!(sent["options"]["num_ctx"], 32768);
}

#[test]
fn only_sealed_argument_objects_in_nonterminal_frames_emit_completion() {
    let mut accumulator = Accumulator::default();
    let patience = Patience::for_stream(10, true);
    let mut completed = Vec::new();
    for (name, arguments, done) in [
        ("string", json!(r#"{"path":"x"}"#), false),
        ("object", json!({"path": "a.txt"}), false),
        ("terminal", json!({"path": "b.txt"}), true),
    ] {
        let event = json!({"message":{"tool_calls":[{
            "function":{"name":name,"arguments":arguments}
        }]},"done":done,"done_reason":if done {"length"} else {""}});
        accumulator
            .feed(
                event.to_string().as_bytes(),
                &patience,
                &mut None,
                &mut |event| {
                    if let StreamEvent::ToolCallComplete {
                        index,
                        id,
                        name,
                        arguments,
                    } = event
                    {
                        completed.push((*index, id.clone(), name.clone(), arguments.clone()));
                    }
                    true
                },
            )
            .unwrap();
        if name == "object" {
            assert_eq!(
                completed,
                [(
                    1,
                    accumulator.calls[&1].id.clone(),
                    name.into(),
                    arguments.to_string()
                )]
            );
        }
    }
    assert_eq!(completed.len(), 1);
    assert!(
        accumulator.calls.is_empty(),
        "truncated calls cannot settle"
    );
}

#[test]
fn local_hints_reach_ollama_body_and_explicit_profile_values_win() {
    use crate::llm::local_hints::{LocalHints, LocalServer};
    let hints = LocalHints {
        thinking: Some(false),
        keep_alive_secs: Some(1800),
        presence_penalty: Some(0.5),
        repetition_penalty: Some(1.2),
        ..Default::default()
    };
    let mut profile = ModelProfile::minimal("ollama", "m");
    profile.local_hints = hints.clone();
    profile.local_server = Some(LocalServer::Ollama);
    let body = request(&ENDPOINT, &chat(), Some(&profile), None, "main").unwrap();
    assert_eq!(body["keep_alive"], "1800s");
    assert_eq!(body["think"], false);
    assert_eq!(body["options"]["presence_penalty"], 0.5);
    assert_eq!(body["options"]["repeat_penalty"], 1.2);

    profile.keep_alive = Some("30m".into());
    let body = request(&ENDPOINT, &chat(), Some(&profile), None, "main").unwrap();
    assert_eq!(body["keep_alive"], "30m");

    // Hosted: no server means no hint fields, even with hints present.
    let mut hosted = ModelProfile::minimal("ollama", "m");
    hosted.local_hints = hints;
    let body = request(&ENDPOINT, &chat(), Some(&hosted), None, "main").unwrap();
    assert!(body.get("keep_alive").is_none() && body.get("think").is_none());
    assert!(body["options"].get("presence_penalty").is_none());
}

#[test]
fn ollama_final_chunk_durations_become_rates_and_load_time() {
    let server = crate::llm::fake::serve(vec![crate::llm::fake::Script::Http {
        status: 200,
        content_type: "application/x-ndjson",
        body: ndjson(&[
            json!({"model": "m", "message": {"role": "assistant", "content": "ok"}, "done": true,
                "done_reason": "stop", "prompt_eval_count": 100, "prompt_eval_duration": 2_000_000_000u64,
                "eval_count": 50, "eval_duration": 1_000_000_000u64, "load_duration": 500_000_000u64}),
        ]),
    }]);
    let mut pieces = Vec::new();
    let reply = native_exchange(&server.url, None, &mut pieces).unwrap();
    assert_eq!(reply.prefill_tokens_per_second, Some(50.0));
    assert_eq!(reply.decode_tokens_per_second, Some(50.0));
    assert_eq!(reply.load_secs, Some(0.5));
}

#[test]
fn native_stream_without_done_fails_and_releases_no_partial_tool_call() {
    let server = crate::llm::fake::serve(vec![crate::llm::fake::Script::Http {
        status: 200,
        content_type: "application/x-ndjson",
        body: ndjson(&[
            json!({"message": {"role": "assistant", "content": "partial"}, "done": false}),
            json!({"message": {"role": "assistant", "tool_calls": [
                {"function": {"name": "write_file", "arguments": {"path": "x"}}}
            ]}, "done": false}),
        ]),
    }]);
    let mut pieces = Vec::new();
    let error = native_exchange(&server.url, None, &mut pieces).unwrap_err();
    assert!(
        error
            .downcast_ref::<crate::llm::stream::IncompleteStream>()
            .is_some(),
        "{error:#}"
    );
}

#[test]
fn reasoning_effort_wire_reaches_ollama_think() {
    use crate::llm::profiles::{ModelCapabilities, ReasoningApi, ReasoningEffort};
    use std::collections::BTreeMap;
    let mut profile = ModelProfile {
        provider: "ollama".into(),
        model: "m".into(),
        reasoning_effort: Some(ReasoningEffort::High),
        capabilities: ModelCapabilities {
            reasoning: ReasoningApi::OllamaThink,
            reasoning_efforts: vec![ReasoningEffort::None, ReasoningEffort::High],
            reasoning_effort_wire: BTreeMap::from([(ReasoningEffort::High, "medium".to_string())]),
            ..Default::default()
        },
        ..Default::default()
    };
    let body = request(&ENDPOINT, &chat(), Some(&profile), None, "main").unwrap();
    assert_eq!(body["think"], "medium");
    profile.capabilities.reasoning_effort_wire.clear();
    let body = request(&ENDPOINT, &chat(), Some(&profile), None, "main").unwrap();
    assert_eq!(body["think"], "high");
    profile.reasoning_effort = Some(ReasoningEffort::None);
    let body = request(&ENDPOINT, &chat(), Some(&profile), None, "main").unwrap();
    assert_eq!(body["think"], false);
}

#[test]
fn base_url_suffixes_resolve_one_server_root_for_chat_and_discovery() {
    for (base, root) in [
        ("http://127.0.0.1:11434", "http://127.0.0.1:11434"),
        ("http://127.0.0.1:11434/", "http://127.0.0.1:11434"),
        ("http://127.0.0.1:11434/v1", "http://127.0.0.1:11434"),
        ("http://127.0.0.1:11434/v1/", "http://127.0.0.1:11434"),
        ("http://127.0.0.1:11434/api", "http://127.0.0.1:11434"),
        ("http://127.0.0.1:11434/api/chat", "http://127.0.0.1:11434"),
        (
            "https://proxy.example/ollama/v1",
            "https://proxy.example/ollama",
        ),
    ] {
        assert_eq!(server_root(base), root, "{base}");
        assert_eq!(
            request_url(base).unwrap(),
            format!("{root}/api/chat"),
            "{base}"
        );
    }
}

#[test]
fn ollama_cloud_clamps_num_predict_and_drops_replayed_thinking() {
    let mut req = chat();
    req.max_tokens = 500_000;
    req.messages = vec![
        json!({"role": "user", "content": "hi"}),
        json!({"role": "assistant", "content": "ok", "dial_provider_content": [{
            "type": "dial_ollama_message", "model": "m", "scope": "main",
            "message": {"role": "assistant", "content": "ok", "thinking": "plan"}
        }]}),
        json!({"role": "user", "content": "again"}),
    ];
    for (url, num_predict, thinking) in [
        ("https://ollama.com", json!(393_216), None),
        ("https://API.Ollama.com/v1", json!(393_216), None),
        ("http://localhost", json!(500_000), Some("plan")),
        ("https://notollama.com", json!(500_000), Some("plan")),
    ] {
        let endpoint = Endpoint { url, ..ENDPOINT };
        let body = request(&endpoint, &req, None, None, "main").unwrap();
        assert_eq!(body["options"]["num_predict"], num_predict, "{url}");
        assert_eq!(body["messages"][1]["thinking"].as_str(), thinking, "{url}");
        assert_eq!(body["messages"][1]["content"], "ok", "{url}");
    }
    // Below the cap and unlimited requests are unchanged on the cloud.
    let cloud = Endpoint {
        url: "https://ollama.com",
        ..ENDPOINT
    };
    for (max_tokens, sent) in [(64, json!(64)), (200_000, json!(200_000)), (0, json!(-1))] {
        req.max_tokens = max_tokens;
        let body = request(&cloud, &req, None, None, "main").unwrap();
        assert_eq!(body["options"]["num_predict"], sent);
    }
}

#[test]
fn minimal_and_xhigh_efforts_fold_to_ollama_think_levels() {
    use crate::llm::profiles::{ModelCapabilities, ReasoningApi, ReasoningEffort};
    for (effort, think) in [
        (ReasoningEffort::Minimal, "low"),
        (ReasoningEffort::Low, "low"),
        (ReasoningEffort::Medium, "medium"),
        (ReasoningEffort::High, "high"),
        (ReasoningEffort::Xhigh, "high"),
        (ReasoningEffort::Max, "max"),
    ] {
        let profile = ModelProfile {
            provider: "ollama".into(),
            model: "m".into(),
            reasoning_effort: Some(effort),
            capabilities: ModelCapabilities {
                reasoning: ReasoningApi::OllamaThink,
                reasoning_efforts: vec![effort],
                ..Default::default()
            },
            ..Default::default()
        };
        profile.validate().unwrap();
        let body = request(&ENDPOINT, &chat(), Some(&profile), None, "main").unwrap();
        assert_eq!(body["think"], think, "{effort:?}");
    }
    let ultra = ModelProfile {
        provider: "ollama".into(),
        model: "m".into(),
        reasoning_effort: Some(ReasoningEffort::Ultra),
        capabilities: ModelCapabilities {
            reasoning: ReasoningApi::OllamaThink,
            reasoning_efforts: vec![ReasoningEffort::Ultra],
            ..Default::default()
        },
        ..Default::default()
    };
    assert!(ultra.validate().is_err());
}

fn feed_one(event: Value) -> Result<(Accumulator, bool)> {
    let mut accumulator = Accumulator::default();
    let patience = Patience::for_stream(10, true);
    let done = accumulator.feed(
        event.to_string().as_bytes(),
        &patience,
        &mut None,
        &mut |_| true,
    )?;
    Ok((accumulator, done))
}

#[test]
fn mid_stream_errors_keep_a_bounded_message_and_are_classified() {
    use crate::llm::errors::{ErrorClass, classify};
    let long = format!("{} context length exceeded", "x".repeat(2_000));
    for (error, class, shown) in [
        (
            json!("rate limit exceeded, retry later"),
            ErrorClass::RateLimited { retry_after: None },
            "rate limit exceeded",
        ),
        (
            json!({"message": "prompt is too long for the context window (n_ctx)"}),
            ErrorClass::ContextOverflow,
            "prompt is too long",
        ),
        (json!("model crashed"), ErrorClass::Fatal, "model crashed"),
        (json!(long), ErrorClass::ContextOverflow, "xxxx"),
    ] {
        let error = feed_one(json!({"error": error, "done": false}))
            .err()
            .expect("stream error");
        assert_eq!(classify(&error), class, "{error:#}");
        let text = format!("{error:#}");
        assert!(text.contains(shown), "{text}");
        assert!(text.len() < 700, "excerpt is bounded: {}", text.len());
    }
}

#[test]
fn length_with_no_output_is_a_context_overflow_but_partial_output_is_length() {
    let done = |message: Value| {
        json!({"message": message, "done": true, "done_reason": "length",
            "prompt_eval_count": 4096, "eval_count": 0})
    };
    let error = feed_one(done(json!({"role": "assistant", "content": "  "})))
        .err()
        .expect("empty length is an error");
    assert!(crate::llm::errors::is_context_overflow(&error), "{error:#}");
    assert!(format!("{error:#}").contains("num_ctx"));
    for message in [
        json!({"role": "assistant", "content": "partial"}),
        json!({"role": "assistant", "thinking": "plan"}),
    ] {
        let (accumulator, finished) = feed_one(done(message)).unwrap();
        assert!(finished);
        assert_eq!(accumulator.reply.finish_reason, "length");
    }
}

#[test]
fn a_request_without_a_user_turn_demotes_the_last_non_prefix_system_turn() {
    let mut req = chat();
    req.messages = vec![
        json!({"role": "system", "content": "prompt"}),
        json!({"role": "assistant", "content": "done"}),
        json!({"role": "developer", "content": "first"}),
        json!({"role": "developer", "content": "continue"}),
    ];
    let body = request(&ENDPOINT, &req, None, None, "main").unwrap();
    let roles: Vec<_> = body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|message| message["role"].as_str().unwrap())
        .collect();
    assert_eq!(roles, ["system", "assistant", "system", "user"]);
    // With a user turn present, system turns are untouched.
    req.messages
        .insert(1, json!({"role": "user", "content": "hi"}));
    let body = request(&ENDPOINT, &req, None, None, "main").unwrap();
    assert_eq!(body["messages"][4]["role"], "system");
}
