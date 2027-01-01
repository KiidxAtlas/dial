use super::key_window;

#[test]
fn replay_raster_maps_to_the_full_retina_display_and_checks_native_scale() {
    let mut display = super::DesktopDisplay {
        id: "1".into(),
        name: "fixture".into(),
        x: 0,
        y: 0,
        width: 1440,
        height: 900,
        scale: 2.0,
        pixel_x: 0,
        pixel_y: 0,
        pixel_width: 2880,
        pixel_height: 1800,
        is_primary: true,
    };
    let capture = super::screen_capture_kit::Captured {
        image: image::RgbaImage::new(1600, 1000),
        native_size: (2880, 1800),
        bounds: super::capture_bounds(0, 0, 1440, 900),
    };
    let raster = super::captured_display(display.clone(), &capture).unwrap();
    let mut geometry = super::FrameGeometry::for_displays(&[raster]);
    geometry
        .record_layout(std::slice::from_ref(&display))
        .unwrap();
    assert_eq!(geometry.dimensions(), (1600, 1000));
    assert_eq!(
        geometry.map_point(800.0, 500.0, None).unwrap(),
        (720.0, 450.0)
    );
    display.scale = 1.0;
    assert!(geometry.record_layout(&[display]).is_err());
}

#[test]
fn computer_key_window_is_the_accessibility_focused_window_not_the_frontmost() {
    assert_eq!(key_window(&[41, 42, 43], Some(42)), Some(42));
}

#[test]
fn computer_key_window_falls_back_to_the_frontmost_window_without_accessibility() {
    assert_eq!(key_window(&[41, 42], None), Some(41));
    assert_eq!(key_window(&[], None), None);
}

#[test]
fn computer_key_window_marks_nothing_when_the_focused_window_is_not_listed() {
    assert_eq!(key_window(&[41, 42], Some(99)), None);
}

fn metadata(count: u32) -> impl Iterator<Item = (u32, super::DesktopWindow)> {
    (1..=count).map(|id| {
        (
            id,
            super::DesktopWindow {
                id: id.to_string(),
                title: String::new(),
                app: "fixture".into(),
                pid: Some(1),
                x: 0,
                y: 0,
                width: 100,
                height: 100,
                focused: false,
            },
        )
    })
}

#[test]
fn computer_window_listing_reports_actual_truncation_not_just_a_full_page() {
    for count in [0, 47, 48, 49, 60] {
        let (listing, active) = super::collect_windows(metadata(count), None, Some(1), None);
        assert_eq!(
            listing.windows.len(),
            (count as usize).min(super::MAX_LISTED_WINDOWS)
        );
        assert_eq!(listing.truncated, count > 48);
        assert_eq!(listing.limit, Some(48));
        assert_eq!(active.len(), listing.windows.len());
    }
}

#[test]
fn computer_explicit_window_lookup_bypasses_discovery_cap_and_rejects_other_ids() {
    let (listing, _) = super::collect_windows(metadata(60), Some(60), None, None);
    assert_eq!(listing.windows.len(), 1);
    assert_eq!(listing.windows[0].id, "60");
    assert!(!listing.truncated);
    assert_eq!(listing.limit, None);
    let (missing, _) = super::collect_windows(metadata(60), Some(61), None, None);
    assert!(missing.windows.is_empty());
}

#[test]
fn computer_window_listing_hides_untitled_auxiliary_siblings_of_titled_apps() {
    let make = |id: u32, pid: u32, app: &str, title: &str| {
        (
            id,
            super::DesktopWindow {
                id: id.to_string(),
                title: title.into(),
                app: app.into(),
                pid: Some(pid),
                x: 0,
                y: 0,
                width: 800,
                height: 600,
                focused: false,
            },
        )
    };
    let entries = vec![
        make(50051, 100, "Brave Browser", "GitHub"),
        make(50052, 100, "Brave Browser", ""),
        make(50053, 100, "Brave Browser", ""),
        make(60001, 200, "Dial", "Dial"),
        make(60002, 200, "Dial", ""),
        // App with only untitled windows (e.g. without Screen Recording) stays visible.
        make(70001, 300, "OtherApp", ""),
    ];
    let (listing, _) = super::collect_windows(entries.clone(), None, Some(100), None);
    let ids: Vec<&str> = listing.windows.iter().map(|w| w.id.as_str()).collect();
    assert_eq!(ids, vec!["50051", "60001", "70001"]);

    // A focused untitled window is preserved.
    let (with_focused, _) = super::collect_windows(entries.clone(), None, Some(100), Some(50052));
    let focused_ids: Vec<&str> = with_focused.windows.iter().map(|w| w.id.as_str()).collect();
    assert_eq!(focused_ids, vec!["50051", "50052", "60001", "70001"]);

    // Explicit target lookup still finds an untitled window by ID.
    let (explicit, _) = super::collect_windows(entries, Some(50052), Some(100), None);
    assert_eq!(explicit.windows.len(), 1);
    assert_eq!(explicit.windows[0].id, "50052");
}

/// Each desktop session lists displays on its own worker thread, so listing must not touch
/// `AppKit` objects that are only safe on the main thread. A violation corrupts memory and kills
/// this process instead of failing an assertion.
#[test]
fn displays_can_be_listed_from_many_worker_threads_at_once() {
    let start = std::sync::Barrier::new(8);
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                start.wait();
                for _ in 0..50 {
                    // A machine without a display reports an error, which is fine here.
                    if let Ok(displays) = super::list_displays() {
                        assert!(displays.iter().all(|display| !display.name.is_empty()));
                    }
                }
            });
        }
    });
}
