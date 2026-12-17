use super::*;
#[test]
fn safe_backend_args_keep_text_off_argv() {
    let env = VoiceEnv::default();
    let say = command(&TtsBackend::Say("say".into()), &env, Path::new("out.aiff")).unwrap();
    assert_eq!(
        say.arg_strings(),
        ["-f", "-", "-o", "out.aiff", "-r", "200"]
    );
    assert!(!say.arg_strings().iter().any(|a| a.contains("text")));
}

#[test]
fn autodetected_ffplay_exits_after_each_file_clip() {
    let audio = Path::new("a clip.wav");
    let autodetected = file_player(&[], audio, 100, |name| {
        (name == "ffplay").then(|| name.into())
    });
    assert_eq!(
        autodetected.unwrap().arg_strings(),
        ["-nodisp", "-autoexit", "a clip.wav"]
    );
}

#[test]
fn speech_volume_reaches_the_autodetected_player_only() {
    let audio = Path::new("a clip.wav");
    let player = |name: &'static str, volume| {
        file_player(&[], audio, volume, move |found| {
            (found == name).then(|| found.into())
        })
        .unwrap()
        .arg_strings()
    };
    assert_eq!(player("afplay", 40), ["-v", "0.4", "a clip.wav"]);
    assert_eq!(player("afplay", 100), ["a clip.wav"]);
    assert_eq!(player("paplay", 50), ["--volume=32768", "a clip.wav"]);
    assert_eq!(player("pw-play", 25), ["--volume=0.25", "a clip.wav"]);
    assert_eq!(
        player("ffplay", 0),
        ["-nodisp", "-autoexit", "-volume", "0", "a clip.wav"]
    );
    assert_eq!(player("aplay", 30), ["a clip.wav"]);

    let custom = ["afplay".into()];
    let configured = file_player(&custom, audio, 30, |_| {
        panic!("custom player takes precedence")
    });
    assert_eq!(configured.unwrap().arg_strings(), ["a clip.wav"]);
}

#[test]
fn configured_ffplay_exits_after_each_file_clip() {
    let audio = Path::new("a clip.wav");
    for program in ["ffplay", "/opt/bin/ffplay", "C:/tools/ffplay.exe"] {
        let custom = [program.into(), "-volume".into(), "30".into()];
        let configured = file_player(&custom, audio, 100, |_| {
            panic!("custom player takes precedence")
        });
        let configured = configured.unwrap();
        assert_eq!(configured.program, Path::new(program));
        assert_eq!(
            configured.arg_strings(),
            ["-autoexit", "-volume", "30", "a clip.wav"]
        );
    }

    let custom = ["player-wrapper".into(), "--volume".into(), "30".into()];
    let configured = file_player(&custom, audio, 100, |_| {
        panic!("custom player takes precedence")
    });
    assert_eq!(
        configured.unwrap().arg_strings(),
        ["--volume", "30", "a clip.wav"]
    );
}

#[cfg(unix)]
#[test]
fn automatic_player_retries_only_when_nothing_started() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("gone");
    for (first, expected) in [
        (missing.as_path(), true),
        (Path::new("/usr/bin/false"), false),
    ] {
        let mut fallback = false;
        let result = play_with_player(
            &[],
            Path::new("clip.wav"),
            100,
            &AtomicBool::new(false),
            |name| {
                if name == "afplay" {
                    Some(first.into())
                } else {
                    fallback = true;
                    Some("/usr/bin/true".into())
                }
            },
        );
        assert_eq!(result.is_ok(), expected);
        assert_eq!(fallback, expected);
    }
    assert!(
        play_with_player(
            &[missing.display().to_string()],
            Path::new("clip.wav"),
            100,
            &AtomicBool::new(false),
            |_| panic!("explicit player must not fall back")
        )
        .is_err()
    );
}
