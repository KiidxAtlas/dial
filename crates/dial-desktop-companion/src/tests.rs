#[test]
fn cancelled_capture_does_not_open_the_picker_and_has_a_distinct_identity() {
    let first = super::CaptureRequest::with_mode(super::CaptureMode::Region);
    assert!(first.same(&first.clone()));
    first.cancel();
    assert_eq!(first.run(), Ok(None));
    assert!(!first.same(&super::CaptureRequest::with_mode(
        super::CaptureMode::Region
    )));
}
