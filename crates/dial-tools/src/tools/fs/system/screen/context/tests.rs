use super::*;
use std::time::SystemTime;

#[test]
fn focus_metadata_is_bounded_single_line_and_does_not_invent_missing_labels() {
    let long_title = "界".repeat(LABEL_CHARS + 10);
    let focus = FocusContext::new(
        Some(" Browser \r\n \u{202e}View\u{001b} "),
        Some(&long_title),
        Some(" \n\t"),
    );
    let recorded = serde_json::to_value(&focus).unwrap();
    assert_eq!(
        recorded,
        serde_json::json!({"app": "Browser View", "title": "界".repeat(LABEL_CHARS)})
    );
    assert_eq!(
        focus.label(),
        Some(format!(
            "app: \"Browser View\"; window: \"{}\"",
            "界".repeat(LABEL_CHARS)
        ))
    );
    assert_eq!(FocusContext::default().label(), None);
}

#[test]
fn replay_ocr_checks_confirmation_controller_and_cancellation_before_provider() {
    let (_dir, workspace) = crate::tools::testkit::workspace();
    let config = crate::config::types::Config::default();
    let mut frame = Frame::encode(SystemTime::UNIX_EPOCH, &image::RgbaImage::new(3, 2)).unwrap();
    // Fail if the code attempts to decode the frame instead of checking the gates first.
    frame.jpeg = Vec::new().into();
    let confirmed = ToolContext {
        workspace: &workspace,
        config: &config,
        confirm: Some(&|_| true),
        mutation_authorizer: None,
    };
    let unconfirmed = ToolContext {
        confirm: Some(&|_| false),
        ..confirmed
    };
    for (ctx, cancelled, expected_error) in [
        (None, false, "authorization"),
        (Some(&unconfirmed), false, "confirmation"),
        (Some(&confirmed), false, "execution-controller"),
        (Some(&confirmed), true, "cancelled"),
    ] {
        let error = ocr(&frame, ctx, &AtomicBool::new(cancelled)).unwrap_err();
        assert!(error.contains(expected_error), "{error}");
    }
}
