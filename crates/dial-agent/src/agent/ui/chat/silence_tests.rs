use super::*;

#[test]
fn local_waiting_warns_once_without_cancelling_and_accepts_the_reply() {
    #[derive(Default)]
    struct RecordingUi {
        notices: Vec<String>,
        phases: Vec<RequestPhase>,
    }
    impl Ui for RecordingUi {
        fn notice(&mut self, message: &str) {
            self.notices.push(message.into());
        }
        fn request_phase(&mut self, phase: RequestPhase) {
            self.phases.push(phase);
        }
    }
    let (send, receive) = mpsc::channel();
    let server = llm::fake::serve(vec![llm::fake::Script::SseControlled(receive)]);
    let mut backend = Backend::new(
        ProviderKind::Endpoint {
            base_url: format!("{}/v1", server.url),
            model: "test".into(),
            api_key: None,
        },
        PathBuf::new(),
        5,
    );
    let request = Chat {
        messages: vec![json!({"role":"user","content":"hello"})],
        tools: vec![],
        temperature: 0.0,
        max_tokens: 64,
        seed: None,
    };
    let mut recording = RecordingUi::default();
    // Drive the logical clock independently of wall time; the server does not send a frame
    // until we have checked both the threshold and a later tick with no second notice.
    let ticks = std::cell::Cell::new(0);
    let interrupt = Arc::new(AtomicBool::new(false));
    let mut send = Some(send);
    TEST_STALL_ELAPSED.set(Some(Duration::from_secs(119)));
    let reply = chat_with_ui(
        &mut backend,
        None,
        &request,
        ChatOptions {
            timeout: 2,
            render_text: true,
            context_tokens: None,
            recovery: None,
        },
        Arc::clone(&interrupt),
        &mut recording,
        &mut |_| {
            ticks.set(ticks.get() + 1);
            match ticks.get() {
                2 => TEST_STALL_ELAPSED.set(Some(Duration::from_secs(120))),
                4 => {
                    let sender = send.take().unwrap();
                    sender.send(concat!(
                        "data: {\"choices\":[{\"delta\":{\"role\":\"assistant\"}}]}\n\n",
                        "data: {\"choices\":[{\"delta\":{\"content\":\"hello\"}}]}\n\n",
                        "data: {\"prompt_progress\":{\"processed\":99,\"total\":100}}\n\n",
                        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
                        "data: [DONE]\n\n",
                    ).into()).unwrap();
                }
                20 => interrupt.store(true, Ordering::SeqCst),
                _ => {}
            }
        },
    );
    TEST_STALL_ELAPSED.set(None);
    assert_eq!(reply.unwrap().text, "hello");
    assert_eq!(recording.notices.len(), 1);
    assert!(recording.notices[0].contains("120 seconds"));
    assert!(recording.notices[0].contains("cancel or keep waiting"));
    assert_eq!(recording.phases.first(), Some(&RequestPhase::Waiting));
    assert_eq!(
        recording.phases,
        [
            RequestPhase::Waiting,
            RequestPhase::Processing,
            RequestPhase::Generating
        ]
    );
}

