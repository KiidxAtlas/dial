use super::*;
use std::{fs, net::TcpListener, os::unix::fs::PermissionsExt};

#[test]
fn piper_process_is_reused_and_frames_each_clip() {
    let fixture = tempfile::tempdir().unwrap();
    let program = fixture.path().join("piper");
    let model = fixture.path().join("voice.onnx");
    let wav = crate::voice::wav::encode_pcm16(&[0.25, -0.25], 22050);
    fs::write(&model, &wav).unwrap();
    fs::write(&program, "#!/bin/sh\nset -eu\n[ \"$1\" = --model ] && [ \"$3\" = --output_dir ]\nprintf 'loaded\\n' >> \"$2.loads\"\ni=0\nwhile IFS= read -r line; do\n  i=$((i+1))\n  printf '%s\\n' \"$line\" >> \"$2.lines\"\n  out=\"$4/$i.wav\"\n  cp \"$2\" \"$out\"\n  if [ \"$i\" = 1 ]; then printf '%s\\n' \"$out\"; else printf 'INFO:__main__:Wrote %s\\n' \"$out\" >&2; fi\ndone\n").unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
    let mut env = VoiceEnv::default();
    env.voice.tts.piper_model = Some(model);
    let mut piper = Piper::start(&program, &env).unwrap();
    let cancel = AtomicBool::new(false);
    for (i, clip) in ["First phrase.", "Second phrase.\nThird phrase."]
        .into_iter()
        .enumerate()
    {
        let output = fixture.path().join(format!("out{i}.wav"));
        piper.synthesize(clip, &output, &cancel).unwrap();
        assert_eq!(fs::read(output).unwrap(), wav);
    }
    assert_eq!(
        fs::read_to_string(fixture.path().join("voice.onnx.loads")).unwrap(),
        "loaded\n"
    );
    assert_eq!(
        fs::read_to_string(fixture.path().join("voice.onnx.lines")).unwrap(),
        "First phrase.\nSecond phrase. Third phrase.\n"
    );
}

#[test]
fn dead_warm_piper_restarts_before_playback() {
    let fixture = tempfile::tempdir().unwrap();
    let program = fixture.path().join("piper");
    let model = fixture.path().join("voice.onnx");
    let wav = crate::voice::wav::encode_pcm16(&[0.25, -0.25], 22050);
    fs::write(&model, &wav).unwrap();
    fs::write(
        model.with_added_extension("json"),
        r#"{"audio":{"sample_rate":22050},"phoneme_id_map":{}}"#,
    )
    .unwrap();
    // This worker accepts one request, then exits instead of waiting for another.
    fs::write(
        &program,
        r#"#!/bin/sh
set -eu
read -r line
printf '%s\n' "$line" >> "$2.lines"
cp "$2" "$4/out.wav"
echo "$4/out.wav"
"#,
    )
    .unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
    let mut env = VoiceEnv::default();
    env.voice.tts.backend = TtsBackendChoice::Piper;
    env.voice.tts.piper_program = program;
    env.voice.tts.piper_model = Some(model);
    let worker = std::sync::Mutex::new(None);
    let cancel = Arc::new(AtomicBool::new(false));
    for text in ["One.", "Two."] {
        let audio = synthesize(&env, text, &cancel, Some(&worker)).unwrap();
        let AudioSource::File { path, .. } = &audio.0 else {
            panic!("expected Piper WAV")
        };
        assert_eq!(fs::read(path).unwrap(), wav);
    }
    assert_eq!(
        fs::read_to_string(fixture.path().join("voice.onnx.lines")).unwrap(),
        "One.\nTwo.\n"
    );
}

#[test]
fn openai_pcm_reaches_player_before_eof_and_a_stalled_stream_can_be_stopped() {
    for abort in [false, true] {
        let fixture = tempfile::tempdir().unwrap();
        let played = fixture.path().join("played.pcm");
        let listen = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut env = VoiceEnv {
            user_dir: fixture.path().into(),
            ..VoiceEnv::default()
        };
        env.voice.openai.base_url = format!("http://{}/v1", listen.local_addr().unwrap());
        env.voice.openai.timeout_secs = 5;
        crate::llm::catalog::save_credential(
            &env.user_dir,
            &env.voice.openai.base_url,
            "fixture-token",
        )
        .unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let envelope = PlaybackEnvelope::default();
        let finished = AtomicBool::new(false);
        thread::scope(|scope| {
            let watched = &played;
            let server = scope.spawn(move || {
                let mut connection = crate::tools::testkit::accept(&listen);
                connection.set_read_timeout(Some(Duration::from_secs(6))).unwrap();
                let mut request = BufReader::new(&mut connection);
                let mut line = String::new();
                request.read_line(&mut line).unwrap();
                assert!(line.starts_with("POST /v1/audio/speech "));
                let mut length = 0;
                loop {
                    line.clear();
                    assert_ne!(request.read_line(&mut line).unwrap(), 0);
                    if line == "\r\n" { break; }
                    if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = value.trim().parse().unwrap();
                    }
                }
                let mut content = vec![0; length];
                request.read_exact(&mut content).unwrap();
                let request: serde_json::Value = serde_json::from_slice(&content).unwrap();
                assert_eq!(request["response_format"], "pcm");
                assert_eq!(request["input"], "An early sentence.");
                connection.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n4\r\n\x01\x02\x03\x04\r\n").unwrap();
                let deadline = Instant::now() + Duration::from_secs(3);
                while fs::read(watched).unwrap_or_default() != [1, 2, 3, 4] {
                    assert!(Instant::now() < deadline, "the player waited for HTTP EOF");
                    thread::sleep(POLL);
                }
                if abort {
                    // Keep the HTTP response stalled until the client disconnects.
                    assert_eq!(connection.read(&mut [0u8]).expect("client did not close the stalled response"), 0);
                } else {
                    connection.write_all(b"2\r\n\x05\x06\r\n0\r\n\r\n").unwrap();
                }
            });
            let player = CommandSpec::new("/bin/sh")
                .arg("-c")
                .arg("cat > \"$1\"")
                .arg("player")
                .arg(&played);
            let stream =
                OpenAiStream::request(&env, "An early sentence.", &cancel, player).unwrap();
            // Talk-over (or Stop) cancels the stream once audio has reached the player.
            let monitor = abort.then(|| {
                let cancel = &cancel;
                scope.spawn(move || {
                    let deadline = Instant::now() + Duration::from_secs(3);
                    while fs::read(watched).unwrap_or_default().is_empty() {
                        assert!(Instant::now() < deadline, "no audio reached the player");
                        thread::sleep(POLL);
                    }
                    cancel.store(true, Ordering::SeqCst);
                })
            });
            let result = stream.play(&cancel, Some(&envelope), Duration::ZERO);
            finished.store(true, Ordering::SeqCst);
            assert_eq!(result.is_err(), abort);
            if let Some(monitor) = monitor {
                monitor.join().unwrap();
            }
            server.join().unwrap();
        });
        assert_eq!(
            fs::read(played).unwrap(),
            if abort {
                &[1, 2, 3, 4][..]
            } else {
                &[1, 2, 3, 4, 5, 6][..]
            }
        );
    }
}
