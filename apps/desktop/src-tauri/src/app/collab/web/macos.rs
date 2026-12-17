//! AppKit presentation for the existing Tauri-owned Companion webview.
//! Called on the UI thread from setup, the widget commands, and the window event loop.

use super::{LABEL, Placement, widget_size};
use objc2_app_kit::{
    NSAutoresizingMaskOptions, NSColor, NSFloatingWindowLevel, NSVisualEffectBlendingMode,
    NSVisualEffectMaterial, NSVisualEffectState, NSVisualEffectView, NSWindowCollectionBehavior,
    NSWindowOrderingMode, NSWindowStyleMask, NSWorkspace,
};
use tauri::{AppHandle, LogicalPosition, LogicalRect, LogicalSize, Manager, WebviewWindow};
use tauri_nspanel::{ManagerExt, PanelHandle, WebviewWindowExt, tauri_panel};

tauri_panel! {
    panel!(DialCompanionPanel {
        config: {
            can_become_key_window: true,
            can_become_main_window: false,
        }
    })
}

pub(super) fn install(app: &AppHandle, window: &WebviewWindow) -> tauri::Result<()> {
    let mtm = MainThreadMarker::new().expect("Companion installation runs on the UI thread");
    if window.label() == LABEL {
        app.plugin(tauri_nspanel::init())?;
    }
    let panel = window.to_panel::<DialCompanionPanel>()?;
    if let Err(error) = panel.add_style_mask(NSWindowStyleMask::NonactivatingPanel) {
        panel.to_window();
        return Err(tauri::Error::Anyhow(error.into()));
    }
    panel.set_floating_panel(true);
    panel.set_becomes_key_only_if_needed(true);
    panel.set_hides_on_deactivate(false);
    panel.set_collection_behavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::Stationary
            | NSWindowCollectionBehavior::FullScreenAuxiliary
            | NSWindowCollectionBehavior::IgnoresCycle,
    );

    let native = panel.as_panel();
    native.setLevel(NSFloatingWindowLevel);
    native.setOpaque(false);
    native.setBackgroundColor(Some(&NSColor::clearColor()));
    native.setHasShadow(true);

    let content = panel.content_view();
    content.setWantsLayer(true);
    if let Some(layer) = content.layer() {
        layer.setCornerRadius(16.0);
        layer.setMasksToBounds(true);
    }
    // Put the material below the existing webview without changing its responder or layout.
    let material =
        NSVisualEffectView::initWithFrame(NSVisualEffectView::alloc(mtm), content.bounds());
    material.setMaterial(NSVisualEffectMaterial::Popover);
    material.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
    material.setState(NSVisualEffectState::Active);
    material.setAutoresizingMask(
        NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
    );
    content.addSubview_positioned_relativeTo(&material, NSWindowOrderingMode::Below, None);
    Ok(())
}

fn panel(app: &AppHandle, label: &str) -> tauri::Result<PanelHandle<tauri::Wry>> {
    app.get_webview_panel(label)
        .map_err(|_| tauri::Error::WindowNotFound)
}

pub(in crate::app::collab) fn show(app: &AppHandle, label: &str) -> tauri::Result<()> {
    // Tauri's macOS show() makes an ordinary window key; ordering alone keeps focus where it is.
    panel(app, label)?.show();
    Ok(())
}

pub(super) fn focus_editor(app: &AppHandle) -> tauri::Result<()> {
    let panel = panel(app, LABEL)?;
    if panel.is_visible() && !panel.as_panel().isKeyWindow() {
        // Nonactivating panels can receive keys without activating the application.
        panel.make_key_window();
    }
    Ok(())
}

pub(super) fn restore_window(app: &AppHandle, label: &str) {
    if app
        .try_state::<tauri_nspanel::WebviewPanelManager<tauri::Wry>>()
        .is_some()
        && let Ok(panel) = panel(app, label)
    {
        // Release key status while AppKit still knows this is a nonactivating panel.
        panel.hide();
        panel.to_window();
    }
}

pub(super) fn resize(
    app: &AppHandle,
    placement: &mut Placement,
    expanded: bool,
) -> tauri::Result<()> {
    let panel = panel(app, LABEL)?;
    let window = panel.as_panel();
    if let Some(layer) = panel.content_view().layer() {
        layer.setCornerRadius(if expanded {
            16.0
        } else {
            super::PILL.height / 2.0
        });
    }
    let current = window.frame();
    let work_area = window.screen().map(|screen| screen.visibleFrame());
    let frame = resized_frame(placement, current, expanded, work_area);
    if current == frame {
        return Ok(());
    }
    // A hidden resize must finish before placement inspects the frame. Use AppKit's
    // frame resize API for both paths so another toggle sees the updated frame.
    let animate = window.isVisible()
        && !NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion();
    window.setFrame_display_animate(frame, true, animate);
    Ok(())
}

