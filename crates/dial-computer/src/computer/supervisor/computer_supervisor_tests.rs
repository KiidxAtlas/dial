use super::*;

#[test]
fn computer_abort_signal_shares_flag() {
    let flag = Arc::new(AtomicBool::new(false));
    let signal = AbortSignal::from_flag(Arc::clone(&flag));
    assert!(!signal.is_aborted());
    flag.store(true, Ordering::SeqCst);
    assert!(signal.is_aborted());
}

#[test]
fn computer_ids_accept_strings_and_numbers() {
    assert_eq!(id_of(&json!("42")), Some(42));
    assert_eq!(id_of(&json!(7)), Some(7));
    assert_eq!(id_of(&json!("native-1")), None);
}

/// Windows refuses a command line over 32,767 UTF-16 units; the worker source alone is larger,
/// so it must reach Node as a file, never as a `-e` argument.
#[test]
fn worker_launches_from_a_file_within_the_windows_command_line_limit() {
    assert!(
        WORKER_SOURCE.len() > 32_767,
        "premise: source exceeds the limit"
    );
    let script = worker_script().unwrap();
    assert_eq!(std::fs::read_to_string(&script).unwrap(), WORKER_SOURCE);
    assert_eq!(script.extension().and_then(|e| e.to_str()), Some("mjs"));
    assert!(script.as_os_str().len() < 1024);
    let path = script.to_path_buf();
    drop(script);
    assert!(!path.exists(), "the script is removed with its owner");
}

// These workers speak only the transport protocol; no DesktopSession is constructed.
#[cfg(unix)]
fn fake_worker(source: &str) -> ComputerSupervisor {
    let supervisor = ComputerSupervisor::new();
    let mut command = Command::new("python3");
    command
        .args(["-u", "-c", source])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = crate::platform::process::spawn_group(&mut command).unwrap();
    let stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    crate::platform::io::set_nonblocking(&stdin).unwrap();
    crate::platform::io::set_nonblocking(&stdout).unwrap();
    let stopped = AbortSignal::new();
    supervisor.inner.state.lock().worker = Some(Worker {
        generation: 1,
        child,
        stdin: Arc::new(Mutex::new(stdin)),
        stopped: stopped.clone(),
        pending: HashMap::new(),
        ready: None,
        closed: None,
        _script: tempfile::NamedTempFile::new().unwrap().into_temp_path(),
    });
    spawn_reader(Arc::downgrade(&supervisor.inner), 1, stdout, stopped);
    supervisor
}

#[cfg(unix)]
#[test]
fn computer_stalled_write_is_bounded_and_cancellable() {
    for cancel in [false, true] {
        let supervisor = fake_worker("import time; time.sleep(30)");
        let signal = AbortSignal::new();
        let started = Instant::now();
        // The cancelled write gets a deadline only an ignored cancellation could reach, so a
        // loaded runner delaying the aborting thread cannot turn the abort into a timeout.
        let deadline = started + Duration::from_millis(if cancel { 30_000 } else { 200 });
        std::thread::scope(|scope| {
            if cancel {
                let signal = &signal;
                scope.spawn(move || {
                    std::thread::sleep(Duration::from_millis(50));
                    signal.abort();
                });
            }
            let error = send_guarded(
                &supervisor.inner,
                &json!({"code":"x".repeat(1024 * 1024)}),
                deadline,
                Some(&signal),
            )
            .unwrap_err();
            assert_eq!(error.is_abort, cancel, "{error}");
        });
        assert!(started.elapsed() < Duration::from_secs(10));
        assert!(supervisor.inner.state.lock().worker.is_none());
    }
}

