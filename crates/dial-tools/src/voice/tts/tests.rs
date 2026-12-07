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
    let autodetected = file_player(&[], audio, |name| (name == "ffplay").then(|| name.into()));
    assert_eq!(
        autodetected.unwrap().arg_strings(),
        ["-nodisp", "-autoexit", "a clip.wav"]
    );
}

#[test]
fn configured_ffplay_exits_after_each_file_clip() {
    let audio = Path::new("a clip.wav");
    for program in ["ffplay", "/opt/bin/ffplay", "C:/tools/ffplay.exe"] {
        let custom = [program.into(), "-volume".into(), "30".into()];
        let configured = file_player(&custom, audio, |_| panic!("custom player takes precedence"));
        let configured = configured.unwrap();
        assert_eq!(configured.program, Path::new(program));
        assert_eq!(
            configured.arg_strings(),
            ["-autoexit", "-volume", "30", "a clip.wav"]
        );
    }

    let custom = ["player-wrapper".into(), "--volume".into(), "30".into()];
    let configured = file_player(&custom, audio, |_| panic!("custom player takes precedence"));
    assert_eq!(
        configured.unwrap().arg_strings(),
        ["--volume", "30", "a clip.wav"]
    );
}
