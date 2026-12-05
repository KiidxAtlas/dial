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
fn only_the_first_sentence_is_emitted_before_the_reply_settles() {
    let mut reply = FirstSentence::new(55);
    assert_eq!(reply.push("Dr. Li checked v1."), None);
    assert_eq!(
        reply.push("2. Café! And"),
        Some("Dr. Li checked v1.2.".into())
    );
    assert_eq!(reply.push(" done.\n```collab\n{}\n```"), None);
    assert_eq!(
        reply.tail("Dr. Li checked v1.2. Café! And done.\nTail"),
        Some((" Café! And done.\nTail", 35))
    );
    assert_eq!(reply.tail("Replaced reply."), None);

    let mut bounded = FirstSentence::new(4);
    assert_eq!(bounded.push("ééééé!"), None);
    let mut markup = FirstSentence::new(100);
    assert_eq!(markup.push("A [link](https://example.com). "), None);
    assert_eq!(markup.push("Next sentence. "), None);
}

#[test]
fn settled_text_splits_at_most_once() {
    assert_eq!(
        split_clips("Dr. Li checked. Café! And done."),
        ("Dr. Li checked.", Some("Café! And done."))
    );
    assert_eq!(split_clips("One sentence."), ("One sentence.", None));
    assert_eq!(split_clips("No punctuation"), ("No punctuation", None));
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
