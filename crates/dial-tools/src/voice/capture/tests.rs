use super::*;

#[cfg(all(feature = "voice", any(target_os = "macos", windows)))]
#[test]
fn native_monitor_handles_terminal_events_without_audio_callbacks() {
    for watched in [None, Some("default")] {
        for (event, expected) in [
            (NativeEvent::Stop, None),
            (NativeEvent::Overflow, Some(OVERFLOW)),
            (
                NativeEvent::Failed("device lost".into()),
                Some("device lost"),
            ),
        ] {
            let (tx, rx) = mpsc::sync_channel(1);
            tx.try_send(event).unwrap();
            assert!(tx.try_send(NativeEvent::Stop).is_err());
            assert_eq!(native::wait_for_event(&rx, watched).as_deref(), expected);
        }
    }
}

#[cfg(all(feature = "voice", any(target_os = "macos", windows)))]
#[test]
fn only_errors_that_stop_the_audio_end_a_capture() {
    use cpal::ErrorKind;
    for (kind, ends) in [
        (ErrorKind::Xrun, false),
        (ErrorKind::DeviceChanged, false),
        (ErrorKind::RealtimeDenied, false),
        (ErrorKind::DeviceNotAvailable, true),
        (ErrorKind::StreamInvalidated, true),
        (ErrorKind::BackendError, true),
    ] {
        assert_eq!(native::ends_stream(kind), ends, "{kind:?}");
    }
}

#[cfg(all(feature = "voice", any(target_os = "macos", windows)))]
#[test]
fn dropping_capture_wakes_the_native_monitor_even_with_callbacks_alive() {
    let (tx, rx) = mpsc::sync_channel(1);
    let _callback = tx.clone();
    let (done, result) = mpsc::channel();
    let capture = Capture {
        stop: Arc::new(AtomicBool::new(false)),
        native_events: Some(tx),
        child: Arc::new(Mutex::new(None)),
        thread: Some(thread::spawn(move || {
            done.send(rx.recv_timeout(Duration::from_secs(2))).unwrap();
        })),
        source: "test".into(),
    };
    drop(capture);
    assert!(matches!(result.recv(), Ok(Ok(NativeEvent::Stop))));
}

#[test]
fn a_named_microphone_matches_exactly_or_by_a_unique_part_of_its_name() {
    let names: Vec<String> = ["MacBook Pro Microphone", "USB Audio", "USB Audio Pro"]
        .map(String::from)
        .into();
    assert_eq!(
        pick_device(&names, "USB Audio"),
        Some(1),
        "exact wins over substring"
    );
    assert_eq!(pick_device(&names, "macbook"), Some(0));
    assert_eq!(pick_device(&names, "usb"), None, "ambiguous");
    assert_eq!(pick_device(&names, "Yeti"), None);
}

#[test]
fn named_input_never_uses_a_default_recorder() {
    let config = SttConfig {
        input_device: "USB Audio".into(),
        ..Default::default()
    };
    match recorder(&config) {
        Ok(_) if cfg!(any(target_os = "macos", windows)) => {
            panic!("default-only recorder selected for a named device")
        }
        Ok(spec) => {
            let args = spec.arg_strings();
            assert!(
                args.windows(2)
                    .any(|w| w == ["-D", "USB Audio"] || w == ["-i", "USB Audio"])
                    || args.iter().any(|arg| arg == "--device=USB Audio"),
                "recorder did not target the requested device: {args:?}"
            );
        }
        Err(error) => assert!(error.to_string().contains("named microphone"), "{error}"),
    }
}

#[test]
fn linux_recorders_emit_raw_16k_mono_s16le() {
    let candidates = recorder_candidates("linux");
    let programs: Vec<_> = candidates
        .iter()
        .map(|c| c.program.display().to_string())
        .collect();
    assert_eq!(programs, ["arecord", "parecord", "sox", "ffmpeg"]);
    assert_eq!(
        candidates[0].arg_strings(),
        ["-q", "-t", "raw", "-f", "S16_LE", "-r", "16000", "-c", "1"]
    );
    assert!(
        candidates[1]
            .arg_strings()
            .contains(&"--format=s16le".to_owned())
    );
    let ffmpeg = candidates[3].arg_strings();
    assert!(ffmpeg.windows(2).any(|w| w == ["-f", "pulse"]));
    assert!(ffmpeg.windows(2).any(|w| w == ["-ar", "16000"]));
    assert_eq!(ffmpeg.last().map(String::as_str), Some("-"));
}