#[cfg(unix)]
#[test]
fn computer_oversized_unterminated_frame_discards_worker() {
    let supervisor = fake_worker(
        "import sys,time; sys.stdout.write('x' * (13 * 1024 * 1024)); sys.stdout.flush(); time.sleep(30)",
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while supervisor.inner.state.lock().worker.is_some() && Instant::now() < deadline {
        std::thread::sleep(POLL);
    }
    let state = supervisor.inner.state.lock();
    assert!(state.worker.is_none());
    assert_eq!(state.status, Status::Failed);
}

#[cfg(unix)]
#[test]
fn computer_closing_one_owner_preserves_another_worker() {
    const ECHO: &str = "import sys,json\nfor line in sys.stdin:\n r=json.loads(line)\n if r['type']=='close': print(json.dumps({'type':'closed'}),flush=True);break\n print(json.dumps({'type':'capabilities','id':r['id'],'ok':True,'capabilities':{'fake':True}}),flush=True)";
    let first = fake_worker(ECHO);
    let second = fake_worker(ECHO);
    first.close().unwrap();
    let (id, reply) = register_pending(&second.inner).unwrap();
    send_guarded(
        &second.inner,
        &json!({"type":"capabilities", "id":id}),
        Instant::now() + START_TIMEOUT,
        None,
    )
    .unwrap();
    assert_eq!(
        reply.recv_timeout(Duration::from_secs(2)).unwrap().unwrap()["fake"],
        true
    );
    assert!(second.inner.state.lock().session.is_none());
    second.close().unwrap();
}
#[cfg(unix)]
#[test]
fn computer_partial_frame_read_is_cancellable() {
    let supervisor =
        fake_worker("import sys,time; sys.stdout.write('{'); sys.stdout.flush(); time.sleep(30)");
    let (id, reply) = register_pending(&supervisor.inner).unwrap();
    let signal = AbortSignal::new();
    let started = Instant::now();
    std::thread::scope(|scope| {
        let signal = &signal;
        scope.spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            signal.abort();
        });
        let error = await_reply(
            &supervisor.inner,
            Some(id),
            reply,
            started + Duration::from_secs(5),
            Some(signal),
            "unexpected timeout",
        )
        .unwrap_err();
        assert!(error.is_abort, "{error}");
    });
    assert!(started.elapsed() < Duration::from_secs(2));
    assert!(supervisor.inner.state.lock().worker.is_none());
}

#[cfg(unix)]
#[test]
fn computer_stale_generation_replies_are_discarded() {
    let supervisor = fake_worker("import time; time.sleep(30)");
    // Generation 7 never admitted a request; its reply must not reach generation 1.
    let error = send_reply(&supervisor.inner, 7, &json!({"type":"native-result"})).unwrap_err();
    assert_eq!(error.message, NOT_RUNNING);
    assert!(supervisor.inner.state.lock().worker.is_some());

    // A reply for the same request ID from an older generation must not settle the new one.
    let (id, reply) = register_pending(&supervisor.inner).unwrap();
    resolve_pending(&supervisor.inner, 2, &json!({"id": id}), Ok(json!("stale")));
    assert!(reply.try_recv().is_err());
    resolve_pending(
        &supervisor.inner,
        1,
        &json!({"id": id}),
        Ok(json!("current")),
    );
    assert_eq!(reply.try_recv().unwrap().unwrap(), json!("current"));
}

fn gate_inner() -> Arc<Inner> {
    Arc::clone(&ComputerSupervisor::new().inner)
}

#[test]
fn computer_sequential_runs_never_inherit_previous_cleanup() {
    let inner = gate_inner();
    let session = DesktopSession::new(None).unwrap();
    for _ in 0..3 {
        let gate = acquire_gate(
            &inner,
            &AbortSignal::new(),
            Instant::now() + Duration::from_secs(1),
        )
        .unwrap();
        let token = session.token_for_test();
        assert!(token.check().is_ok());
        session.retire();
        assert!(token.check().is_err());
        drop(gate);
    }
}

#[test]
fn computer_overlapping_run_waits_for_cleanup_before_snapshotting_native_work() {
    let inner = gate_inner();
    let session = Arc::new(DesktopSession::new(None).unwrap());
    let gate = acquire_gate(
        &inner,
        &AbortSignal::new(),
        Instant::now() + Duration::from_secs(1),
    )
    .unwrap();
    let waiter = {
        let (inner, session) = (Arc::clone(&inner), Arc::clone(&session));
        std::thread::spawn(move || {
            let _gate = acquire_gate(
                &inner,
                &AbortSignal::new(),
                Instant::now() + Duration::from_secs(5),
            )
            .unwrap();
            session.token_for_test().check()
        })
    };
    std::thread::sleep(Duration::from_millis(100));
    session.retire();
    drop(gate);
    assert!(waiter.join().unwrap().is_ok());
}

