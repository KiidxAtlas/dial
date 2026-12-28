use super::*;

fn fixture(n: usize) -> Vec<f32> {
    let root = std::path::PathBuf::from(std::env::var_os("DIAL_TURN_FIXTURES").unwrap());
    std::fs::read(root.join(format!("{n}.pcm")))
        .unwrap()
        .as_chunks::<4>()
        .0
        .iter()
        .map(|&bytes| f32::from_le_bytes(bytes))
        .collect()
}

fn installed() -> VoiceEnv {
    VoiceEnv {
        user_dir: std::env::var_os("DIAL_HOME").unwrap().into(),
        ..Default::default()
    }
}

// Audio-clock delays, independent of how fast the host processes the replay.
// Preview readiness does not include the recognizer's decode time.
#[derive(Default)]
struct Delays {
    hearing: Vec<usize>,
    preview: Vec<usize>,
    endpoint: Vec<usize>,
}

impl Delays {
    fn report(&mut self, mode: &str) {
        for (stage, times) in [
            ("hearing", &mut self.hearing),
            ("preview_ready", &mut self.preview),
            ("endpoint", &mut self.endpoint),
        ] {
            if !times.is_empty() {
                times.sort_unstable();
                let percentile = |p: usize| times[(times.len() * p).div_ceil(100) - 1];
                println!(
                    "{mode} {stage} n={} p50_ms={} p95_ms={}",
                    times.len(),
                    percentile(50),
                    percentile(95)
                );
            }
        }
    }
}

/// Eleven simulated minutes on one capture, with no model, device or sleeps.
#[test]
fn continuous_noisy_session() {
    noisy_turns(200);
}

/// Accelerated audio time, not wall time. Keep the same detector for the entire run.
#[test]
#[ignore = "run via scripts/voice_endurance.py"]
fn voice_endurance() {
    let seconds: usize = match std::env::var("DIAL_VOICE_ENDURANCE").as_deref() {
        Ok("30m") => 1800,
        Ok("2h") => 7200,
        Ok("8h") => 28_800,
        _ => panic!("set DIAL_VOICE_ENDURANCE to 30m, 2h or 8h"),
    };
    noisy_turns((seconds * 1000).div_ceil(3300));
}

fn noisy_turns(turns: usize) {
    let mut p = pipeline();
    assert!(run(&mut p, &silence(300), Gate::Open).is_empty());
    let mut delays = Delays::default();
    let mut noise = silence(600);
    for (i, sample) in noise.iter_mut().enumerate() {
        *sample = if i % 2 == 0 { 0.2 } else { -0.2 };
    }
    let quiet = voiced(9600, 0.022);
    let normal = voiced(9600, 0.2);
    let tail = silence(2100);
    let start = Instant::now();
    for turn in 0..turns {
        if turn % 100 == 0 && turns > 200 {
            println!("endurance_pid={} turns={turn}", std::process::id());
        }
        assert!(
            run(&mut p, &noise, Gate::Open).is_empty(),
            "noise on turn {turn}"
        );
        let speech = if turn % 2 == 0 {
            quiet.as_slice()
        } else {
            normal.as_slice()
        };
        let mut preview = false;
        for (i, frame) in speech.chunks(FRAME).enumerate() {
            let ms = (i + 1) * FRAME / 16;
            for step in p.push(frame, Gate::Open) {
                assert!(
                    matches!(step, Step::Hearing(None)),
                    "early end on turn {turn}"
                );
                delays.hearing.push(ms);
            }
            if !preview && p.preview_audio(0).is_some() {
                preview = true;
                delays.preview.push(ms);
            }
        }
        assert_eq!(delays.hearing.len(), turn + 1);
        assert!(preview, "no preview on turn {turn}");
        for (i, frame) in tail.chunks(FRAME).enumerate() {
            for step in p.push(frame, Gate::Open) {
                let Step::Utterance(pieces) = step else {
                    panic!("unexpected event during silence on turn {turn}");
                };
                assert!(
                    pieces.concat().windows(speech.len()).any(|w| w == speech),
                    "clipped turn {turn}"
                );
                delays.endpoint.push((i + 1) * FRAME / 16);
            }
        }
        assert_eq!(delays.endpoint.len(), turn + 1);
    }
    assert!(p.flush().is_empty());
    println!(
        "continuous audio_ms={} turns={} elapsed_ms={}",
        turns * 3300,
        delays.endpoint.len(),
        start.elapsed().as_millis()
    );
    delays.report("continuous");
}

