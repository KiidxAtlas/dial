use super::*;

#[test]
fn only_windows_builds_explain_their_runtime_requirements() {
    for (platform, note, hint) in [
        (Some("win32-arm64"), true, true),
        (Some("win32-x64"), false, true),
        (Some("linux-arm64"), false, false),
        (Some("darwin-arm64"), false, false),
        (Some("linux-x64-musl"), false, false),
        (None, false, false),
    ] {
        let note_text = note_for(platform);
        assert_eq!(note_text.is_some(), note, "{platform:?}");
        if let Some(text) = note_text {
            assert!(text.contains("x64 emulation"), "{text}");
        }
        assert_eq!(hint_for(platform).is_some(), hint, "{platform:?}");
    }
}
