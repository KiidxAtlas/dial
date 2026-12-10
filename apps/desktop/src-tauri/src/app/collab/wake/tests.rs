use super::*;
use crate::app::collab::{Prefs, prefs_path};

#[test]
fn wake_opt_in_survives_reload_without_changing_other_companion_preferences() {
    let home = tempfile::tempdir().unwrap();
    let home = Some(home.path());
    let path = prefs_path(&crate::launcher::app_dir(home).unwrap());
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    // A Desktop version without wake word wrote just these two fields.
    std::fs::write(path, br#"{"speakReplies":true,"collapsed":true}"#).unwrap();
    assert!(!load_prefs(home).wake_word);
    for enabled in [true, false] {
        set(home, enabled).unwrap();
        assert_eq!(
            load_prefs(home),
            Prefs {
                speak_replies: true,
                collapsed: true,
                wake_word: enabled,
            },
        );
    }
}

#[test]
fn handoff_requires_an_explicit_recorder_release() {
    use serde_json::json;
    assert!(confirm_release(Err("timed out".into())).is_err());
    assert!(confirm_release(Err("stop refused".into())).is_err());
    assert!(confirm_release(Ok(json!({"live":false,"stopped":true}))).is_err());
    assert!(
        confirm_release(Ok(
            json!({"live":false,"stopped":true,"capture_released":false})
        ))
        .is_err()
    );
    assert!(
        confirm_release(Ok(
            json!({"live":false,"stopped":true,"capture_released":true})
        ))
        .is_ok()
    );
}