/// Matched acoustic-only vs semantic admission, using reference transcripts.
#[test]
#[ignore = "requires DIAL_TURN_FIXTURES and provisioned DIAL_HOME"]
fn local_turn_replay() {
    let env = installed();
    let detector = turn::Detector::new(&env);
    let mut cases = vec![
        ("incomplete-adverb", fixture(0), false),
        ("incomplete-infinitive", fixture(1), false),
        ("incomplete-reason", fixture(2), false),
        ("request", fixture(3), true),
        ("question", fixture(4), true),
        ("command", fixture(5), true),
        (
            "long-complete",
            [fixture(6), fixture(6), fixture(3)].concat(),
            true,
        ),
        (
            "long-incomplete",
            [fixture(6), fixture(6), fixture(2)].concat(),
            false,
        ),
        ("tone", fixture(9), false),
        ("hiss", fixture(10), false),
        ("silence", fixture(11), false),
    ];
    for (name, gain) in [("pause", 1.0), ("quiet", 0.08)] {
        cases.push((
            name,
            [
                fixture(1),
                silence(3000),
                fixture(7).into_iter().map(|v| v * gain).collect(),
            ]
            .concat(),
            true,
        ));
    }
    let mut failures = Vec::new();
    let mut delays = [Delays::default(), Delays::default()];
    let mut correct = [0; 2];
    let mut noise_triggers = [0; 2];
    let total = cases.len();
    let prefix = "Before we finish today I need a report describing the changes we made and all the results we got from the last review. Please send it to me tomorrow. ".repeat(2);
    for (name, audio, complete) in cases {
        let noise = matches!(name, "tone" | "hiss" | "silence");
        let end = 600 * 16 + audio.len();
        let frames = [silence(600), audio, silence(4000)].concat();
        for semantic in [false, true] {
            let mode = usize::from(semantic);
            let start = Instant::now();
            let mut p = pipeline();
            if semantic {
                p.defer_endpoint();
                #[cfg(feature = "voice")]
                p.endpointer.enable_speech_gate();
            }
            let mut revision = None;
            let mut checks = 0;
            let mut first_pause = None;
            let mut texts = 0;
            let mut submitted = 0;
            let mut hearing = None;
            let mut preview = None;
            let mut endpoint = None;
            for (i, frame) in frames.chunks(FRAME).enumerate() {
                let at = ((i + 1) * FRAME).min(frames.len());
                let steps = p.push(frame, Gate::Open);
                if steps.iter().any(|s| matches!(s, Step::Hearing(_))) {
                    hearing.get_or_insert(at);
                }
                if preview.is_none() && p.preview_ready(0) {
                    preview = Some(at);
                }
                submitted += utterances(&steps);
                if semantic && p.ready() && revision != Some(p.endpointer.revision()) {
                    revision = Some(p.endpointer.revision());
                    first_pause.get_or_insert(p.endpointer.pause_ms());
                    checks += 1;
                    let mut answer = detector
                        .evaluate(&p.snapshot(), &AtomicBool::new(false))
                        .unwrap();
                    if matches!(answer, Decision::Complete | Decision::Unsure) {
                        let text = match name {
                            "incomplete-adverb" => "There's obviously",
                            "incomplete-infinitive" => "I would like you to",
                            "incomplete-reason" => "The reason I called is because",
                            "request" => "Please open the window.",
                            "question" => "What time is it?",
                            "command" => "Run the tests.",
                            "long-complete" => &format!("{prefix}Please open the window."),
                            "long-incomplete" => &format!("{prefix}The reason I called is because"),
                            "pause" | "quiet" if checks == 1 => "I would like you to",
                            "pause" | "quiet" => "I would like you to open the window.",
                            _ => panic!("nonspeech admitted: {name}"),
                        };
                        texts += 1;
                        answer = detector
                            .confirm(text, answer, &AtomicBool::new(false))
                            .unwrap();
                    }
                    if answer != Decision::Hold {
                        submitted += usize::from(answer == Decision::Complete);
                        p.settle();
                    }
                }
                if submitted > 0 {
                    endpoint.get_or_insert(at);
                }
            }
            let early = endpoint.is_some_and(|at| at < end);
            let passed = !early && submitted == usize::from(complete);
            correct[mode] += usize::from(passed);
            if noise {
                noise_triggers[mode] += usize::from(hearing.is_some());
            } else {
                let since_start = |at: usize| at.saturating_sub(600 * 16) / 16;
                delays[mode].hearing.extend(hearing.map(since_start));
                delays[mode].preview.extend(preview.map(since_start));
                if let Some(at) = endpoint.filter(|_| passed) {
                    delays[mode].endpoint.push((at - end) / 16);
                }
            }
            println!(
                "{name} semantic={semantic} pause_ms={first_pause:?} elapsed_us={} checks={checks} texts={texts} endpoints={submitted} early={early} pass={passed}",
                start.elapsed().as_micros()
            );
            if semantic && !passed {
                failures.push(name);
            }
        }
    }
    for (i, mode) in ["acoustic", "semantic"].into_iter().enumerate() {
        println!(
            "{mode} admission_correct={}/{total} noise_hearing={}/3",
            correct[i], noise_triggers[i]
        );
        delays[i].report(mode);
    }
    assert!(failures.is_empty(), "model misses: {failures:?}");
}

