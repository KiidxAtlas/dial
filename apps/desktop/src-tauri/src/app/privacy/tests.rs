use super::*;
use serde_json::json;

#[test]
fn pause_survives_repeat_requests_until_explicit_resume() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("private/capture.paused");
    for paused in [true, true, false, false] {
        set_marker(&path, paused).unwrap();
        assert_eq!(path.exists(), paused);
    }
}

#[test]
fn require_confirmation_not_just_an_inactive_preference() {
    for (value, confirmed) in [
        (json!({"enabled":false,"recording":false}), false),
        (json!({"capture_paused":true,"recording":true}), false),
        (
            json!({"capture_paused":true,"recording":false,"enabled":true}),
            true,
        ),
    ] {
        assert_eq!(Check::Replay.confirmed(&value, true), confirmed);
    }
    let mic = Check::Voice { listening: true };
    assert!(!mic.confirmed(&json!({"live":false,"stopped":true}), true));
    assert!(mic.confirmed(&json!({"live":false,"capture_released":true}), true));
}
