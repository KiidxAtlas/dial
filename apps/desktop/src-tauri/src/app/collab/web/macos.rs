//! AppKit presentation for the existing Tauri-owned Companion webview.
//! Called on the UI thread from setup, the widget commands, and the window event loop.

use super::LABEL;
use objc2_app_kit::{
    NSAutoresizingMaskOptions, NSColor, NSFloatingWindowLevel, NSVisualEffectBlendingMode,
    NSVisualEffectMaterial, NSVisualEffectState, NSVisualEffectView, NSWindowCollectionBehavior,
    NSWindowOrderingMode, NSWindowStyleMask, NSWorkspace,
};
use tauri::{AppHandle, Manager, WebviewWindow};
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

pub(super) fn resize(app: &AppHandle, width: f64, height: f64) -> tauri::Result<()> {
    let panel = panel(app, LABEL)?;
    let window = panel.as_panel();
    let current = window.frame();
    let size = objc2_foundation::NSSize::new(width, height);
    if current.size == size {
        return Ok(());
    }
    let work_area_bottom = window.screen().map(|screen| screen.visibleFrame().origin.y);
    let frame = resized_frame(current, size, work_area_bottom);
    // A hidden resize must finish before placement inspects the frame. Use AppKit's
    // frame resize API for both paths so another toggle sees the updated frame.
    let animate = window.isVisible()
        && !NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion();
    window.setFrame_display_animate(frame, true, animate);
    Ok(())
}

fn resized_frame(
    mut frame: objc2_foundation::NSRect,
    size: objc2_foundation::NSSize,
    work_area_bottom: Option<f64>,
) -> objc2_foundation::NSRect {
    // AppKit's Y-axis goes up. Keep the top edge fixed unless growth hits the work area.
    frame.origin.y += frame.size.height - size.height;
    if let Some(bottom) = work_area_bottom {
        frame.origin.y = frame.origin.y.max(bottom);
    }
    frame.size = size;
    frame
}

#[cfg(test)]
mod tests;