#[test]
#[ignore = "requires DIAL_TURN_FIXTURES and provisioned DIAL_HOME"]
fn local_turn_recovers_after_invalid_audio() {
    let env = installed();
    let mut detector = turn::Detector::new(&env);
    let abort = AtomicBool::new(false);
    detector.prewarm();
    assert!(detector.evaluate(&[vec![f32::NAN]], &abort).is_err());
    assert_eq!(
        detector.evaluate(&[fixture(3)], &abort).unwrap(),
        Decision::Complete
    );
    assert_eq!(
        detector.evaluate(&[fixture(11)], &abort).unwrap(),
        Decision::Noise
    );
}

/// The real local models run before each STT call. The recognizer deliberately
/// stalls until the microphone has resumed, then returns an obsolete result.
#[cfg(unix)]
#[test]
#[ignore = "requires DIAL_TURN_FIXTURES and provisioned DIAL_HOME"]
fn local_turn_delayed_stt() {
    use crate::config::voice::SttBackendChoice;
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let mut env = installed();
    let stt = &mut env.voice.stt;
    let program = dir.path().join("recognizer");
    let signal = dir.path().join("started");
    std::fs::write(&program, "#!/bin/sh\nif test ! -s \"$2\"; then echo first > \"$2\"; sleep 1; echo stale; else test $(wc -c < \"$4\") -gt 70000 || exit 1; echo merged; fi\n").unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    stt.enabled = true;
    stt.backend = SttBackendChoice::WhisperCpp;
    stt.whisper_cpp_program = program;
    stt.whisper_cpp_model = Some(signal.clone());
    // An empty model file marks the first decode for the simulated recognizer.
    std::fs::write(&signal, []).unwrap();
    let audio = dir.path().join("speech");
    let pcm: Vec<_> = [silence(600), fixture(3), silence(2400)]
        .concat()
        .into_iter()
        .flat_map(|x| ((x * 32767.) as i16).to_le_bytes())
        .collect();
    std::fs::write(&audio, pcm).unwrap();
    stt.capture = CaptureChoice::Command;
    stt.capture_command = vec![
        "/bin/sh".into(),
        "-c".into(),
        "cat \"$1\"; while [ ! -s \"$2\" ]; do kill -0 \"$PPID\" 2>/dev/null || exit 0; sleep .02; done; cat \"$1\"; exec sleep 30".into(),
        "mic".into(),
        audio.display().to_string(),
        signal.display().to_string(),
    ];
    let (tx, rx) = mpsc::channel();
    let started = Instant::now();
    let listener = Listener::start(
        &env,
        Arc::default(),
        Arc::new(move |event| {
            if let ListenEvent::Transcript { id, text } = event {
                let _ = tx.send((id, text));
            }
        }),
    )
    .unwrap();
    let result = rx.recv_timeout(Duration::from_secs(10)).unwrap();
    println!("delayed: {:?}", started.elapsed());
    assert_eq!(result, (1, Ok("merged".into())));
    listener.stop();
    assert!(rx.try_recv().is_err());
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "requires DIAL_TURN_FIXTURES and managed MLX Whisper and turn models"]
fn local_turn_streams_mlx_before_capture_finishes() {
    use crate::config::voice::SttBackendChoice;
    let mut env = installed();
    let dir = tempfile::tempdir().unwrap();
    let audio = dir.path().join("speech");
    let ready = dir.path().join("ready");
    let pcm: Vec<_> = [silence(600), fixture(3)]
        .concat()
        .into_iter()
        .flat_map(|x| ((x * 32767.) as i16).to_le_bytes())
        .collect();
    std::fs::write(&audio, pcm).unwrap();
    let cfg = &mut env.voice.stt;
    cfg.enabled = true;
    cfg.backend = SttBackendChoice::MlxWhisper;
    cfg.capture = CaptureChoice::Command;
    // Hold back the last word until the listener has delivered a draft.
    cfg.capture_command = vec![
        "/bin/sh".into(), "-c".into(),
        "sleep 1; dd if=\"$1\" bs=38200 count=1 2>/dev/null; while [ ! -f \"$2\" ]; do kill -0 \"$PPID\" 2>/dev/null || exit 0; sleep .02; done; dd if=\"$1\" bs=38200 skip=1 2>/dev/null; dd if=/dev/zero bs=32000 count=2 2>/dev/null; exec sleep 30".into(),
        "mic".into(), audio.display().to_string(), ready.display().to_string(),
    ];
    let backend = stt::resolve_backend(&env).unwrap();
    let stream = stt::Stream::new(&env, backend);
    assert!(stream.resident());
    let abort = Arc::default();
    for (id, n, expected) in [
        (1, 3, "Please open the window."),
        (2, 4, "What time is it?"),
    ] {
        let samples = fixture(n);
        let started = Instant::now();
        assert_eq!(
            stream.preview(id, samples.clone(), &abort).unwrap(),
            expected
        );
        let decoded = started.elapsed();
        assert_eq!(stream.finish(id, &samples, &abort).unwrap(), expected);
        println!(
            "MLX {id}: decode {decoded:?}, exact final {:?}",
            started.elapsed() - decoded
        );
    }
    drop(stream);
    let (tx, rx) = mpsc::channel();
    let started = Instant::now();
    let listener = Listener::start_preview(
        &env,
        Arc::default(),
        Arc::new(move |event| {
            if matches!(
                event,
                ListenEvent::Preview { .. } | ListenEvent::Transcript { .. }
            ) {
                let _ = tx.send(event);
            }
        }),
    )
    .unwrap();
    let expected = "Please open the window.";
    let recv = || rx.recv_timeout(Duration::from_secs(10)).unwrap();
    let ListenEvent::Preview { id: 1, text, .. } = recv() else {
        panic!("expected a draft before the last word");
    };
    let first_draft = started.elapsed();
    assert!(
        text.starts_with("Please open") && !text.contains("window"),
        "{text}"
    );
    let resumed = Instant::now();
    std::fs::write(ready, []).unwrap();
    assert_eq!(
        recv(),
        ListenEvent::Transcript {
            id: 1,
            text: Ok(expected.into())
        }
    );
    println!(
        "MLX launch_to_draft_ms={} resume_to_final_ms={}",
        first_draft.as_millis(),
        resumed.elapsed().as_millis()
    );
    listener.stop();
}