#[test]
fn hidden_tool_text_keeps_live_generation_counts() {
    #[derive(Default)]
    struct RecordingUi {
        counts: Vec<u64>,
        text: String,
    }
    impl Ui for RecordingUi {
        fn model_progress(&mut self, value: &llm::ModelProgress) {
            if let Some(tokens) = value.output_tokens {
                self.counts.push(tokens);
            }
        }
        fn text_delta(&mut self, text: &str) {
            self.text.push_str(text);
        }
    }
    let chunks = [
        "Checking ",
        "<tool",
        "_call>{\"name\":\"read\",",
        "\"arguments\":{\"path\":\"notes.txt\"}}",
        "</tool_call>",
    ];
    let mut pieces: Vec<String> = chunks
        .iter()
        .map(|text| {
            format!(
                "data: {}\n\n",
                json!({"choices":[{"delta":{"content":text}}]})
            )
        })
        .collect();
    pieces.push(
        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n"
            .into(),
    );
    // The full stream exceeds the watchdog limit, but each hidden delta is real progress.
    let server = llm::fake::serve(vec![llm::fake::Script::SseSlow {
        pieces,
        pause: Duration::from_millis(300),
    }]);
    let mut backend = Backend::new(
        ProviderKind::Endpoint {
            base_url: format!("{}/v1", server.url),
            model: "test".into(),
            api_key: None,
        },
        PathBuf::new(),
        5,
    );
    let request = Chat {
        messages: vec![json!({"role":"user","content":"read notes"})],
        tools: vec![
            json!({"type":"function","function":{"name":"read","parameters":{"type":"object"}}}),
        ],
        temperature: 0.0,
        max_tokens: 128,
        seed: None,
    };
    let mut ui = RecordingUi::default();
    let recovery = crate::config::types::RequestRecoveryConfig {
        silence_secs: 1,
        retry_once: false,
    };
    let reply = chat_with_ui(
        &mut backend,
        None,
        &request,
        ChatOptions {
            timeout: 5,
            render_text: true,
            context_tokens: None,
            recovery: Some(&recovery),
        },
        Arc::new(AtomicBool::new(false)),
        &mut ui,
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(ui.text, "Checking ", "raw tool syntax stays hidden");
    assert_eq!(reply.tool_calls[0].arguments, json!({"path":"notes.txt"}));
    let mut bytes = chunks[0].len();
    // The split opener is held briefly; after recognition every hidden chunk must advance.
    for chunk in &chunks[1..] {
        bytes += chunk.len();
        if bytes > chunks[0].len() + chunks[1].len() {
            assert!(
                ui.counts.contains(&(bytes as u64).div_ceil(4)),
                "generation froze while tool text streamed: {:?}",
                ui.counts
            );
        }
    }
    assert_eq!(server.requests().len(), 1);
}

#[test]
fn provider_backoff_is_not_a_silent_stall() {
    let idle = Duration::from_secs(150);
    // Genuine remote silence past the limit is still bounded.
    assert!(silence_exceeded(120, false, false, false, idle));
    // A retry delay longer than the limit is an explicit wait, not silence.
    assert!(!silence_exceeded(120, false, false, true, idle));
    // Local prefill stays unarmed until generation is observed.
    assert!(!silence_exceeded(120, true, false, false, idle));
    assert!(silence_exceeded(120, true, true, false, idle));
    // Disabled limit, and idle time below the limit.
    assert!(!silence_exceeded(0, false, true, false, idle));
    assert!(!silence_exceeded(
        120,
        false,
        true,
        false,
        Duration::from_secs(119)
    ));
}

#[test]
fn remote_silence_is_owned_by_transport_retries() {
    // Remote streams already have a semantic-progress deadline and bounded retries.
    // A second cancellation clock must not preempt that recovery at the same deadline.
    for (configured, local, effective) in [
        (30, false, 0),
        (600, false, 0),
        // Local routes keep the configured generation-silence limit.
        (30, true, 30),
        // Disabled stays disabled.
        (0, false, 0),
        (0, true, 0),
    ] {
        assert_eq!(
            silence_limit_secs(configured, local),
            effective,
            "configured={configured} local={local}"
        );
    }
}

#[test]
fn live_retry_control_reaches_the_ui_through_state_ui_and_is_unbound_on_finish() {
    struct RetryUi {
        control: Option<llm::provider::RetryControl>,
        requests: usize,
        cancel: bool,
        interrupt: Arc<AtomicBool>,
    }
    impl Ui for RetryUi {
        fn provider_retry_control(&mut self, control: Option<llm::provider::RetryControl>) {
            self.control = control;
        }
        fn request_phase(&mut self, phase: RequestPhase) {
            if phase == RequestPhase::Backoff {
                let control = self
                    .control
                    .as_ref()
                    .expect("active request must bind its control");
                self.requests += 1;
                if self.cancel {
                    // Cancellation travels from the UI to the worker on its heartbeat. Do not
                    // race it with a separate command that releases the wait first.
                    self.interrupt.store(true, Ordering::SeqCst);
                } else {
                    assert!(control.request_now());
                    assert!(!control.request_now());
                }
            }
        }
    }
    for cancel in [false, true] {
        let answer = json!({"choices":[{"delta":{"content":"recovered"},"finish_reason":"stop"}]});
        let mut scripts = vec![llm::fake::json(503, &json!({"error":"busy"}))];
        if !cancel {
            scripts.push(llm::fake::Script::Sse(format!(
                "data: {answer}\n\ndata: [DONE]\n\n"
            )));
        }
        let server = llm::fake::serve(scripts);
        let mut backend = Backend::new(
            ProviderKind::Endpoint {
                base_url: server.url.clone(),
                model: "test".into(),
                api_key: None,
            },
            PathBuf::new(),
            5,
        );
        // The UI acts during the wait, so it must outlast the heartbeat; test builds default short.
        backend.retry_backoff = Duration::from_secs(300);
        let request = Chat {
            messages: vec![json!({"role":"user","content":"finish the task"})],
            tools: vec![],
            temperature: 0.0,
            max_tokens: 64,
            seed: None,
        };
        let interrupt = Arc::new(AtomicBool::new(false));
        let mut ui = RetryUi {
            control: None,
            requests: 0,
            cancel,
            interrupt: interrupt.clone(),
        };
        let mut wrapped = crate::agent::ui::state_ui::StateUi::new(
            &mut ui,
            crate::runtime::Tree::default(),
            None,
        );
        let result = chat_with_ui(
            &mut backend,
            None,
            &request,
            ChatOptions {
                timeout: 5,
                render_text: true,
                context_tokens: None,
                recovery: None,
            },
            interrupt,
            &mut wrapped,
            &mut |_| {},
        );
        if cancel {
            assert!(
                result
                    .unwrap_err()
                    .downcast_ref::<llm::Interrupted>()
                    .is_some()
            );
        } else {
            assert_eq!(result.unwrap().text, "recovered");
        }
        assert_eq!(ui.requests, 1);
        assert!(
            ui.control.is_none(),
            "finished request must unbind its control"
        );
        assert!(!backend.retry_control().request_now());
        assert_eq!(server.requests().len(), if cancel { 1 } else { 2 });
    }
}

#[test]
fn telemetry_requires_advancing_phase_or_token_counts() {
    let mut watch = TelemetryProgress::default();
    let mut value = llm::ModelProgress::new(llm::InferencePhase::Generating);
    value.output_tokens = Some(3);
    assert!(watch.observe(&value));
    assert!(!watch.observe(&value));
    value.tokens_per_second = Some(0.5);
    value.eta_secs = Some(12.0);
    assert!(!watch.observe(&value));
    value.output_tokens = None;
    assert!(!watch.observe(&value));
    value.output_tokens = Some(2);
    assert!(!watch.observe(&value));
    value.output_tokens = Some(4);
    assert!(watch.observe(&value));
    value.phase = llm::InferencePhase::Processing;
    assert!(!watch.observe(&value));
    value.phase = llm::InferencePhase::Generating;
    assert!(!watch.observe(&value));
    // A new attempt owns fresh marks, so its first report is progress again.
    assert!(TelemetryProgress::default().observe(&value));
}

fn retry_preserves_request_controls(automatic: bool) {
    struct RecoveryUi {
        prompts: usize,
    }
    impl Ui for RecoveryUi {
        fn interactive_input(&self) -> bool {
            true
        }
        fn ask_user(&mut self, _: &str, _: &str, options: &[String]) -> Option<String> {
            self.prompts += 1;
            assert_eq!(self.prompts, 1, "the selected retry should recover");
            Some(options[0].clone())
        }
    }
    let progress = json!({"dial_progress":{"phase":"generating","output_tokens":1}});
    let answer = json!({"choices":[{"delta":{"content":"recovered"},"finish_reason":"stop"}]});
    let server = llm::fake::serve(vec![
        llm::fake::Script::StallAfter {
            first: format!("data: {progress}\n\n"),
            silence: Duration::from_millis(1500),
        },
        llm::fake::Script::Sse(format!("data: {answer}\n\ndata: [DONE]\n\n")),
        llm::fake::Script::Sse(format!("data: {answer}\n\ndata: [DONE]\n\n")),
    ]);
    let baseline = llm::profiles::ModelProfile {
        provider: "endpoint".into(),
        model: "test".into(),
        capabilities: llm::profiles::ModelCapabilities {
            temperature: true,
            top_p: true,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut adaptive = baseline.clone();
    adaptive.temperature = Some(0.17);
    adaptive.top_p = Some(0.83);
    let mut backend = Backend::new(
        ProviderKind::Endpoint {
            base_url: format!("{}/v1", server.url),
            model: "test".into(),
            api_key: None,
        },
        PathBuf::new(),
        5,
    )
    .with_profile(baseline);
    backend.next_request_profile(Some(adaptive));
    let request = Chat {
        messages: vec![json!({"role":"user","content":"finish the existing task"})],
        tools: vec![],
        temperature: 0.5,
        max_tokens: 64,
        seed: None,
    };
    let recovery = crate::config::types::RequestRecoveryConfig {
        silence_secs: 1,
        retry_once: automatic,
    };
    let options = ChatOptions {
        timeout: 5,
        render_text: true,
        context_tokens: None,
        recovery: Some(&recovery),
    };
    let mut ui = RecoveryUi { prompts: 0 };
    let reply = chat_with_ui(
        &mut backend,
        None,
        &request,
        options,
        Arc::new(AtomicBool::new(false)),
        &mut ui,
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(reply.text, "recovered");
    assert_eq!(ui.prompts, usize::from(!automatic));
    // A later independent request must still use baseline controls, not the retry's override.
    backend
        .chat(None, &request, 5, Some(&mut |_| true))
        .unwrap();
    let sent = server.requests();
    assert_eq!(sent.len(), 3);
    let first = llm::fake::body(&sent[0]);
    let retried = llm::fake::body(&sent[1]);
    assert_eq!(
        retried, first,
        "retry must retain the logical request's wire controls"
    );
    let next = llm::fake::body(&sent[2]);
    assert_eq!(next["temperature"], request.temperature);
    assert!(next.get("top_p").is_none());
}

#[test]
fn automatic_retry_preserves_request_controls() {
    retry_preserves_request_controls(true);
}

#[test]
fn popup_retry_preserves_request_controls() {
    retry_preserves_request_controls(false);
}

fn read_http_request(stream: &mut std::net::TcpStream) -> Vec<u8> {
    use std::io::{BufRead, Read};
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut reader = std::io::BufReader::new(stream);
    let mut headers = String::new();
    loop {
        let mut line = String::new();
        assert!(reader.read_line(&mut line).unwrap() > 0);
        headers.push_str(&line);
        if line == "\r\n" {
            break;
        }
    }
    let length = llm::fake::header(headers.as_bytes(), "content-length")
        .map(|value| value.parse::<usize>().unwrap())
        .unwrap_or(0);
    let mut request = headers.into_bytes();
    let offset = request.len();
    request.resize(offset + length, 0);
    reader.read_exact(&mut request[offset..]).unwrap();
    request
}

fn codex_upgrade_timeout_recovery(cancel: bool) {
    use std::io::{Read, Write};
    struct Retry;
    impl Ui for Retry {
        fn interactive_input(&self) -> bool {
            true
        }
        fn ask_user(&mut self, _: &str, _: &str, _: &[String]) -> Option<String> {
            panic!("remote setup timeout must recover through the transport, not a watchdog popup");
        }
    }
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let finished = Arc::new(AtomicBool::new(false));
    let server_finished = Arc::clone(&finished);
    let server = std::thread::spawn(move || {
        let (mut first, _) = listener.accept().unwrap();
        let original = read_http_request(&mut first);
        started_tx.send(()).unwrap();
        // A silent upgrade, not a rejected upgrade: only a timeout can recover it, and recovering
        // it closes this connection. The close is awaited apart from the retry, with a bound well
        // past the setup budget: a loaded parallel suite can delay it for seconds.
        let closed = std::thread::spawn(move || {
            first
                .set_read_timeout(Some(Duration::from_secs(60)))
                .unwrap();
            let mut byte = [0];
            first.read(&mut byte).map(|count| count == 0)
        });
        if cancel {
            assert!(
                closed.join().unwrap().unwrap(),
                "stalled upgrade was not closed"
            );
            return (original, Vec::new());
        }
        // Transport setup expiry selects HTTP without the UI watchdog cancelling its fallback.
        // Keep serving follow-ups until the request settles, and assert none repeat the upgrade.
        let body = format!(
            "data: {}\n\n",
            json!({"type":"response.completed","response":{
                "status":"completed","output":[{"type":"message","id":"recovered",
                "role":"assistant","content":[{"type":"output_text","text":"recovered"}]}]
            }})
        );
        let mut retries = Vec::new();
        loop {
            let (mut next, _) = listener.accept().unwrap();
            if server_finished.load(Ordering::SeqCst) {
                break;
            }
            retries.push(read_http_request(&mut next));
            // A follow-up the watchdog already cancelled may have closed its end.
            let _ = write!(
                next,
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
        assert!(
            closed.join().unwrap().unwrap(),
            "stalled upgrade was not closed"
        );
        (original, retries)
    });
    let dir = tempfile::tempdir().unwrap();
    llm::chatgpt::test_account(dir.path(), false);
    let mut backend = Backend::new(
        ProviderKind::ChatGpt {
            user_dir: dir.path().into(),
            model: "test".into(),
        },
        PathBuf::new(),
        5,
    )
    .with_account("oaiapp_test".into())
    .with_codex_websocket(true);
    backend.chatgpt_url = Some(format!("http://{address}/responses"));
    backend.retry_backoff = Duration::ZERO;
    let request = Chat {
        messages: vec![json!({"role":"user","content":"resume this task"})],
        tools: vec![],
        temperature: 0.0,
        max_tokens: 64,
        seed: None,
    };
    let recovery = crate::config::types::RequestRecoveryConfig {
        silence_secs: 1,
        retry_once: false,
    };
    let interrupt = Arc::new(AtomicBool::new(false));
    let reply = chat_with_ui(
        &mut backend,
        None,
        &request,
        ChatOptions {
            timeout: 5,
            render_text: true,
            context_tokens: None,
            recovery: Some(&recovery),
        },
        interrupt.clone(),
        &mut Retry,
        &mut |_| {
            if cancel && started_rx.try_recv().is_ok() {
                interrupt.store(true, Ordering::SeqCst);
            }
        },
    );
    finished.store(true, Ordering::SeqCst);
    // Wake the follow-up loop; after a cancelled turn the listener may already be gone.
    let _ = std::net::TcpStream::connect(address);
    let (original, retries) = server.join().unwrap();
    assert!(llm::fake::request_line(&original).starts_with("GET "));
    if cancel {
        assert!(
            reply
                .unwrap_err()
                .downcast_ref::<llm::Interrupted>()
                .is_some()
        );
        assert!(retries.is_empty(), "user cancellation must not retry");
        assert!(
            backend.live_steering_key().is_some(),
            "user cancellation must not disable WebSocket"
        );
        return;
    }
    assert!(!retries.is_empty(), "the stalled upgrade was never retried");
    for retried in &retries {
        assert!(
            llm::fake::request_line(retried).starts_with("POST "),
            "a watchdog retry must not repeat the stalled WebSocket upgrade"
        );
        assert_eq!(
            llm::fake::body(retried)["input"],
            json!([{"role":"user","content":"resume this task"}])
        );
    }
    assert_eq!(reply.unwrap().text, "recovered");
}

#[test]
fn remote_upgrade_timeout_uses_http_without_watchdog_intervention() {
    codex_upgrade_timeout_recovery(false);
}

#[test]
fn user_cancellation_does_not_retry_or_disable_codex_websocket() {
    codex_upgrade_timeout_recovery(true);
}

#[test]
fn anthropic_buffered_thinking_reports_generation_and_stops_before_output() {
    struct StopOnGeneration(Arc<AtomicBool>);
    impl Ui for StopOnGeneration {
        fn model_progress(&mut self, progress: &llm::ModelProgress) {
            if progress.phase == llm::InferencePhase::Generating {
                self.0.store(true, Ordering::SeqCst);
            }
        }
    }
    let server = llm::fake::serve(vec![llm::fake::Script::StallAfter {
        first: concat!(
            "data: {\"type\":\"message_start\",\"message\":{}}\n\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,",
            "\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\"}}\n\n",
            "data: {\"type\":\"ping\"}\n\n"
        )
        .into(),
        silence: Duration::from_secs(3),
    }]);
    let mut backend = Backend::new(
        ProviderKind::AnthropicEndpoint {
            base_url: server.url.clone(),
            model: "claude-opus-5-5".into(),
            api_key: None,
        },
        PathBuf::new(),
        10,
    );
    let interrupt = Arc::new(AtomicBool::new(false));
    let started = Instant::now();
    let error = chat_with_ui(
        &mut backend,
        None,
        &Chat {
            messages: vec![json!({"role":"user","content":"hello"})],
            tools: vec![],
            temperature: 0.0,
            max_tokens: 64,
            seed: None,
        },
        ChatOptions {
            timeout: 10,
            render_text: true,
            context_tokens: None,
            recovery: None,
        },
        interrupt.clone(),
        &mut StopOnGeneration(interrupt),
        &mut |_| {},
    )
    .unwrap_err();
    assert!(error.is::<llm::Interrupted>(), "{error:#}");
    assert!(started.elapsed() < Duration::from_secs(2));
    assert_eq!(server.requests().len(), 1);
}

#[test]
fn anthropic_signed_thinking_activity_prevents_false_silence_retries() {
    struct QuietUi;
    impl Ui for QuietUi {}
    // Signatures are the only events for longer than the silence limit, so the request survives only
    // if they count as activity. Every designed gap stays far below the limit so a loaded runner's
    // sleep overshoot cannot fake a stall.
    let signatures = (1..=12).map(|part| {
        json!({"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":format!("signed-part-{part}")}})
    });
    let events = [
        json!({"type":"message_start","message":{"usage":{"input_tokens":4,"output_tokens":1}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"planning","signature":""}}),
    ]
    .into_iter()
    .chain(signatures)
    .chain([
        json!({"type":"content_block_stop","index":0}),
        json!({"type":"content_block_start","index":1,"content_block":{"type":"text","text":"done"}}),
        json!({"type":"content_block_stop","index":1}),
        json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":8}}),
        json!({"type":"message_stop"}),
    ]);
    let server = llm::fake::serve(vec![llm::fake::Script::SseSlow {
        pieces: events.map(|event| format!("data: {event}\n\n")).collect(),
        pause: Duration::from_millis(200),
    }]);
    let mut backend = Backend::new(
        ProviderKind::AnthropicEndpoint {
            base_url: server.url.clone(),
            model: "claude-opus-5-5".into(),
            api_key: None,
        },
        PathBuf::new(),
        10,
    );
    let request = Chat {
        messages: vec![json!({"role":"user","content":"finish this task"})],
        tools: vec![],
        temperature: 0.0,
        max_tokens: 64,
        seed: None,
    };
    let recovery = crate::config::types::RequestRecoveryConfig {
        silence_secs: 2,
        retry_once: false,
    };
    let reply = chat_with_ui(
        &mut backend,
        None,
        &request,
        ChatOptions {
            timeout: 10,
            render_text: false,
            context_tokens: None,
            recovery: Some(&recovery),
        },
        Arc::new(AtomicBool::new(false)),
        &mut QuietUi,
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(reply.text, "done");
    assert_eq!(
        server.requests().len(),
        1,
        "active inference must not be replayed"
    );
}

/// Streams `opening`, stays silent past the 1 s limit, then delivers a complete `write` call.
fn silence_before_a_tool_call(opening: &[Value], tools: Vec<Value>) -> (Result<llm::Reply>, usize) {
    struct QuietUi;
    impl Ui for QuietUi {}
    let call = json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","type":"function",
        "function":{"name":"write","arguments":"{\"path\":\"game.py\",\"content\":\"print(1)\"}"}}]}}]});
    let server = llm::fake::serve(vec![llm::fake::Script::SseSlow {
        pieces: vec![
            opening
                .iter()
                .map(|event| format!("data: {event}\n\n"))
                .collect(),
            format!(
                "data: {call}\n\ndata: {}\n\ndata: [DONE]\n\n",
                json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]})
            ),
        ],
        pause: Duration::from_millis(1600),
    }]);
    let mut backend = Backend::new(
        ProviderKind::Endpoint {
            base_url: format!("{}/v1", server.url),
            model: "test".into(),
            api_key: None,
        },
        PathBuf::new(),
        10,
    );
    let request = Chat {
        messages: vec![json!({"role":"user","content":"write the game"})],
        tools,
        temperature: 0.0,
        max_tokens: 128,
        seed: None,
    };
    let recovery = crate::config::types::RequestRecoveryConfig {
        silence_secs: 1,
        retry_once: false,
    };
    let reply = chat_with_ui(
        &mut backend,
        None,
        &request,
        ChatOptions {
            timeout: 10,
            render_text: false,
            context_tokens: None,
            recovery: Some(&recovery),
        },
        Arc::new(AtomicBool::new(false)),
        &mut QuietUi,
        &mut |_| {},
    );
    (reply, server.requests().len())
}

