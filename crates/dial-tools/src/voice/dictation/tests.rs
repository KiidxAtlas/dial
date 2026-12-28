use super::*;
use std::os::unix::fs::PermissionsExt;

#[test]
fn abort_stops_stalled_transcription_without_partial_text() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("stalled-stt");
    std::fs::write(&program, "#!/bin/sh\nsleep 30\n").unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let backend = SttBackend::WhisperCpp {
        program,
        model: dir.path().join("model.bin"),
    };
    let env = VoiceEnv::default();
    let abort = Arc::new(AtomicBool::new(false));
    let trigger = Arc::clone(&abort);
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        trigger.store(true, Ordering::SeqCst);
    });
    let mut segments = Segments::default();
    let started = Instant::now();
    let segment = vec![0.1_f32; 1600];
    assert!(segments.add(&env, &backend, &segment, &abort).is_err());
    assert!(started.elapsed() < Duration::from_secs(10));
    assert!(segments.texts.is_empty());
}

#[test]
fn stopping_capture_preserves_queued_speech_and_shutdown_tail() {
    let (tx, rx) = std::sync::mpsc::channel();
    let speech = vec![0.1; 4000];
    tx.send(Ok(super::super::capture::Captured::new(
        speech[..1600].to_vec(),
    )))
    .unwrap();
    let mut endpointer = Endpointer::new(EndpointerConfig::default());
    let mut segments = Vec::new();
    stop_and_drain(
        &rx,
        || {
            tx.send(Ok(super::super::capture::Captured::new(
                speech[1600..].to_vec(),
            )))
            .unwrap();
            drop(tx);
        },
        &AtomicBool::new(false),
        |chunk| {
            segments.extend(endpointer.push(&chunk.unwrap().samples));
            Ok(())
        },
    )
    .unwrap();
    segments.extend(endpointer.flush());
    assert_eq!(segments, vec![EndpointerEvent::Segment(speech)]);
}

#[test]
fn shutdown_drain_preserves_errors_and_honors_abort() {
    for aborted in [false, true] {
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(Err("device disconnected".into())).unwrap();
        let mut consumed = false;
        let result = stop_and_drain(
            &rx,
            || drop(tx),
            &AtomicBool::new(aborted),
            |chunk| {
                consumed = true;
                chunk.map(|_| ()).map_err(anyhow::Error::msg)
            },
        );
        let error = result.unwrap_err().to_string();
        assert_eq!(consumed, !aborted);
        assert!(error.contains(if aborted {
            "cancelled"
        } else {
            "device disconnected"
        }));
    }
}

#[test]
fn empty_transcription_is_not_reported_as_missing_microphone_speech() {
    for (samples, attempted, expected) in [
        (0, 0, "no microphone audio received from test mic"),
        (100, 0, "recording from test mic was too short"),
        (4000, 0, "no speech detected in audio from test mic"),
        (4000, 1, "backend returned no text"),
    ] {
        let segments = Segments {
            attempted,
            ..Default::default()
        };
        let error = segments.finish(samples, 200, "test mic").unwrap_err();
        assert!(error.to_string().contains(expected), "{error}");
    }
    let failed = Segments {
        first_failure: Some(anyhow::anyhow!("backend unavailable")),
        attempted: 1,
        ..Default::default()
    };
    assert_eq!(
        failed
            .finish(4000, 200, "test mic")
            .unwrap_err()
            .to_string(),
        "backend unavailable"
    );
}

