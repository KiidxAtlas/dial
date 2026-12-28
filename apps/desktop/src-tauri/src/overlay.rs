//! Click-through transparent desktop overlay window ("Tutor Mode", target
//! highlight boxes, active step status pill, and independent agent cursor).
//!
//! The overlay window ignores all pointer events (`set_ignore_cursor_events(true)`),
//! stays above normal windows, and never steals keyboard focus.

use std::sync::{Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};
use tauri::{
    AppHandle, Manager, PhysicalPosition, PhysicalSize, Webview, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder, ipc::Channel, webview::NewWindowResponse,
};

pub const LABEL: &str = "desktop-overlay";
pub const PAGE: &str = "overlay.html";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlayMode {
    #[default]
    Hidden,
    Watching,
    Acting,
    PausedForRisk,
    TutorPointing,
    YieldedToUser,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OverlayRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OverlayState {
    pub mode: OverlayMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_bounds: Option<OverlayRect>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<(i32, i32)>,
    #[serde(default)]
    pub clicking: bool,
    #[serde(default)]
    pub can_interrupt: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_risk_step_id: Option<u64>,
}

impl OverlayState {
    pub fn hidden() -> Self {
        Self::default()
    }

    pub fn tutor_point(x: i32, y: i32, label: String, bounds: Option<OverlayRect>) -> Self {
        Self {
            mode: OverlayMode::TutorPointing,
            status_text: Some(label.clone()),
            target_bounds: bounds,
            target_label: Some(label),
            cursor: Some((x, y)),
            clicking: false,
            can_interrupt: true,
            pending_risk_step_id: None,
        }
    }

    pub fn is_visible(&self) -> bool {
        self.mode != OverlayMode::Hidden
    }
}

#[derive(Default)]
struct OverlayInner {
    state: OverlayState,
    subscriber: Option<Channel<OverlayState>>,
}

#[derive(Default)]
pub struct OverlayStore(Mutex<OverlayInner>);

impl OverlayStore {
    fn lock(&self) -> MutexGuard<'_, OverlayInner> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn current(&self) -> OverlayState {
        self.lock().state.clone()
    }

    pub fn set_state(&self, next: OverlayState) -> OverlayState {
        let mut inner = self.lock();
        inner.state = next.clone();
        if let Some(channel) = &inner.subscriber {
            let _ = channel.send(next.clone());
        }
        next
    }
}

fn page_allowed(url: &tauri::Url, dev_url: Option<&tauri::Url>) -> bool {
    url.path().strip_prefix('/') == Some(PAGE)
        && url.query().is_none()
        && url.fragment().is_none()
        && (dev_url.is_some_and(|dev| url.origin() == dev.origin())
            || (matches!(url.scheme(), "http" | "https")
                && url.host_str() == Some("tauri.localhost")
                && url.port().is_none())
            || (url.scheme() == "tauri"
                && url.host_str() == Some("localhost")
                && url.port().is_none()))
}

pub fn install(app: &tauri::App) -> tauri::Result<()> {
    app.manage(OverlayStore::default());
    let dev_url = if tauri::is_dev() {
        app.config().build.dev_url.clone()
    } else {
        None
    };
    let builder = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App(PAGE.into()))
        .title("Dial Desktop Overlay")
        .visible(false)
        .focused(false)
        .decorations(false)
        .resizable(false)
        .always_on_top(true)
        .visible_on_all_workspaces(true)
        .skip_taskbar(true)
        .shadow(false)
        .on_navigation(move |url| page_allowed(url, dev_url.as_ref()))
        .on_new_window(|_, _| NewWindowResponse::Deny);
    #[cfg(not(target_os = "macos"))]
    let builder = builder.transparent(true).focusable(false);
    #[cfg(target_os = "macos")]
    let builder = builder.background_color(tauri::window::Color(0, 0, 0, 0));

    builder.build()?;
    Ok(())
}

pub fn destroy(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(LABEL) {
        let _ = window.destroy();
    }
}

fn sync_window_visibility(app: &AppHandle, visible: bool) {
    let Some(window) = app.get_webview_window(LABEL) else {
        return;
    };
    if visible {
        fit_to_active_monitor(app, &window);
        // Tao needs a realized GDK window to set the input region on Linux.
        // Queue show first there, and never touch the input region on a hidden window.
        if cfg!(target_os = "linux") {
            if window.show().is_ok() {
                let _ = window.set_ignore_cursor_events(true);
            }
        } else {
            let _ = window.set_ignore_cursor_events(true);
            let _ = window.show();
        }
    } else {
        let _ = window.hide();
    }
}

fn fit_to_active_monitor(app: &AppHandle, overlay: &WebviewWindow) {
    let monitor = app
        .get_webview_window("main")
        .and_then(|main| main.current_monitor().ok().flatten())
        .or_else(|| overlay.primary_monitor().ok().flatten());
    let Some(monitor) = monitor else {
        return;
    };
    let pos = monitor.position();
    let size = monitor.size();
    let _ = overlay.set_position(PhysicalPosition::new(pos.x, pos.y));
    let _ = overlay.set_size(PhysicalSize::new(size.width, size.height));
}

#[tauri::command]
pub fn desktop_overlay_subscribe(
    webview: Webview,
    app: AppHandle,
    updates: Channel<OverlayState>,
) -> Result<(), String> {
    if webview.label() != LABEL {
        return Err("Only the desktop overlay window can subscribe to overlay updates".into());
    }
    let store = app
        .try_state::<OverlayStore>()
        .ok_or("Desktop overlay is not initialized")?;
    let mut inner = store.lock();
    let _ = updates.send(inner.state.clone());
    inner.subscriber = Some(updates);
    Ok(())
}

pub fn desktop_overlay_update(app: AppHandle, state: OverlayState) -> Result<OverlayState, String> {
    let store = app
        .try_state::<OverlayStore>()
        .ok_or("Desktop overlay is not initialized")?;
    let next = store.set_state(state);
    sync_window_visibility(&app, next.is_visible());
    Ok(next)
}

pub fn desktop_overlay_hide(app: AppHandle) -> Result<(), String> {
    let store = app
        .try_state::<OverlayStore>()
        .ok_or("Desktop overlay is not initialized")?;
    store.set_state(OverlayState::hidden());
    sync_window_visibility(&app, false);
    Ok(())
}

pub fn desktop_overlay_tutor_point(
    app: AppHandle,
    x: i32,
    y: i32,
    label: String,
    bounds: Option<OverlayRect>,
) -> Result<OverlayState, String> {
    desktop_overlay_update(app, OverlayState::tutor_point(x, y, label, bounds))
}

/// Forward `desktop_overlay` RPC events emitted by the engine directly to the
/// click-through overlay HUD window.
pub fn observe_engine_update(app: &AppHandle, update: &crate::engine::Update) {
    let crate::engine::Update::Message(dial_client::Message::Event(event)) = update else {
        return;
    };
    if event.kind != "desktop_overlay" {
        return;
    }
    let Some(raw_state) = event.body.get("state").cloned() else {
        return;
    };
    let Ok(state) = serde_json::from_value::<OverlayState>(raw_state) else {
        return;
    };
    let _ = desktop_overlay_update(app.clone(), state);
}

#[cfg(test)]
mod tests;
