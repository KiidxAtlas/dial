use super::*;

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
        let requests = server.requests();
        assert_eq!(requests.len(), 2);
        assert_eq!(
            fake::body(&requests[0]),
            fake::body(&requests[1]),
            "{status}"
        );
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
fn billing_quota_without_an_error_code_does_not_retry() {
    let server = fake::serve(vec![fake::json(
        429,
        &json!({"error":{"message":"You exceeded your current quota, please check your plan and billing details."}}),
    )]);
    let mut remote = backend(endpoint(&server.url));
    let error = remote.chat(None, &request(), 5, None).unwrap_err();
    assert!(matches!(
        llm::errors::classify(&error),
        llm::errors::ErrorClass::QuotaExhausted { .. }
    ));
    assert_eq!(server.requests().len(), 1);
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

#[test]
fn a_long_reply_that_drops_is_retried_because_streaming_time_is_not_retry_time() {
    let pieces = (0..5)
        .map(|i| {
            format!(
                "data: {}\n\n",
                json!({"choices": [{"delta": {"content": format!("w{i}")}}]})
            )
        })
        .collect();
    // The first reply streams for longer than the whole retry budget, then ends unfinished.
    let server = fake::serve(vec![
        Script::SseSlow {
            pieces,
            pause: Duration::from_millis(300),
        },
        ok("recovered"),
    ]);
    let mut config = crate::config::types::Config::default();
    config.retry.max_elapsed_secs = 1;
    let mut remote = backend(endpoint(&server.url)).with_steering(&config);
    let started = Instant::now();
    let mut notices = Vec::new();
    let reply = remote
        .chat_with_control(
            None,
            &request(),
            5,
            Some(&mut |_| true),
            &mut |notice| notices.push(notice.to_owned()),
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
    assert_eq!(reply.text, "recovered");
    assert!(started.elapsed() > Duration::from_secs(1));
    assert_eq!(notices.len(), 2, "{notices:?}");
    assert!(
        notices[0].contains("discarding the partial reply"),
        "{notices:?}"
    );
    assert_eq!(server.requests().len(), 2);
}
