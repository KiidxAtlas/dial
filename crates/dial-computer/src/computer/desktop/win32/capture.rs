use std::{collections::HashSet, mem::size_of};

use image::{Rgba, RgbaImage};
use windows_sys::Win32::{
    Foundation::{HWND, RECT},
    Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute},
    UI::WindowsAndMessaging::{GetWindowThreadProcessId, IsIconic},
};
use xcap::{Monitor, Window};

use super::{
    super::{
        error::{CoreResult, DesktopError},
        frame::{FrameGeometry, compose},
        types::{DesktopDisplay, DesktopWindow, DisplaySelector, Target},
    },
    geometry::{PhysicalLayout, WindowAnchor},
};

const MAX_LISTED_WINDOWS: usize = 48;
const MIN_WINDOW_EDGE: u32 = 16;

struct MonitorSnapshot {
    id: u32,
    monitor: Monitor,
    display: DesktopDisplay,
}

fn metadata_error(what: &str, error: impl std::fmt::Display) -> DesktopError {
    DesktopError::capture_failed(format!("Win32 {what} query failed: {error}"))
}

fn monitor_name(monitor: &Monitor) -> String {
    monitor
        .friendly_name()
        .or_else(|_| monitor.name())
        .unwrap_or_else(|_| "Unknown display".to_string())
}

fn monitor_snapshots() -> CoreResult<Vec<MonitorSnapshot>> {
    let monitors = Monitor::all().map_err(|error| metadata_error("display enumeration", error))?;
    let mut snapshots = Vec::with_capacity(monitors.len());
    for monitor in monitors {
        let native_id = monitor
            .id()
            .map_err(|error| metadata_error("display id", error))?;
        let id = native_id.to_string();
        let physical_x = monitor
            .x()
            .map_err(|error| metadata_error("display x", error))?;
        let physical_y = monitor
            .y()
            .map_err(|error| metadata_error("display y", error))?;
        let physical_width = monitor
            .width()
            .map_err(|error| metadata_error("display width", error))?;
        let physical_height = monitor
            .height()
            .map_err(|error| metadata_error("display height", error))?;
        let scale = f64::from(
            monitor
                .scale_factor()
                .map_err(|error| metadata_error("display scale", error))?,
        );
        if !scale.is_finite() || scale <= 0.0 {
            return Err(DesktopError::capture_failed(format!(
                "display '{id}' has invalid scale {scale}"
            )));
        }
        let is_primary = monitor
            .is_primary()
            .map_err(|error| metadata_error("primary display", error))?;
        snapshots.push(MonitorSnapshot {
            id: native_id,
            display: DesktopDisplay {
                id,
                name: monitor_name(&monitor),
                x: physical_x,
                y: physical_y,
                width: physical_width,
                height: physical_height,
                scale,
                pixel_x: 0,
                pixel_y: 0,
                pixel_width: 0,
                pixel_height: 0,
                is_primary,
            },
            monitor,
        });
    }
    if snapshots.is_empty() {
        return Err(DesktopError::capture_failed(
            "Win32 reported no active displays",
        ));
    }
    snapshots.sort_by(|a, b| {
        (a.display.y, a.display.x, &a.display.id).cmp(&(b.display.y, b.display.x, &b.display.id))
    });
    Ok(snapshots)
}

fn lay_out(displays: &mut [DesktopDisplay]) -> CoreResult<(u32, u32)> {
    let layout = PhysicalLayout::new(displays.iter())?;
    for display in displays {
        layout.place(display);
    }
    Ok((layout.width, layout.height))
}

pub(super) fn displays() -> CoreResult<Vec<DesktopDisplay>> {
    let mut displays = monitor_snapshots()?
        .into_iter()
        .map(|item| item.display)
        .collect::<Vec<_>>();
    let _ = lay_out(&mut displays)?;
    Ok(displays)
}

fn window_anchor(id: u32) -> CoreResult<WindowAnchor> {
    let hwnd: HWND = std::ptr::with_exposed_provenance_mut(id as usize);
    let mut pid = 0;
    // SAFETY: These queries accept a possibly stale HWND and report failure without dereferencing it.
    if unsafe { GetWindowThreadProcessId(hwnd, &mut pid) } == 0 || unsafe { IsIconic(hwnd) } != 0 {
        return Err(DesktopError::window_not_found(format!(
            "target window '{id}' is gone or minimized; refresh windows()"
        )));
    }
    let mut rect = RECT::default();
    // SAFETY: This attribute writes a single RECT into the supplied, correctly sized buffer.
    let status = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            std::ptr::from_mut(&mut rect).cast(),
            size_of::<RECT>() as u32,
        )
    };
    if status < 0 {
        return Err(metadata_error(
            "window bounds",
            format_args!("HRESULT {status:#x}"),
        ));
    }
    WindowAnchor::new(pid, rect.left, rect.top, rect.right, rect.bottom)
}

