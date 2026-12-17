use super::*;

#[test]
fn never_streams_remote_or_custom_recognizers() {
    let env = VoiceEnv::default();
    let remote = Stream::new(&env, SttBackend::OpenAi);
    assert!(!remote.local() && !remote.resident());
    assert!(remote.preview(1, vec![0.1], &Arc::default()).is_err());
    let custom = Stream::new(
        &env,
        SttBackend::MlxWhisper {
            program: "wrapper".into(),
        },
    );
    assert!(!custom.resident());
}

#[cfg(unix)]
fn fake(script: &str) -> Stream {
    let mut cmd = Command::new("/bin/sh");
    cmd.args(["-c", script]);
    let process = JsonProcess::start(cmd, Default::default()).unwrap();
    Stream {
        env: VoiceEnv::default(),
        backend: SttBackend::MlxWhisper {
            program: "unused".into(),
        },
        mlx: Some(Mutex::new(Mlx {
            python: "unused".into(),
            process: Some(process),
            draft: None,
        })),
    }
}

#[cfg(unix)]
#[test]
fn idle_release_skips_busy_recognition_then_drops_model_and_audio() {
    let stream = fake("exec sleep 30");
    let slot = stream.mlx.as_ref().unwrap();
    {
        let mut busy = slot.lock().unwrap();
        busy.draft = Some((1, vec![0.2], "draft".into()));
        stream.release_idle();
        assert!(busy.process.is_some() && busy.draft.is_some());
    }
    stream.release_idle();
    let idle = slot.lock().unwrap();
    assert!(idle.process.is_none() && idle.draft.is_none());
}

#[cfg(unix)]
#[test]
fn reuses_only_an_exact_same_turn_snapshot() {
    let stream = fake(
        r#"
        for id in 1 2 3 4 5; do
            read -r request || exit 1
            printf '{"id":%s,"result":"decode %s"}\n' "$id" "$id"
        done
    "#,
    );
    let abort = Arc::default();
    let audio = vec![0.1, 0.2];
    assert_eq!(
        stream.preview(1, audio.clone(), &abort).unwrap(),
        "decode 1"
    );
    assert_eq!(stream.finish(1, &audio, &abort).unwrap(), "decode 1");
    assert_eq!(
        stream.preview(2, audio.clone(), &abort).unwrap(),
        "decode 2"
    );
    assert_eq!(stream.finish(2, &[0.1, 0.3], &abort).unwrap(), "decode 3");
    assert_eq!(
        stream.preview(3, audio.clone(), &abort).unwrap(),
        "decode 4"
    );
    assert_eq!(stream.finish(4, &audio, &abort).unwrap(), "decode 5");
}

#[cfg(unix)]
#[test]
fn cancel_drops_inflight_recognition() {
    let stream = fake("read -r request; exec sleep 30");
    let abort = Arc::new(AtomicBool::new(false));
    std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(100));
            abort.store(true, Ordering::Release);
        });
        assert!(stream.preview(1, vec![0.1], &abort).is_err());
    });
    let slot = stream.mlx.as_ref().unwrap().lock().unwrap();
    assert!(slot.process.is_none() && slot.draft.is_none());
}
