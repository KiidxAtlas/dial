use super::wake_status;

#[test]
fn wake_status_requires_an_open_microphone() {
    let mut voice = crate::voice::Voice::default();
    voice.start_with_wake_word(None, true).unwrap();
    voice.started(Ok(&serde_json::json!({"listening":true})));
    assert_eq!(wake_status(&voice), "Waiting for microphone…");
    voice.listening_changed(true, None, None);
    assert_eq!(wake_status(&voice), "Wake word standby · say “Hey Dial”");
    voice.wake_changed(true);
    assert_eq!(wake_status(&voice), "Listening for your request…");
    voice.listening_changed(false, Some("error"), Some("permission denied"));
    assert_eq!(wake_status(&voice), "Microphone unavailable");
}

#[test]
fn ptt_does_not_adopt_other_voice_or_start_after_early_release() {
    let mut tab = super::Tab::new(super::Model::starting(), None);
    let mut owner = super::Voice::default();
    owner.press(&mut tab, 1).unwrap();
    owner.release(Some(&mut tab), 1, false).unwrap();
    assert!(!owner.retains_tab());
    for wake in [false, true] {
        tab.model.voice.start_with_wake_word(None, wake).unwrap();
        assert!(owner.press(&mut tab, 1).is_err());
        owner.release(Some(&mut tab), 1, true).unwrap();
        assert!(tab.model.voice.active());
        tab.model.voice.reset();
    }
}
