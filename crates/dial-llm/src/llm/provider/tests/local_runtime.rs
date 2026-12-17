use super::*;

#[test]
fn steering_bypass_announces_changes_and_retains_status() {
    let mut backend = super::Backend::new(
        super::ProviderKind::Local {
            model_dir: "test".into(),
        },
        "python".into(),
        10,
    );
    let missing = "missing coding vector";
    let invalid = "invalid evaluation";
    // A successful use resets announcement suppression, even for the same reason.
    for (reason, after_use, announce) in [
        (missing, false, true),
        (missing, false, false),
        (invalid, false, true),
        (invalid, true, true),
        (invalid, false, false),
    ] {
        if after_use {
            backend.steering_runtime = serde_json::json!({"state":"used","uses":1});
        }
        let notice = super::Backend::steering_bypass(&mut backend.steering_runtime, reason.into());
        assert_eq!(
            notice.is_some(),
            announce,
            "{reason}, after_use={after_use}"
        );
        assert_eq!(backend.steering_runtime()["reason"], reason);
    }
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
