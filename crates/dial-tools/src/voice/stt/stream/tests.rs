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
        python: Some("unused".into()),
        glossary: None,
        state: Mutex::new(State {
            process: Some(process),
            ..State::default()
        }),
    }
}

#[cfg(unix)]
#[test]
fn idle_release_skips_busy_recognition_then_drops_model_and_audio() {
    let stream = fake("exec sleep 30");
    let slot = &stream.state;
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
    let slot = stream.state.lock().unwrap();
    assert!(slot.process.is_none() && slot.draft.is_none());
}

#[cfg(unix)]
#[test]
fn cli_consumes_exact_draft_once_without_restarting_process() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("recognizer");
    std::fs::write(&program, "#!/bin/sh\necho decoded\n").unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let stream = Stream::new(
        &VoiceEnv::default(),
        SttBackend::WhisperCpp {
            program: program.clone(),
            model: "unused".into(),
        },
    );
    let abort = Arc::default();
    let audio = vec![0.1, 0.2];
    assert_eq!(stream.preview(1, audio.clone(), &abort).unwrap(), "decoded");
    std::fs::remove_file(program).unwrap();
    assert_eq!(stream.finish(1, &audio, &abort).unwrap(), "decoded");
    assert!(stream.finish(1, &audio, &abort).is_err());
}

#[test]
fn glossary_accepts_only_bounded_named_identifier_lists() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("voice/vocabulary");
    std::fs::create_dir_all(&base).unwrap();
    let file = base.join("demo.txt");
    std::fs::write(&file, "FooBar\r\nC++\ncrate_name\n").unwrap();
    assert_eq!(
        glossary(dir.path(), "demo").unwrap(),
        "FooBar, C++, crate_name"
    );
    std::fs::write(base.parent().unwrap().join("other.txt"), "outside").unwrap();
    assert!(glossary(dir.path(), "../other").is_none());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&file, base.join("link.txt")).unwrap();
        assert!(glossary(dir.path(), "link").is_none());
    }
    for bad in [
        "bad word".into(),
        "foo\n--flag".into(),
        "X".repeat(49),
        "X\n".repeat(33),
        "X".to_owned() + &" ".repeat(1024),
    ] {
        std::fs::write(&file, bad).unwrap();
        assert!(glossary(dir.path(), "demo").is_none());
    }
}

#[cfg(unix)]
#[test]
fn incremental_audio_requires_same_turn_and_unchanged_prefix() {
    let stream = fake(
        r#"
        for id in 1 2 3 4; do
            read -r request || exit 1
            case "$request" in
                *'"prefix":1,'*|*'"prefix":1}'*) result=delta ;;
                *'"prefix":0,'*|*'"prefix":0}'*) result=full ;;
                *) exit 1 ;;
            esac
            printf '{"id":%s,"result":"%s"}\n' "$id" "$result"
        done
    "#,
    );
    let abort = Arc::default();
    for (turn, audio, expected) in [
        (1, vec![0.1], "full"),
        (1, vec![0.1, 0.2], "delta"),
        (2, vec![0.1, 0.2, 0.3], "full"),
        (2, vec![0.4, 0.2, 0.3, 0.4], "full"),
    ] {
        assert_eq!(stream.preview(turn, audio, &abort).unwrap(), expected);
    }
}

#[cfg(unix)]
#[test]
fn failed_final_replays_offline_with_glossary_on_stdin_only() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let python = dir.path().join("python");
    std::fs::write(&python, r#"#!/bin/sh
        test "$HF_HUB_OFFLINE" = 1 || exit 1
        case "$*" in *PrivateTerm*) exit 1 ;; esac
        read -r request || exit 1
        case "$request" in *'"glossary":"PrivateTerm"'*) echo '{"id":1,"result":"ok"}' ;; *) exit 1 ;; esac
    "#).unwrap();
    std::fs::set_permissions(&python, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut stream = fake("read -r request; exit 1");
    stream.python = Some(python);
    stream.glossary = Some("PrivateTerm".into());
    assert_eq!(stream.finish(1, &[0.1], &Arc::default()).unwrap(), "ok");
}
