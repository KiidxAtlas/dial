use super::*;

// Chat completions reasoning models send their role preamble, then nothing until hidden
// reasoning ends. Test limits: 200 ms idle (timeout 1 under the seam), 1200 ms reasoning.
// The loopback fake has no first-event limit, so silence before acceptance and the gating on a
// reasoning request are covered by the `stream` and `cancel` unit tests.
const IDLE: Duration = Duration::from_millis(200);
const REASONING: Duration = Duration::from_millis(1200);

fn reasoning_profile() -> llm::profiles::ModelProfile {
    use llm::profiles::*;
    ModelProfile {
        provider: "endpoint".into(),
        model: "gpt-x".into(),
        capabilities: ModelCapabilities {
            reasoning: ReasoningApi::OpenaiEffort,
            reasoning_efforts: vec![ReasoningEffort::High],
            ..Default::default()
        },
        reasoning_effort: Some(ReasoningEffort::High),
        ..Default::default()
    }
}

fn chunk(delta: serde_json::Value, finish: Option<&str>) -> String {
    format!(
        "data: {}\n\n",
        json!({"choices":[{"index":0,"delta":delta,"finish_reason":finish}]})
    )
}

fn role() -> String {
    chunk(json!({"role":"assistant"}), None)
}

fn answer(text: &str) -> String {
    format!(
        "{}{}data: [DONE]\n\n",
        chunk(json!({"content":text}), None),
        chunk(json!({}), Some("stop"))
    )
}

fn complete() -> Script {
    Script::Sse(format!("{}{}", role(), answer("retried")))
}

#[test]
fn silent_reasoning_after_acceptance_waits_for_reasoning_patience_only() {
    Patience::with_test_idle_limit(IDLE);
    Patience::with_test_reasoning_limit(REASONING);
    // (label, profile, first piece, silence, expected text, expected requests)
    let cases = [
        // Accepted reasoning request, silent longer than idle: still the same attempt.
        (
            "reasoning outlives idle",
            Some(reasoning_profile()),
            role(),
            Duration::from_millis(600),
            "ok",
            1,
        ),
        // Answer content returns the stream to the ordinary idle limit.
        (
            "silence after answer content",
            Some(reasoning_profile()),
            format!("{}{}", role(), chunk(json!({"content":"partial"}), None)),
            Duration::from_millis(600),
            "retried",
            2,
        ),
        // The reasoning phase is bounded too.
        (
            "silence beyond reasoning patience",
            Some(reasoning_profile()),
            role(),
            Duration::from_millis(2500),
            "retried",
            2,
        ),
    ];
    for (label, profile, first, silence, text, requests) in cases {
        assert!(silence > IDLE);
        let mut scripts = vec![Script::SseSlow {
            pieces: vec![first, answer("ok")],
            pause: silence,
        }];
        if requests == 2 {
            scripts.push(complete());
        }
        let server = fake::serve(scripts);
        let mut remote = backend(endpoint(&server.url));
        if let Some(profile) = profile {
            remote = remote.with_profile(profile);
        }
        let reply = remote
            .chat_with_control(
                None,
                &request(),
                1,
                Some(&mut |_| true),
                &mut |_| {},
                Arc::new(AtomicBool::new(false)),
            )
            .unwrap_or_else(|error| panic!("{label}: {error:#}"));
        assert_eq!(reply.text, text, "{label}");
        let sent = server.requests();
        assert_eq!(sent.len(), requests, "{label}");
        assert_eq!(fake::body(&sent[0])["reasoning_effort"], "high", "{label}");
    }
}

#[test]
fn stop_during_silent_reasoning_returns_promptly() {
    // The production reasoning patience (minutes) holds the stream; only Stop ends it.
    Patience::with_test_idle_limit(IDLE);
    let server = fake::serve(vec![Script::SseSlow {
        pieces: vec![role(), answer("late")],
        pause: Duration::from_secs(3),
    }]);
    let interrupt = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&interrupt);
    let trigger = std::thread::spawn(move || {
        // Past the idle limit, so the stream is alive only through the reasoning phase.
        std::thread::sleep(Duration::from_millis(600));
        flag.store(true, std::sync::atomic::Ordering::SeqCst);
        std::time::Instant::now()
    });
    let mut remote = backend(endpoint(&server.url)).with_profile(reasoning_profile());
    let error = remote
        .chat_with_control(
            None,
            &request(),
            1,
            Some(&mut |_| true),
            &mut |_| {},
            interrupt,
        )
        .unwrap_err();
    let stopped = trigger.join().unwrap().elapsed();
    assert!(
        error.to_string().contains("interrupted"),
        "silent reasoning must not time out before Stop: {error:#}"
    );
    assert!(stopped < Duration::from_millis(500), "{stopped:?}");
    assert_eq!(server.requests().len(), 1);
}
