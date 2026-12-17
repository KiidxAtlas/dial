use super::{Live, Model, Voice};

#[test]
fn only_owned_unresolved_speech_accepts_a_live_frame() {
    let mut model = Model::starting();
    model.live_utterance_images_supported = true;
    model.voice.start(None).unwrap();
    model
        .voice
        .started(Ok(&serde_json::json!({"listening":true})));
    model.voice.listening_changed(true, None, None);
    model.voice.hearing_utterance(7);
    model.voice.hearing_changed(7, true);
    model.voice.heard_level(0.0, false);
    for busy in [false, true] {
        let live = serde_json::to_value(Live::of(&model, busy)).unwrap();
        assert_eq!(live["hearingId"], 7);
        assert_eq!(live["utteranceImages"], true);
    }
    let mut widget = Voice::default();
    assert!(!widget.accepts_image(&model, 7));
    widget.owns_voice = true;
    assert!(widget.accepts_image(&model, 7));
    assert!(!widget.accepts_image(&model, 8));
    model.voice.hearing_changed(7, false);
    assert_eq!(Live::of(&model, false).hearing_id, None);
    assert!(widget.accepts_image(&model, 7));
    model.voice.utterance_resolved(7);
    assert!(!widget.accepts_image(&model, 7));
    model.voice.hearing_changed(8, true);
    model.voice.listening_changed(false, None, None);
    assert!(!widget.accepts_image(&model, 8));
}
