use image::{Rgba, RgbaImage};

use super::*;
use crate::computer::desktop::types::DesktopWindow;

fn row(
    ref_: &str,
    role: &str,
    enabled: bool,
    bounds: Option<(f64, f64, f64, f64)>,
    actions: Option<Vec<&str>>,
) -> AxTreeRow {
    AxTreeRow {
        node: AxNode {
            window_id: Some("1".into()),
            ref_: ref_.into(),
            role: role.into(),
            native_role: role.into(),
            title: Some(ref_.into()),
            value: None,
            description: None,
            enabled,
            focused: false,
            selected: None,
            x: bounds.map(|b| b.0),
            y: bounds.map(|b| b.1),
            width: bounds.map(|b| b.2),
            height: bounds.map(|b| b.3),
            actions: actions.map(|a| a.into_iter().map(String::from).collect()),
            child_count: 0,
        },
        depth: 1,
        parent_ref: None,
    }
}

#[test]
fn computer_draw_ax_marks_renders_interactive_boxes_and_skips_containers_or_disabled() {
    let window = DesktopWindow {
        id: "1".into(),
        title: "App".into(),
        app: "App".into(),
        pid: Some(42),
        x: 100,
        y: 50,
        width: 400,
        height: 300,
        focused: true,
    };
    // 2x Retina window screenshot (800x600 px for 400x300 pt).
    let geometry = FrameGeometry::for_window(&window, 800, 600);
    let bg = Rgba([255, 255, 255, 255]);
    let mut image = RgbaImage::from_pixel(800, 600, bg);

    let rows = vec![
        // Interactive button inside window -> should be drawn (maps to 40,60..240,120).
        row("e1", "button", true, Some((120.0, 80.0, 100.0, 30.0)), None),
        // Non-interactive static text with no press action -> skipped.
        row(
            "e2",
            "statictext",
            true,
            Some((120.0, 120.0, 100.0, 20.0)),
            None,
        ),
        // Disabled button -> skipped.
        row(
            "e3",
            "button",
            false,
            Some((120.0, 160.0, 100.0, 30.0)),
            None,
        ),
        // Custom element with AXPress action -> drawn.
        row(
            "e4",
            "group",
            true,
            Some((250.0, 80.0, 80.0, 30.0)),
            Some(vec!["AXPress"]),
        ),
        // Full-window container (>85% of image area) -> skipped.
        row(
            "e5",
            "button",
            true,
            Some((100.0, 50.0, 400.0, 300.0)),
            None,
        ),
        // Tiny 2x2 spacer -> skipped.
        row("e6", "link", true, Some((110.0, 60.0, 2.0, 2.0)), None),
    ];

    let drawn = draw_ax_marks(&mut image, &geometry, &rows);
    assert_eq!(drawn, 2, "expected only e1 and e4 to be annotated");

    // Verify e1's outline pixel at (40, 60) was painted with PALETTE[0].
    assert_eq!(*image.get_pixel(40, 60), PALETTE[0]);
    // Verify e4's outline pixel at (300, 60) was painted with PALETTE[1].
    assert_eq!(*image.get_pixel(300, 60), PALETTE[1]);
    // Verify untouched background remains white.
    assert_eq!(*image.get_pixel(790, 590), bg);
}

#[test]
fn computer_annotate_prioritizes_content_over_top_chrome_and_deduplicates_overlaps() {
    let window = DesktopWindow {
        id: "1".into(),
        title: "Web".into(),
        app: "Browser".into(),
        pid: Some(42),
        x: 0,
        y: 0,
        width: 800,
        height: 600,
        focused: true,
    };
    let geometry = FrameGeometry::for_window(&window, 800, 600);
    let mut image = RgbaImage::from_pixel(800, 600, Rgba([255, 255, 255, 255]));

    // 85 unlabeled links packed into the top chrome bar (y=10) plus 1 main
    // content textfield at y=300 and a duplicate overlapping box for it.
    let mut rows = Vec::new();
    for i in 0..85 {
        let mut r = row(
            &format!("e{}", i + 1),
            "link",
            true,
            Some((
                (i % 20) as f64 * 35.0,
                10.0 + (i / 20) as f64 * 12.0,
                30.0,
                10.0,
            )),
            None,
        );
        r.node.title = None;
        rows.push(r);
    }
    rows.push(row(
        "e900",
        "textfield",
        true,
        Some((100.0, 300.0, 200.0, 32.0)),
        None,
    ));
    // Near-duplicate overlapping box for e900 should be deduplicated.
    rows.push(row(
        "e901",
        "button",
        true,
        Some((101.0, 300.0, 199.0, 32.0)),
        None,
    ));

    let drawn = draw_ax_marks(&mut image, &geometry, &rows);
    assert_eq!(drawn, MAX_MARKS);
    // Main content textfield outline at (100, 300) must have been selected despite appearing last.
    assert_ne!(
        *image.get_pixel(100, 300),
        Rgba([255, 255, 255, 255]),
        "content textfield should beat top-chrome links under MAX_MARKS cap"
    );
}

#[test]
fn computer_annotate_visual_fallback_detects_controls_on_sparse_ax_canvas() {
    let window = DesktopWindow {
        id: "1".into(),
        title: "Canvas".into(),
        app: "CanvasApp".into(),
        pid: Some(42),
        x: 0,
        y: 0,
        width: 400,
        height: 300,
        focused: true,
    };
    let geometry = FrameGeometry::for_window(&window, 400, 300);
    let mut image = RgbaImage::from_pixel(400, 300, Rgba([245, 245, 245, 255]));
    // Paint two crisp high-contrast button rectangles onto the canvas.
    for y in 40..72 {
        for x in 30..130 {
            image.put_pixel(x, y, Rgba([30, 64, 175, 255]));
        }
    }
    for y in 120..152 {
        for x in 200..310 {
            image.put_pixel(x, y, Rgba([22, 101, 52, 255]));
        }
    }

    let regions = annotate_frame(&mut image, &geometry, &[]);
    assert_eq!(regions.len(), 2, "expected 2 visual fallback regions");
    assert_eq!(regions[0].id, "v1");
    assert_eq!(regions[1].id, "v2");
    assert!((regions[0].cx as i32 - 80).abs() <= 8);
    assert!((regions[0].cy as i32 - 56).abs() <= 8);
}
