use super::resized_frame;
use objc2_foundation::{NSPoint, NSRect, NSSize};

const PILL: NSSize = NSSize::new(396.0, 122.0);
const EXPANDED: NSSize = NSSize::new(396.0, 448.0);

#[test]
fn resize_round_trip_keeps_the_dragged_top_left_corner() {
    let pill = NSRect::new(NSPoint::new(-430.0, 650.0), PILL);
    let expanded = resized_frame(pill, EXPANDED, Some(24.0));
    assert_eq!(expanded, NSRect::new(NSPoint::new(-430.0, 324.0), EXPANDED));
    assert_eq!(resized_frame(expanded, PILL, Some(24.0)), pill);
}

#[test]
fn expansion_shifts_up_if_needed_to_fit_the_current_display() {
    let pill = NSRect::new(NSPoint::new(150.0, -800.0), PILL);
    let expanded = resized_frame(pill, EXPANDED, Some(-1000.0));
    assert_eq!(
        expanded,
        NSRect::new(NSPoint::new(150.0, -1000.0), EXPANDED)
    );
}
