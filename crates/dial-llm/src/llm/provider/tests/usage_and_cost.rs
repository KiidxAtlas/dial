use super::*;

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
    let binding =
        llm::oauth::Binding::selected(tempfile::tempdir().unwrap().path(), "kimi-code").unwrap();
    let subscription = remote.with_oauth(Some(binding));
    assert!(!subscription.local_inference());
    assert_eq!(subscription.reply_cost(&reply), None);
    assert_eq!(
        backend(endpoint("https://api.example.com")).reply_cost(&reply),
        None
    );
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