#[test]
fn recording_stops_before_segment_transcription_and_caps_queued_audio() {
    use crate::config::voice::{CaptureChoice, SttBackendChoice};

    let dir = tempfile::tempdir().unwrap();
    let pcm = dir.path().join("speech.pcm");
    let pid = dir.path().join("recorder.pid");
    let backend = dir.path().join("transcribe");
    std::fs::write(&pcm, [0x00, 0x20].repeat(16_000 * 13)).unwrap();
    std::fs::write(&pid, "0").unwrap();
    std::fs::write(
        &backend,
        "#!/bin/sh\ncp \"$4\" \"$2.wav\"\nif kill -0 \"$(cat \"$2\")\" 2>/dev/null; then\n  echo capture-still-running\nelse\n  echo capture-stopped\nfi\n",
    )
    .unwrap();
    std::fs::set_permissions(&backend, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut env = VoiceEnv::default();
    let config = &mut env.voice.stt;
    config.enabled = true;
    config.backend = SttBackendChoice::WhisperCpp;
    config.whisper_cpp_program = backend;
    config.whisper_cpp_model = Some(pid.clone());
    config.capture = CaptureChoice::Command;
    config.capture_command = vec![
        "/bin/sh".into(),
        "-c".into(),
        "echo $$ > \"$2\"; cat \"$1\"; exec sleep 30".into(),
        "recorder".into(),
        pcm.to_string_lossy().into_owned(),
        pid.to_string_lossy().into_owned(),
    ];
    config.max_recording_secs = 1;
    let text = record_held(
        &env,
        &Arc::new(AtomicBool::new(false)),
        &Arc::new(AtomicBool::new(false)),
    )
    .unwrap();
    assert_eq!(text, "capture-stopped");
    // One second of mono PCM16, plus the WAV header; queued excess is never decoded.
    assert_eq!(
        std::fs::metadata(pid.with_extension("pid.wav"))
            .unwrap()
            .len(),
        44 + 16_000 * 2
    );
}

fn automatic(
    rx: std::sync::mpsc::Receiver<Chunk>,
    stop: impl FnOnce(),
    check: impl Fn(&[Vec<f32>], &Arc<AtomicBool>) -> Result<(Decision, String)> + Sync,
) -> Result<String> {
    let mut env = VoiceEnv::default();
    env.voice.stt.end_silence_ms = 300;
    env.voice.stt.min_speech_ms = 200;
    env.voice.stt.max_recording_secs = 20;
    capture_until_end(
        &env,
        rx,
        stop,
        "fixture",
        &[],
        &AtomicBool::new(false),
        &Arc::new(AtomicBool::new(false)),
        EndRule::Silence,
        &mut |_| {},
        check,
        &SttBackend::WhisperCpp {
            program: Default::default(),
            model: Default::default(),
        },
    )
}

fn phrase(frames: usize, amplitude: f32) -> Chunk {
    Ok(super::super::capture::Captured::new(
        [
            vec![0.0; 4800],
            vec![amplitude; frames * 480],
            vec![0.0; 4800],
        ]
        .concat(),
    ))
}

#[test]
fn delayed_result_cannot_cut_off_a_quiet_continuation() {
    for decision in [Decision::Hold, Decision::Complete] {
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(phrase(410, 0.1)).unwrap();
        let first = AtomicBool::new(true);
        let text = automatic(
            rx,
            || {},
            |pieces, cancel| {
                if first.swap(false, Ordering::SeqCst) {
                    tx.send(phrase(8, 0.005)).unwrap();
                    let until = Instant::now() + Duration::from_secs(3);
                    while !cancel.load(Ordering::SeqCst) && Instant::now() < until {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    return Ok((decision, "stale".into()));
                }
                let audio = pieces.concat();
                assert_eq!(audio.iter().filter(|&&v| v == 0.1).count(), 410 * 480);
                assert_eq!(audio.iter().filter(|&&v| v == 0.005).count(), 8 * 480);
                Ok((Decision::Complete, "merged".into()))
            },
        )
        .unwrap();
        assert_eq!(text, "merged");
    }
}

#[test]
fn automatic_endpoint_rejects_stale_shutdown_audio_and_capture_failures() {
    for tail in [phrase(8, 0.005), phrase(700, 0.0), Err("mic failed".into())] {
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(phrase(20, 0.1)).unwrap();
        let result = automatic(
            rx,
            || tx.send(tail).unwrap(),
            |_, _| Ok((Decision::Complete, "stale".into())),
        );
        assert!(result.is_err());
    }
}

#[test]
fn cap_and_disconnect_never_submit_a_partial_turn() {
    for frames in [20, 700] {
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(phrase(frames, 0.1)).unwrap();
        drop(tx);
        let error = automatic(rx, || {}, |_, _| panic!("cannot submit stale audio")).unwrap_err();
        let expected = if frames == 20 {
            "disconnected"
        } else {
            "limit"
        };
        assert!(error.to_string().contains(expected), "{error}");
    }
}

#[test]
fn manual_finish_and_abort_supersede_an_inflight_turn_check() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("recognizer");
    std::fs::write(&program, "#!/bin/sh\necho called >> \"$2\"\necho manual\n").unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut env = VoiceEnv::default();
    env.voice.stt.end_silence_ms = 300;
    env.voice.stt.min_speech_ms = 200;
    env.voice.stt.max_recording_secs = 5;
    for discard in [false, true] {
        let model = dir.path().join(format!("calls-{discard}"));
        std::fs::write(&model, []).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(phrase(20, 0.1)).unwrap();
        let finish = AtomicBool::new(false);
        let abort = Arc::new(AtomicBool::new(false));
        let cancelled = AtomicBool::new(false);
        let result = capture_until_end(
            &env,
            rx,
            || drop(tx),
            "fixture",
            &[],
            &finish,
            &abort,
            EndRule::Silence,
            &mut |_| {},
            |_, cancel| {
                let control = if discard { abort.as_ref() } else { &finish };
                control.store(true, Ordering::SeqCst);
                let until = Instant::now() + Duration::from_secs(2);
                while !cancel.load(Ordering::SeqCst) && Instant::now() < until {
                    std::thread::sleep(Duration::from_millis(5));
                }
                cancelled.store(cancel.load(Ordering::SeqCst), Ordering::SeqCst);
                Ok((Decision::Complete, "stale".into()))
            },
            &SttBackend::WhisperCpp {
                program: program.clone(),
                model: model.clone(),
            },
        );
        assert!(cancelled.load(Ordering::SeqCst));
        let calls = std::fs::read_to_string(model).unwrap();
        if discard {
            assert!(result.unwrap_err().to_string().contains("cancelled"));
            assert!(calls.is_empty());
        } else {
            assert_eq!(result.unwrap(), "manual");
            assert_eq!(calls, "called\n");
        }
    }
}

#[test]
fn unprovisioned_toggle_never_sends_on_pause_or_cap() {
    let mut env = VoiceEnv::default();
    env.voice.stt.max_recording_secs = 1;
    env.voice.stt.end_silence_ms = 100;
    let (tx, rx) = std::sync::mpsc::channel();
    tx.send(phrase(12, 0.1)).unwrap();
    tx.send(phrase(12, 0.0)).unwrap();
    let result = capture_until_end(
        &env,
        rx,
        || drop(tx),
        "fixture",
        &[],
        &AtomicBool::new(false),
        &Arc::new(AtomicBool::new(false)),
        EndRule::PressAgain,
        &mut |_| {},
        |_, _| panic!("automatic admission unavailable"),
        &SttBackend::WhisperCpp {
            program: Default::default(),
            model: Default::default(),
        },
    );
    assert!(result.unwrap_err().to_string().contains("limit"));
}

#[test]
fn held_turn_is_sent_after_a_long_silence() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("recognizer");
    std::fs::write(&program, "#!/bin/sh\necho heard\n").unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut env = VoiceEnv::default();
    env.voice.stt.end_silence_ms = 300;
    let (tx, rx) = std::sync::mpsc::channel();
    tx.send(phrase(20, 0.1)).unwrap();
    let text = capture_until_end(
        &env,
        rx,
        || {},
        "fixture",
        &[],
        &AtomicBool::new(false),
        &Arc::new(AtomicBool::new(false)),
        EndRule::Silence,
        &mut |_| {},
        |_, _| {
            // Silence only: the revision the models held stays current.
            tx.send(phrase(200, 0.0)).unwrap();
            Ok((Decision::Hold, String::new()))
        },
        &SttBackend::WhisperCpp {
            program,
            model: dir.path().join("model.bin"),
        },
    )
    .unwrap();
    assert_eq!(text, "heard");
}
