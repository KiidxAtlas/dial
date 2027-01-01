use image::{Rgba, RgbaImage};

use super::{compare_frames, fingerprint};

#[test]
fn identical_and_jittered_frames_report_no_change() {
    let before = RgbaImage::from_pixel(64, 64, Rgba([100, 120, 140, 255]));
    let mut after = before.clone();
    // 2-unit channel jitter is within tolerance.
    after.put_pixel(10, 10, Rgba([102, 119, 142, 255]));
    let diff = compare_frames(&before, &after);
    assert!(!diff.changed);
    assert_eq!(diff.change_ratio, 0.0);
    assert!(diff.changed_region.is_none());
    assert_eq!(fingerprint(&before), fingerprint(&before.clone()));
}

#[test]
fn localized_change_reports_ratio_and_bounding_box() {
    let before = RgbaImage::from_pixel(100, 100, Rgba([20, 20, 20, 255]));
    let mut after = before.clone();
    for y in 20..30 {
        for x in 40..60 {
            after.put_pixel(x, y, Rgba([240, 240, 240, 255]));
        }
    }
    let diff = compare_frames(&before, &after);
    assert!(diff.changed);
    // 20 * 10 = 200 pixels out of 10,000 = 0.02
    assert!((diff.change_ratio - 0.02).abs() < 1e-6);
    let region = diff.changed_region.expect("changed region present");
    assert_eq!(region.x, 40.0);
    assert_eq!(region.y, 20.0);
    assert_eq!(region.width, 20.0);
    assert_eq!(region.height, 10.0);
    assert_ne!(fingerprint(&before), diff.fingerprint);
}

#[test]
fn resized_frames_report_full_change() {
    let before = RgbaImage::from_pixel(50, 50, Rgba([0, 0, 0, 255]));
    let after = RgbaImage::from_pixel(80, 60, Rgba([0, 0, 0, 255]));
    let diff = compare_frames(&before, &after);
    assert!(diff.changed);
    assert_eq!(diff.change_ratio, 1.0);
    let region = diff.changed_region.expect("full region on resize");
    assert_eq!(region.width, 80.0);
    assert_eq!(region.height, 60.0);
}
