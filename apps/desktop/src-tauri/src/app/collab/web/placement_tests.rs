use super::*;

#[test]
fn folded_and_expanded_drags_round_trip_on_offset_displays() {
    let area = Some(LogicalRect {
        position: LogicalPosition::new(-800.0, 32.0),
        size: LogicalSize::new(800.0, 600.0),
    });
    let mut placement = Placement::default();
    for pill in [
        (-144.0, 52.0),
        (-800.0, 592.0),
        (-124.0, 592.0),
        (-602.0, 406.0),
    ] {
        let pill = LogicalPosition::from(pill);
        let panel = placement.reposition(pill, area, true);
        assert!((-800.0..=-420.0).contains(&panel.x));
        assert!((32.0..=184.0).contains(&panel.y));
        assert_eq!(placement.reposition(panel, area, true), panel);
        assert_eq!(placement.reposition(panel, area, false), pill);
        assert_eq!(placement.reposition(pill, area, false), pill);
        assert_eq!(placement.reposition(pill, area, true), panel);
        let dragged = LogicalPosition::new(-520.0, 85.0);
        let folded = placement.reposition(dragged, area, false);
        assert_eq!(placement.reposition(folded, area, true), dragged);
        assert_eq!(placement.reposition(dragged, area, false), folded);
    }
}