#[test]
fn computer_rejected_overlapping_run_leaves_active_run_untouched() {
    let inner = gate_inner();
    let session = DesktopSession::new(None).unwrap();
    let _gate = acquire_gate(
        &inner,
        &AbortSignal::new(),
        Instant::now() + Duration::from_secs(1),
    )
    .unwrap();
    let active = session.token_for_test();

    let abort = AbortSignal::new();
    abort.abort();
    let error = acquire_gate(&inner, &abort, Instant::now() + Duration::from_secs(1))
        .err()
        .unwrap();
    assert!(error.is_abort);
    let started = Instant::now();
    let error = acquire_gate(
        &inner,
        &AbortSignal::new(),
        started + Duration::from_millis(60),
    )
    .err()
    .unwrap();
    assert!(error.message.contains("busy"), "{error}");
    assert!(started.elapsed() < Duration::from_secs(1));
    assert!(
        active.check().is_ok(),
        "rejected runs must not cancel the session"
    );
}

#[test]
fn computer_gate_wait_observes_close_and_abort_promptly() {
    let supervisor = ComputerSupervisor::new();
    let inner = Arc::clone(&supervisor.inner);
    let _gate = acquire_gate(
        &inner,
        &AbortSignal::new(),
        Instant::now() + Duration::from_secs(1),
    )
    .unwrap();
    let signal = AbortSignal::new();
    let waiter = {
        let (inner, signal) = (Arc::clone(&inner), signal.clone());
        std::thread::spawn(move || {
            acquire_gate(&inner, &signal, Instant::now() + Duration::from_secs(30))
                .err()
                .unwrap()
        })
    };
    std::thread::sleep(Duration::from_millis(50));
    signal.abort();
    assert!(waiter.join().unwrap().is_abort);

    let waiter = {
        let inner = Arc::clone(&inner);
        std::thread::spawn(move || {
            acquire_gate(
                &inner,
                &AbortSignal::new(),
                Instant::now() + Duration::from_secs(30),
            )
            .err()
            .unwrap()
        })
    };
    std::thread::sleep(Duration::from_millis(50));
    let started = Instant::now();
    supervisor.close().unwrap();
    assert_eq!(waiter.join().unwrap().message, CLOSED);
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[cfg(unix)]
#[test]
fn native_lifecycle_boundaries_apply_at_admission_before_next_request() {
    for method in ["retire", "cancel", "releaseControl"] {
        let supervisor = fake_worker("import time; time.sleep(30)");
        let session = Arc::new(DesktopSession::new(None).unwrap());
        supervisor.inner.state.lock().session = Some(session.clone());
        let delayed = session.admit();
        spawn_native(
            &supervisor.inner,
            1,
            &json!({
                "id": "boundary", "method": method, "args": {}
            }),
        );
        // No scheduling/wait loop: the boundary must already have taken effect
        // when the protocol reader is ready to admit the next message.
        assert!(delayed.check_admission().is_err(), "{method}");
        assert!(session.admit().check_admission().is_ok(), "{method}");
    }
}

#[test]
fn native_desktop_capture_receipts_bind_pixels_and_resolve_only_observed_targets() {
    use base64::Engine;
    let bytes = b"native png pixels";
    for (target, displays, expected) in [
        ("42", json!([]), Some("window:42")),
        ("display:active", json!([{"id":"9"}]), Some("display:9")),
        ("desktop", json!([{"id":"9"}]), Some("display:9")),
        ("display:all", json!([{"id":"9"}, {"id":"10"}]), None),
        ("display:active", json!([]), None),
        ("", json!([]), None),
    ] {
        let capture = json!({"data":base64::engine::general_purpose::STANDARD.encode(bytes),
            "target":target, "displays":displays});
        for method in ["capture", "captureRegion", "observe"] {
            let value = if method == "observe" {
                json!({"capture":capture})
            } else {
                capture.clone()
            };
            let receipt = native_capture(method, &value).unwrap();
            assert!(receipt.matches(bytes, "image/png"));
            assert_eq!(receipt.target.as_deref(), expected, "{method} {target}");
        }
        assert!(native_capture("axSnapshot", &capture).is_none());
    }
}

#[test]
fn worker_payload_cannot_forge_native_capture_receipts() {
    struct Host;
    impl ComputerHost for Host {
        fn confirm_control(&self, _: &str, _: &str, _: &AbortSignal) -> ComputerResult<bool> {
            unreachable!()
        }
        fn call_tool(&self, _: &str, _: Value, _: &AbortSignal) -> ComputerResult<Value> {
            unreachable!()
        }
    }
    for observed in [false, true] {
        let inner = gate_inner();
        let (reply, receiver) = crossbeam_channel::bounded(1);
        let capture = NativeCapture::new(b"native pixels", "image/png", Some("window:7".into()));
        let captures = if observed {
            vec![capture.clone()]
        } else {
            vec![]
        };
        inner.state.lock().runs.insert(
            1,
            Run {
                reply,
                captures: NativeCaptures {
                    receipts: captures.clone(),
                    ..Default::default()
                },
                host: Arc::new(Host),
                tool_signals: HashMap::new(),
                generation: 1,
            },
        );
        resolve_run(
            &inner,
            &json!({"id":1,"payload":{"captures":[capture]}}),
            true,
        );
        let result = receiver.try_recv().unwrap().unwrap();
        assert_eq!(result.captures, captures);
    }
}

#[test]
fn only_captures_after_the_last_completed_native_mutation_keep_receipts() {
    let capture = NativeCapture::new(
        b"old displayed pixels",
        "image/png",
        Some("window:7".into()),
    );
    for method in [
        "click",
        "typeText",
        "axSetValue",
        "openApplication",
        "futureNativeMethod",
    ] {
        let mut state = NativeCaptures::default();
        let before = state.begin(native_may_mutate("capture"));
        state.complete(false, before, Some(capture.clone()));
        assert_eq!(state.receipts, vec![capture.clone()]);

        let mutation = native_may_mutate(method);
        assert!(mutation);
        let ticket = state.begin(mutation);
        state.complete(mutation, ticket, None);
        // Redisplaying the old bytes cannot restore their removed native receipt.
        assert!(state.receipts.is_empty(), "{method}");

        let after = state.begin(native_may_mutate("observe"));
        state.complete(false, after, Some(capture.clone()));
        // Even identical bytes count only when the native capture actually ran after mutation.
        assert_eq!(state.receipts, vec![capture.clone()]);
        let cleanup = state.begin(native_may_mutate("retire"));
        state.complete(false, cleanup, None);
        assert_eq!(state.receipts, vec![capture.clone()]);
    }
}

#[test]
fn late_and_overlapping_native_captures_cannot_cross_mutation_epochs() {
    let capture = NativeCapture::new(b"pixels", "image/png", Some("window:7".into()));
    for capture_first in [false, true] {
        let mut state = NativeCaptures::default();
        let earlier = state.begin(false);
        let mutation = state.begin(true);
        let overlapping = state.begin(false);
        if capture_first {
            state.complete(false, earlier, Some(capture.clone()));
            state.complete(false, overlapping, Some(capture.clone()));
            state.complete(true, mutation, None);
        } else {
            state.complete(true, mutation, None);
            state.complete(false, earlier, Some(capture.clone()));
            state.complete(false, overlapping, Some(capture.clone()));
        }
        assert!(state.receipts.is_empty());
        let fresh = state.begin(false);
        state.complete(false, fresh, Some(capture.clone()));
        assert_eq!(state.receipts, vec![capture.clone()]);
    }
}

#[test]
fn worker_start_failures_name_windows_loader_errors_and_how_to_fix_node() {
    // 0xC0000142 as Windows reports it through ExitStatus::code.
    let message = start_failure(Some(0xC000_0142_u32 as i32), "");
    assert!(
        message.starts_with(
            "Computer worker exited before ready (exit 0xC0000142: a DLL failed to initialize"
        ),
        "{message}"
    );
    assert!(message.contains(node_hint()), "{message}");
    assert!(!message.contains("Worker output"), "{message}");
    let wrong_arch = start_failure(Some(0xC000_007B_u32 as i32), "");
    assert!(
        wrong_arch.contains("different CPU architecture"),
        "{wrong_arch}"
    );
    assert!(start_failure(Some(0xC000_0409_u32 as i32), "").contains("(exit 0xC0000409)."));
    let ordinary = start_failure(Some(1), "SyntaxError: Unexpected token");
    assert!(ordinary.contains("(exit 1)."), "{ordinary}");
    assert!(ordinary.ends_with("Worker output: SyntaxError: Unexpected token"));
    assert!(start_failure(None, "").starts_with("Computer worker exited before ready. "));
}

#[test]
fn a_missing_node_says_so_instead_of_an_os_error() {
    let missing = launch_failure(&std::io::Error::from(std::io::ErrorKind::NotFound));
    if dial_tools::setup::deps::bundled_node::available() {
        assert!(missing.contains("repair or reinstall Dial"), "{missing}");
        assert!(!missing.contains("was not found on PATH"), "{missing}");
    } else {
        assert!(
            missing.contains("`node` was not found on PATH"),
            "{missing}"
        );
        assert!(missing.contains("https://nodejs.org"), "{missing}");
    }
    let denied = launch_failure(&std::io::Error::from(std::io::ErrorKind::PermissionDenied));
    assert!(
        denied.starts_with("Failed to start computer worker: permission denied"),
        "{denied}"
    );
}

/// A worker that dies at startup reports its exit code, read before it is cleaned up.
/// `worker` is taken from the state before the exit status is recorded, so wait for the
/// status itself rather than for the worker to disappear.
#[cfg(unix)]
#[test]
fn a_worker_that_exits_at_startup_reports_its_exit_code() {
    let supervisor = fake_worker("import sys; sys.exit(7)");
    let deadline = Instant::now() + Duration::from_secs(10);
    while supervisor.inner.state.lock().last_exit.is_none() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(supervisor.inner.state.lock().last_exit, Some(7));
}

/// Answers `ping` with `pong` and `close` with `closed`, as the real worker does.
#[cfg(unix)]
const ACKING_WORKER: &str = "import json,sys\nfor line in sys.stdin:\n    m = json.loads(line)\n    if m['type'] == 'ping': print(json.dumps({'type': 'pong', 'id': m['id']}), flush=True)\n    elif m['type'] == 'close': print(json.dumps({'type': 'closed'}), flush=True); break\n";

#[cfg(unix)]
#[test]
fn smoke_probe_resolves_the_matching_pong_and_requires_closed_ack() {
    let supervisor = fake_worker(ACKING_WORKER);
    ping_worker(&supervisor.inner, Duration::from_secs(5)).unwrap();
    close_worker_strictly(&supervisor.inner).unwrap();
}

#[cfg(unix)]
#[test]
fn smoke_probe_ping_timeout_is_bounded_and_reaps_the_worker() {
    let supervisor = fake_worker("import time; time.sleep(30)");
    let started = Instant::now();
    let error = ping_worker(&supervisor.inner, Duration::from_millis(200)).unwrap_err();
    assert!(
        error
            .message
            .contains("Timed out waiting for computer worker ping"),
        "{error}"
    );
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(supervisor.inner.state.lock().worker.is_none());
}

#[cfg(unix)]
#[test]
fn smoke_probe_close_without_closed_ack_is_an_error() {
    // Reads the close request and exits without acknowledging it.
    let supervisor = fake_worker("import sys\nfor line in sys.stdin:\n    break\n");
    assert!(close_worker_strictly(&supervisor.inner).is_err());
    assert!(supervisor.inner.state.lock().worker.is_none());
}

/// Starts the real worker through Node. Reported as skipped, not passed, when no Node runtime exists.
#[test]
fn smoke_test_round_trips_the_real_worker_over_node() {
    if !matches!(Command::new("node").arg("--version").output(), Ok(out) if out.status.success()) {
        eprintln!("skipped: node is not available; the real worker smoke test did not run");
        return;
    }
    let cwd = tempfile::tempdir().unwrap();
    smoke_test(cwd.path()).unwrap();
}