fn describe(window: &Window, id: u32, anchor: WindowAnchor) -> DesktopWindow {
    DesktopWindow {
        id: id.to_string(),
        title: window.title().unwrap_or_default(),
        app: window.app_name().unwrap_or_default(),
        pid: Some(anchor.pid),
        x: anchor.x,
        y: anchor.y,
        width: anchor.width,
        height: anchor.height,
        focused: window.is_focused().unwrap_or(false),
    }
}

pub(super) fn windows() -> CoreResult<Vec<DesktopWindow>> {
    window_snapshots(false, MAX_LISTED_WINDOWS)
}

fn window_snapshots(focused_only: bool, limit: usize) -> CoreResult<Vec<DesktopWindow>> {
    let native = Window::all().map_err(|error| metadata_error("window enumeration", error))?;
    let mut candidates = Vec::new();
    let mut seen = HashSet::new();
    for window in native {
        if focused_only && !window.is_focused().unwrap_or(false) {
            continue;
        }
        let Ok(id) = window.id() else { continue };
        if !seen.insert(id) {
            continue;
        }
        let Ok(anchor) = window_anchor(id) else {
            continue;
        };
        if anchor.width < MIN_WINDOW_EDGE || anchor.height < MIN_WINDOW_EDGE {
            continue;
        }
        let descriptor = describe(&window, id, anchor);
        if descriptor.title.is_empty() && descriptor.app.is_empty() {
            continue;
        }
        candidates.push(descriptor);
        if focused_only {
            break;
        }
    }
    if focused_only {
        candidates.truncate(limit);
        return Ok(candidates);
    }
    let mut result = super::super::types::filter_auxiliary_untitled(candidates, None);
    result.truncate(limit);
    Ok(result)
}

fn capture_desktop(selector: &DisplaySelector) -> CoreResult<(RgbaImage, FrameGeometry)> {
    let (monitors, displays): (Vec<_>, Vec<_>) = monitor_snapshots()?
        .into_iter()
        .map(|snapshot| ((snapshot.id, snapshot.monitor), snapshot.display))
        .unzip();
    let focused = if matches!(selector, DisplaySelector::Active) {
        window_snapshots(true, MAX_LISTED_WINDOWS)?
            .into_iter()
            .next()
    } else {
        None
    };
    let mut displays = selector.select(displays, focused.as_ref())?;
    let (width, height) = lay_out(&mut displays)?;
    let composite = compose(
        width,
        height,
        Rgba([0; 4]),
        displays.iter().map(|display| {
            let id = display.id.parse::<u32>().map_err(|_| {
                DesktopError::capture_failed("selected display has an invalid Win32 monitor id")
            })?;
            let monitor = monitors
                .iter()
                .find(|(native_id, _)| *native_id == id)
                .map(|(_, monitor)| monitor)
                .ok_or_else(|| {
                    DesktopError::capture_failed("selected display is no longer available")
                })?;
            let image = monitor.capture_image().map_err(|error| {
                DesktopError::capture_failed(format!(
                    "capture of display '{}' failed: {error}",
                    display.id
                ))
            })?;
            if image.width() == 0 || image.height() == 0 {
                return Err(DesktopError::capture_failed(format!(
                    "capture of display '{}' returned an empty image",
                    display.id
                )));
            }
            if image.width() != display.pixel_width || image.height() != display.pixel_height {
                return Err(DesktopError::capture_failed(format!(
                    "display '{}' geometry changed during capture; capture again before coordinate \
					 input",
                    display.id,
                )));
            }
            Ok((image, display.pixel_x, display.pixel_y))
        }),
    )?;
    let geometry = FrameGeometry::for_displays(&displays);
    Ok((composite, geometry))
}

fn capture_window(id: &str) -> CoreResult<(RgbaImage, FrameGeometry)> {
    let numeric_id = id
        .parse::<u32>()
        .map_err(|_| DesktopError::invalid_target(format!("invalid Win32 window id '{id}'")))?;
    let native = Window::all().map_err(|error| metadata_error("window enumeration", error))?;
    let mut target = None;
    for window in native {
        if window.id().ok() == Some(numeric_id) {
            target = Some(window);
            break;
        }
    }
    let window = target.ok_or_else(|| {
        DesktopError::window_not_found(format!(
            "target window '{id}' was not found; refresh windows()"
        ))
    })?;
    let before = window_anchor(numeric_id)?;
    let image = window.capture_image().map_err(|error| {
        DesktopError::capture_failed(format!("capture of window '{id}' failed: {error}"))
    })?;
    if image.width() == 0 || image.height() == 0 {
        return Err(DesktopError::capture_failed(format!(
            "capture of window '{id}' returned an empty image"
        )));
    }
    before.validate_capture(window_anchor(numeric_id)?, id)?;
    let descriptor = describe(&window, numeric_id, before);
    let geometry = FrameGeometry::for_window(&descriptor, image.width(), image.height());
    Ok((image, geometry))
}

pub(super) fn capture(
    selector: &DisplaySelector,
    target: &Target,
) -> CoreResult<(RgbaImage, FrameGeometry)> {
    match target {
        Target::Desktop | Target::Display(_) => capture_desktop(selector),
        Target::Window(id) => capture_window(id),
    }
}
