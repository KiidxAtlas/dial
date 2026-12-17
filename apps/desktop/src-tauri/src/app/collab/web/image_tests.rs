use crate::app::VoiceImageInput;
use serde_json::json;

#[test]
fn widget_frames_require_one_safe_utterance_on_an_update() {
    let decode = |id| {
        serde_json::from_value::<VoiceImageInput>(json!({"id":"a","data":"x","utteranceId":id}))
    };
    for id in [
        json!(null),
        json!(0),
        json!(-1),
        json!(1.5),
        json!("1"),
        json!(1u64 << 53),
    ] {
        assert!(decode(id).is_err());
    }
    let frame = decode(json!(7)).unwrap();
    let frame_only = std::slice::from_ref(&frame);
    assert_eq!(super::image_utterance(frame_only, true).unwrap(), Some(7));
    assert!(super::image_utterance(frame_only, false).is_err());
    let plain = serde_json::from_value(json!({"id":"b","data":"x"})).unwrap();
    assert_eq!(
        super::image_utterance(std::slice::from_ref(&plain), false).unwrap(),
        None
    );
    assert!(super::image_utterance(&[plain, frame], true).is_err());
}

#[test]
fn live_key_is_a_single_revision_not_replayed_on_reconnect_or_close() {
    use super::{Companion, LIVE_KEY};
    assert!(
        LIVE_KEY
            .parse::<tauri_plugin_global_shortcut::Shortcut>()
            .is_ok()
    );
    let mut widget = Companion::default();
    widget.reset(Some("project"));
    assert!(widget.live_key_event().is_none());
    widget.view.global_live_key = true;
    let before = widget.view.revision;
    let edge = widget.live_key_event().unwrap();
    assert_eq!(edge.revision, before + 1);
    assert_eq!(edge.generation, widget.view.generation);
    assert_eq!(json!(edge)["toggleLive"], true);
    assert!(json!(widget.view).get("toggleLive").is_none());
    widget.reset(Some("other"));
    assert_ne!(widget.live_key_event().unwrap().generation, edge.generation);
    widget.reset(None);
    assert!(widget.live_key_event().is_none());
}

#[test]
fn screen_comparison_requires_a_current_unpaused_expanded_widget() {
    let mut widget = super::Companion::default();
    widget.reset(Some("project"));
    let generation = widget.view.generation.unwrap();
    assert!(widget.screen_change_owner(generation).is_err());
    widget.view.expanded = true;
    assert_eq!(widget.screen_change_owner(generation).unwrap(), "project");
    widget.set_capture_paused(true);
    assert!(widget.screen_change_owner(generation).is_err());
    widget.set_capture_paused(false);
    widget.reset(Some("project"));
    widget.view.expanded = true;
    assert!(widget.screen_change_owner(generation).is_err());
}

#[test]
fn screen_frames_require_bounded_raw_jpeg_base64() {
    let limit = "/9j/".repeat(480 * 1024 / 4);
    assert!(super::check_screen_frame(&limit).is_ok());
    let oversized = format!("{limit}AAAA");
    for bad in [
        "",
        "AAAA",
        "data:image/jpeg;base64,/9j/",
        "/9j/!!!!",
        &oversized,
    ] {
        assert!(super::check_screen_frame(bad).is_err());
    }
}

#[test]
fn ptt_requires_an_expanded_current_widget_and_resets_on_switch() {
    assert!(
        super::ptt::KEY
            .parse::<tauri_plugin_global_shortcut::Shortcut>()
            .is_ok()
    );
    let mut widget = super::Companion::default();
    widget.reset(Some("project"));
    let generation = widget.view.generation.unwrap();
    assert!(widget.ptt_owner(generation).is_err());
    widget.view.expanded = true;
    assert_eq!(widget.ptt_owner(generation).unwrap(), "project");
    widget.set_capture_paused(true);
    assert!(widget.ptt_owner(generation).is_err());
    widget.view.ptt_armed = true;
    widget.view.ptt_held = true;
    widget.reset(Some("project"));
    assert!(!widget.view.ptt_armed && !widget.view.ptt_held);
    assert!(widget.ptt_owner(generation).is_err());
}
