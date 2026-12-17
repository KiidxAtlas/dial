use super::resized_frame;
use objc2_foundation::{NSPoint, NSRect, NSSize};

#[test]
fn resize_round_trip_keeps_the_dragged_top_left_corner() {
    let mut placement = super::Placement::default();
    let pill = NSRect::new(NSPoint::new(-430.0, 650.0), NSSize::new(124.0, 40.0));
    let area = Some(NSRect::new(
        NSPoint::new(-430.0, 24.0),
        NSSize::new(800.0, 900.0),
    ));
    let expanded = resized_frame(&mut placement, pill, true, area);
    assert_eq!(
        expanded,
        NSRect::new(NSPoint::new(-430.0, 242.0), NSSize::new(420.0, 448.0))
    );
    assert_eq!(resized_frame(&mut placement, expanded, false, area), pill);
}

#[test]
fn expansion_shifts_up_if_needed_to_fit_the_current_display() {
    let mut placement = super::Placement::default();
    let pill = NSRect::new(NSPoint::new(450.0, -800.0), NSSize::new(124.0, 40.0));
    let area = Some(NSRect::new(
        NSPoint::new(0.0, -1000.0),
        NSSize::new(800.0, 900.0),
    ));
    let expanded = resized_frame(&mut placement, pill, true, area);
    assert_eq!(
        expanded,
        NSRect::new(NSPoint::new(154.0, -1000.0), NSSize::new(420.0, 448.0))
    );
    assert_eq!(resized_frame(&mut placement, expanded, false, area), pill);
}

#[test]
fn screen_points_use_logical_coordinates_and_require_matching_capture_geometry() {
    let display = NSRect::new(NSPoint::new(-100.0, 0.0), NSSize::new(800.0, 600.0));
    let point = |pixels, x, y| super::point_frame(display, 2.0, pixels, x, y);
    let pixels = (1600, 1200);
    for (x, y, origin) in [
        (0.0, 0.0, NSPoint::new(-120.0, 580.0)),
        (250.0, 750.0, NSPoint::new(80.0, 130.0)),
        (1000.0, 1000.0, NSPoint::new(680.0, -20.0)),
    ] {
        assert_eq!(point(pixels, Some(x), Some(y)).unwrap().origin, origin);
    }
    assert!(point((1200, 1600), Some(100.0), Some(200.0)).is_err());
    for invalid in [None, Some(-1.0), Some(1001.0), Some(f64::NAN)] {
        assert!(point(pixels, invalid, Some(0.0)).is_err());
        assert!(point(pixels, Some(0.0), invalid).is_err());
    }
}
