#[test]
fn cancelled_capture_does_not_open_the_picker_and_has_a_distinct_identity() {
    let first = super::CaptureRequest::with_mode(super::CaptureMode::Region);
    assert_eq!(first.mode(), super::CaptureMode::Region);
    assert!(first.same(&first.clone()));
    first.cancel();
    assert_eq!(first.run(), Ok(None));
    assert!(!first.same(&super::CaptureRequest::with_mode(
        super::CaptureMode::Region
    )));
}

#[test]
fn read_png_file_validates_missing_invalid_and_valid_png() {
    let dir = tempfile::tempdir().expect("tempdir");
    let missing = dir.path().join("missing.png");
    assert_eq!(super::capture::read_png_file(&missing), Ok(None));

    let bad = dir.path().join("bad.png");
    std::fs::write(&bad, b"not a png").expect("write bad");
    assert!(super::capture::read_png_file(&bad).is_err());

    let ok = dir.path().join("ok.png");
    let png_bytes = b"\x89PNG\r\n\x1a\npayload";
    std::fs::write(&ok, png_bytes).expect("write ok");
    assert_eq!(
        super::capture::read_png_file(&ok),
        Ok(Some(png_bytes.to_vec()))
    );
}
