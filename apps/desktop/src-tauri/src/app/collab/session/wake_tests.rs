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
