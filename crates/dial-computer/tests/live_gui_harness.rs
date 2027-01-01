//! Opt-in live cross-platform GUI test harness for Dial computer use.
//!
//! Run on a real desktop session (macOS, Windows, or Linux X11/Wayland) with:
//!
//! ```sh
//! cargo test -p dial-computer --test live_gui_harness -- --ignored --nocapture
//! ```
//!
//! All tests in this harness are non-destructive to user apps: they exercise
//! capability discovery, display/window enumeration, full capture, zero-PNG
//! `capture_diff`, Set-of-Mark annotation (including visual fallback), and
//! single-lease native `batch` (`Wait` steps).

use std::time::Instant;

use dial_computer::computer::desktop::{
    DesktopSession,
    types::{AxSnapshotOptions, BatchOptions, BatchStep, CaptureCaps},
};

#[test]
#[ignore = "requires a live desktop session (run with -- --ignored --nocapture)"]
fn live_capabilities_displays_and_windows() {
    let session = DesktopSession::new(None).expect("create DesktopSession");
    let caps = session.capabilities().expect("query capabilities");
    println!(
        "[harness] backend={} display_server={:?} capture={} input={} ax={} bg_input={} takeover={} global_escape={} displays={}",
        caps.backend,
        caps.display_server,
        caps.capture,
        caps.input,
        caps.ax,
        caps.background_window_input,
        caps.takeover,
        caps.global_escape,
        caps.display_count,
    );
    assert_ne!(
        caps.backend, "unavailable",
        "expected an active native desktop backend"
    );

    if caps.capture {
        let displays = session.list_displays().expect("list displays");
        assert!(!displays.is_empty(), "expected at least one active display");
        println!("[harness] discovered {} display(s)", displays.len());
    }

    let snapshot = session.window_snapshot().expect("list window snapshot");
    println!(
        "[harness] discovered {} window(s) (truncated={})",
        snapshot.windows.len(),
        snapshot.truncated
    );
    session.close().expect("close session");
}

#[test]
#[ignore = "requires a live desktop session (run with -- --ignored --nocapture)"]
fn live_capture_and_frame_diff_roundtrip() {
    let session = DesktopSession::new(None).expect("create DesktopSession");
    let caps = session.capabilities().expect("query capabilities");
    if !caps.capture {
        println!(
            "[harness] skipping capture test: capture permission={}",
            caps.capture_permission
        );
        let _ = session.close();
        return;
    }

    let cap_opts = Some(CaptureCaps {
        max_width: Some(1280),
        max_height: Some(896),
    });

    let t0 = Instant::now();
    let first = session
        .capture("desktop".to_string(), cap_opts.clone())
        .expect("first desktop capture");
    let capture_ms = t0.elapsed().as_millis();
    assert!(!first.data.is_empty(), "PNG capture should be non-empty");
    assert!(
        first.fingerprint.is_some(),
        "capture should carry fingerprint"
    );

    let t1 = Instant::now();
    let diff = session
        .capture_diff("desktop".to_string(), cap_opts)
        .expect("capture_diff");
    let diff_ms = t1.elapsed().as_millis();
    println!(
        "[harness] capture={}ms ({}x{}, {} bytes), capture_diff={}ms (changed={}, ratio={:.5})",
        capture_ms,
        first.width,
        first.height,
        first.data.len(),
        diff_ms,
        diff.changed,
        diff.change_ratio,
    );
    assert_eq!(diff.width, first.width);
    assert_eq!(diff.height, first.height);
    session.close().expect("close session");
}

#[test]
#[ignore = "requires a live desktop session (run with -- --ignored --nocapture)"]
fn live_annotate_and_visual_fallback_on_focused_window() {
    let session = DesktopSession::new(None).expect("create DesktopSession");
    let caps = session.capabilities().expect("query capabilities");
    if !caps.capture || !caps.ax {
        println!(
            "[harness] skipping annotate test: capture={} ax={}",
            caps.capture, caps.ax
        );
        let _ = session.close();
        return;
    }

    let windows = session.list_windows().expect("list windows");
    let Some(target) = windows
        .iter()
        .find(|w| w.focused && w.width >= 100 && w.height >= 100)
        .or_else(|| windows.iter().find(|w| w.width >= 100 && w.height >= 100))
    else {
        println!("[harness] no suitable visible window found; skipping");
        let _ = session.close();
        return;
    };

    let t0 = Instant::now();
    let obs = session
        .observe(
            target.id.clone(),
            Some(CaptureCaps {
                max_width: Some(1280),
                max_height: Some(896),
            }),
            Some(AxSnapshotOptions {
                annotate: Some(true),
                ..Default::default()
            }),
        )
        .expect("annotated observe");
    let visual_count = obs
        .accessibility
        .visual_regions
        .as_ref()
        .map_or(0, Vec::len);
    println!(
        "[harness] annotated observe on '{}' ({}) in {}ms: ax_nodes={} visual_fallback_regions={}",
        target.app,
        target.id,
        t0.elapsed().as_millis(),
        obs.accessibility.node_count,
        visual_count,
    );
    assert!(!obs.capture.data.is_empty());
    session.close().expect("close session");
}

#[test]
#[ignore = "requires a live desktop session (run with -- --ignored --nocapture)"]
fn live_native_batch_non_destructive_wait() {
    let session = DesktopSession::new(None).expect("create DesktopSession");
    let caps = session.capabilities().expect("query capabilities");
    if !caps.input {
        println!(
            "[harness] skipping batch test: input permission={}",
            caps.input_permission
        );
        let _ = session.close();
        return;
    }

    let result = session
        .batch(
            "desktop".to_string(),
            vec![BatchStep::Wait { ms: 20 }, BatchStep::Wait { ms: 20 }],
            Some(BatchOptions {
                takeover: Some(false),
                stop_on_dialog: Some(false),
            }),
        )
        .expect("native batch wait");
    assert_eq!(result.completed, 2);
    assert_eq!(result.total, 2);
    assert!(!result.stopped_for_dialog);
    session.close().expect("close session");
}