fn resized_frame(
    placement: &mut Placement,
    frame: objc2_foundation::NSRect,
    expanded: bool,
    work_area: Option<objc2_foundation::NSRect>,
) -> objc2_foundation::NSRect {
    use objc2_foundation::{NSPoint, NSRect, NSSize};
    // AppKit measures from the bottom, while placement uses top-left coordinates.
    let top_left =
        |rect: NSRect| LogicalPosition::new(rect.origin.x, -rect.origin.y - rect.size.height);
    let area = work_area.map(|rect| LogicalRect {
        position: top_left(rect),
        size: LogicalSize::new(rect.size.width, rect.size.height),
    });
    let pos = placement.reposition(top_left(frame), area, expanded);
    let size = widget_size(expanded);
    NSRect::new(
        NSPoint::new(pos.x, -pos.y - size.height),
        NSSize::new(size.width, size.height),
    )
}

// The panel is AppKit-owned UI state, never sent to a worker or made an IPC client.
thread_local! {
    static MARKER: std::cell::RefCell<Option<objc2::rc::Retained<objc2_app_kit::NSPanel>>> = const { std::cell::RefCell::new(None) };
}

pub(super) fn hide_point() {
    MARKER.with_borrow(|marker| {
        if let Some(panel) = marker {
            panel.orderOut(None);
        }
    });
}

pub(super) fn hide_unused(app: &AppHandle) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        // A newer marker may have been placed since the pump queued this hide.
        if handle
            .state::<super::Widget>()
            .lock()
            .marker_until
            .is_none()
        {
            hide_point();
        }
    });
}

fn point_frame(
    frame: objc2_foundation::NSRect,
    scale: f64,
    pixels: (u32, u32),
    x: Option<f64>,
    y: Option<f64>,
) -> Result<objc2_foundation::NSRect, String> {
    use objc2_foundation::{NSPoint, NSRect, NSSize};
    let valid = |v: &f64| (0.0..=1000.0).contains(v);
    let Some((x, y)) = x.filter(valid).zip(y.filter(valid)) else {
        return Err("Supply both point coordinates from 0 to 1000".into());
    };
    let size = frame.size;
    if pixels.0 == 0
        || pixels.1 == 0
        || !scale.is_finite()
        || scale <= 0.0
        || (size.width * scale).round() != f64::from(pixels.0)
        || (size.height * scale).round() != f64::from(pixels.1)
    {
        return Err("The main display no longer matches the captured screen".into());
    }
    Ok(NSRect::new(
        NSPoint::new(
            frame.origin.x + size.width * x / 1000.0 - 20.0,
            frame.origin.y + size.height * (1.0 - y / 1000.0) - 20.0,
        ),
        NSSize::new(40.0, 40.0),
    ))
}

pub(super) fn point(pixels: (u32, u32), x: Option<f64>, y: Option<f64>) -> Result<(), String> {
    use objc2_app_kit::{NSBackingStoreType, NSPanel, NSScreen};
    let mtm = MainThreadMarker::new().ok_or("Annotations require the main UI thread")?;
    // screencapture -m targets the menu bar display, not the focused window's screen.
    let screen = NSScreen::screens(mtm)
        .firstObject()
        .ok_or("No main display")?;
    let frame = point_frame(screen.frame(), screen.backingScaleFactor(), pixels, x, y)?;
    MARKER.with_borrow_mut(|marker| {
        let panel = marker.get_or_insert_with(|| {
            let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
                NSPanel::alloc(mtm),
                frame,
                NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
                NSBackingStoreType::Buffered,
                false,
            );
            panel.setIgnoresMouseEvents(true);
            panel.setHidesOnDeactivate(false);
            panel.setOpaque(false);
            panel.setHasShadow(false);
            panel.setBackgroundColor(Some(&NSColor::clearColor()));
            panel.setLevel(NSFloatingWindowLevel + 1);
            panel.setCollectionBehavior(
                NSWindowCollectionBehavior::CanJoinAllSpaces
                    | NSWindowCollectionBehavior::FullScreenAuxiliary
                    | NSWindowCollectionBehavior::IgnoresCycle,
            );
            panel
        });
        let content = panel
            .contentView()
            .ok_or("Annotation surface unavailable")?;
        content.setWantsLayer(true);
        let layer = content.layer().ok_or("Annotation layer unavailable")?;
        layer.setCornerRadius(20.0);
        layer.setBorderWidth(4.0);
        let color = NSColor::systemOrangeColor().CGColor();
        // SAFETY: CALayer's setBorderColor: accepts a CGColorRef and returns void.
        // Keep the color alive through the call; the layer retains its own reference.
        // The typed setter is gated behind an optional QuartzCore feature.
        let _: () = unsafe { objc2::msg_send![&*layer, setBorderColor: &*color] };
        panel.setFrameOrigin(frame.origin);
        panel.orderFrontRegardless();
        Ok(())
    })
}

#[cfg(test)]
mod tests;