fn write_tool() -> Vec<Value> {
    vec![json!({"type":"function","function":{"name":"write","parameters":{"type":"object"}}})]
}

#[test]
fn a_buffered_tool_call_is_not_a_silent_stall() {
    let delta = |delta: Value| json!({"choices":[{"delta":delta}]});
    for (case, opening) in [
        (
            "the name arrives before the held arguments",
            delta(
                json!({"tool_calls":[{"index":0,"id":"call_1","type":"function",
                "function":{"name":"write","arguments":""}}]}),
            ),
        ),
        (
            "nothing arrives after the reasoning",
            delta(json!({"reasoning_content":"Let me write it now."})),
        ),
        (
            "nothing arrives after the preamble",
            delta(json!({"content":"Writing the game now."})),
        ),
    ] {
        let (reply, requests) = silence_before_a_tool_call(&[opening], write_tool());
        let reply = reply.unwrap_or_else(|error| panic!("{case}: {error:#}"));
        assert_eq!(reply.tool_calls.len(), 1, "{case}");
        assert_eq!(reply.tool_calls[0].name, "write", "{case}");
        assert_eq!(
            reply.tool_calls[0].arguments,
            json!({"path":"game.py","content":"print(1)"}),
            "{case}"
        );
        assert_eq!(requests, 1, "{case}: the buffered call was cancelled");
    }
}

#[test]
fn silence_that_cannot_be_a_buffered_tool_call_still_stalls() {
    let reasoning = json!({"choices":[{"delta":{"reasoning_content":"Let me think."}}]});
    let counted = json!({"dial_progress":{"phase":"generating","output_tokens":3}});
    for (case, opening, tools) in [
        ("no tools offered", vec![reasoning.clone()], vec![]),
        (
            "the server reports output tokens",
            vec![reasoning, counted],
            write_tool(),
        ),
    ] {
        let (reply, _) = silence_before_a_tool_call(&opening, tools);
        let error = reply
            .err()
            .unwrap_or_else(|| panic!("{case}: not cancelled"));
        assert!(error.is::<SilentRequest>(), "{case}: {error:#}");
    }
}

#[test]
fn buffered_tool_calls_extend_but_keep_a_bound() {
    assert_eq!(generation_silence_limit(30, false), 30);
    assert_eq!(
        generation_silence_limit(30, true),
        BUFFERED_TOOL_ARGUMENTS_PATIENCE_SECS
    );
    // A larger configured limit is never shortened, and disabled stays disabled.
    assert_eq!(generation_silence_limit(900, true), 900);
    assert_eq!(generation_silence_limit(0, true), 0);
}