#[test]
fn linux_named_input_targets_explicit_device_and_omits_default_only_sox() {
    let candidates = recorder_candidates_for("linux", "hw:1,0");
    let programs: Vec<_> = candidates
        .iter()
        .map(|c| c.program.display().to_string())
        .collect();
    assert_eq!(programs, ["arecord", "parecord", "ffmpeg"]);
    assert!(
        candidates[0]
            .arg_strings()
            .windows(2)
            .any(|w| w == ["-D", "hw:1,0"])
    );
    assert!(
        candidates[1]
            .arg_strings()
            .contains(&"--device=hw:1,0".to_owned())
    );
    assert!(
        candidates[2]
            .arg_strings()
            .windows(2)
            .any(|w| w == ["-i", "hw:1,0"])
    );
    assert!(recorder_candidates_for("macos", "USB Audio").is_empty());
    assert!(recorder_candidates_for("windows", "USB Audio").is_empty());
}

#[test]
fn macos_recorders_use_default_input_device() {
    let candidates = recorder_candidates("macos");
    assert_eq!(candidates[0].program, Path::new("sox"));
    assert!(candidates[0].arg_strings().contains(&"-d".to_owned()));
    assert!(
        candidates[1]
            .arg_strings()
            .windows(2)
            .any(|w| w == ["-i", ":0"])
    );
}

#[test]
fn missing_configured_recorder_is_a_clear_error() {
    let config = SttConfig {
        capture: CaptureChoice::Command,
        capture_command: vec!["definitely-not-a-recorder".into()],
        ..SttConfig::default()
    };
    let error = Capture::start(&config, &AtomicBool::new(false))
        .err()
        .unwrap()
        .to_string();
    assert!(error.contains("not installed"), "{error}");
}

#[cfg(unix)]
#[test]
fn command_capture_decodes_pcm_and_reports_end() {
    // `printf` emits two s16le samples: 0x4000 (0.5) and 0xC000 (-0.5).
    let config = SttConfig {
        capture: CaptureChoice::Command,
        capture_command: vec![
            "sh".into(),
            "-c".into(),
            "printf '\\000\\100\\000\\300'".into(),
        ],
        ..SttConfig::default()
    };
    let (capture, rx) = Capture::start(&config, &AtomicBool::new(false)).unwrap();
    let mut samples = Vec::new();
    let mut error = None;
    for _ in 0..100 {
        if let Some(e) = drain(&rx, &mut samples) {
            error = Some(e);
            break;
        }
    }
    assert_eq!(samples, vec![0.5, -0.5]);
    assert!(error.unwrap().contains("stopped"));
    capture.stop();
}

#[test]
fn stalled_capture_reports_overflow_after_buffered_audio_or_stops() {
    for cancel in [false, true] {
        let (tx, rx) = mpsc::sync_channel(1);
        assert!(enqueue(&tx, vec![0.25], 1.0).is_ok());
        assert!(matches!(
            enqueue(&tx, vec![0.5], 1.0),
            Err(mpsc::TrySendError::Full(_))
        ));
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let owner = thread::spawn(move || terminal(&tx, &worker_stop, OVERFLOW.into()));
        if cancel {
            stop.store(true, Ordering::Release);
            owner.join().unwrap();
            assert_eq!(rx.recv().unwrap().unwrap().samples, [0.25]);
        } else {
            assert_eq!(rx.recv().unwrap().unwrap().samples, [0.25]);
            assert_eq!(
                rx.recv_timeout(Duration::from_secs(2))
                    .unwrap()
                    .err()
                    .as_deref(),
                Some(OVERFLOW)
            );
            owner.join().unwrap();
        }
        assert!(matches!(
            rx.try_recv(),
            Err(mpsc::TryRecvError::Disconnected)
        ));
    }
}

#[test]
fn repeated_recorder_stop_and_drop_close_the_reader_and_reap_the_child() {
    // Use the test runner's help output as arbitrary PCM on every platform.
    let config = SttConfig {
        capture: CaptureChoice::Command,
        capture_command: vec![
            std::env::current_exe().unwrap().display().to_string(),
            "--help".into(),
        ],
        ..SttConfig::default()
    };
    for i in 0..8 {
        let (capture, rx) = Capture::start(&config, &AtomicBool::new(false)).unwrap();
        let child = capture.child.clone();
        assert!(
            !rx.recv_timeout(Duration::from_secs(5))
                .unwrap()
                .unwrap()
                .samples
                .is_empty()
        );
        if i % 2 == 0 {
            capture.stop();
        } else {
            drop(capture);
        }
        assert!(child.lock().unwrap().is_none());
        rx.try_iter().for_each(drop);
        assert!(matches!(
            rx.try_recv(),
            Err(mpsc::TryRecvError::Disconnected)
        ));
    }
}
