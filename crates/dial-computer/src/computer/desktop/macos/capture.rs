mod screen_capture_kit;
pub(crate) use screen_capture_kit::{classify_sound, ocr_png, spawn_audio};

use std::{
    cell::Cell,
    ptr,
    time::{Duration, Instant},
};

use image::{Rgba, RgbaImage, imageops::FilterType};
use objc2_app_kit::NSWorkspace;
use objc2_core_foundation::{
    CFArray, CFBoolean, CFDictionary, CFNumber, CFNumberType, CFRetained, CFString, CFType,
    CGPoint, CGRect, CGSize,
};
use objc2_core_graphics::{
    CGRectMakeWithDictionaryRepresentation, CGWindowListCopyWindowInfo, CGWindowListOption,
    kCGWindowAlpha, kCGWindowBounds, kCGWindowIsOnscreen, kCGWindowLayer, kCGWindowName,
    kCGWindowNumber, kCGWindowOwnerName, kCGWindowOwnerPID, kCGWindowSharingState,
};
use screen_capture_kit::{CaptureRequest, CaptureTarget};
use xcap::Monitor;

use super::{
    super::{
        error::{CoreResult, DesktopError},
        frame::{FrameGeometry, MAX_COMPOSITE_PIXELS, compose},
        types::{DesktopDisplay, DesktopWindow, DesktopWindowSnapshot, DisplaySelector, Target},
    },
    ax,
};

const MAX_LISTED_WINDOWS: usize = 48;
const MIN_WINDOW_EDGE: u32 = 16;
/// `kCGDockWindowLevel` (20) and above are system chrome (Dock, menu bar,
/// status items, overlays), not application windows.
const MAX_ENUMERATED_WINDOW_LAYER: i64 = 19;

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
}

/// How long replay reuses its display choice and permission check. Both ask other processes, and
/// replay would otherwise repeat them for every frame.
const REPLAY_RECHECK: Duration = Duration::from_secs(1);

thread_local! {
    static REPLAY: Cell<bool> = const { Cell::new(false) };
    /// When this replay worker last saw the permission granted.
    static REPLAY_GRANTED: Cell<Option<Instant>> = const { Cell::new(None) };
}

pub(crate) fn mark_replay_worker() {
    REPLAY.set(true);
}

pub(crate) fn capture_permission() -> bool {
    // SAFETY: This non-prompting TCC preflight has no arguments and is available
    // on supported macOS versions.
    unsafe { CGPreflightScreenCaptureAccess() }
}

/// Succeeds when Screen Recording is granted. Otherwise asks macOS, once per
/// process, to show its Screen Recording prompt for the responsible app (Dial,
/// or the terminal running `dial`) and reports the denial. A grant applies after
/// the app restarts.
pub(super) fn require_capture_permission() -> CoreResult<()> {
    static REQUESTED: std::sync::Once = std::sync::Once::new();
    if REPLAY.get() {
        if REPLAY_GRANTED
            .get()
            .is_some_and(|at| at.elapsed() < REPLAY_RECHECK)
        {
            return Ok(());
        }
        if capture_permission() {
            REPLAY_GRANTED.set(Some(Instant::now()));
            return Ok(());
        }
        return Err(DesktopError::permission_denied(
            "macOS Screen Recording permission is not granted",
        ));
    }
    if capture_permission() {
        return Ok(());
    }
    REQUESTED.call_once(|| {
        // SAFETY: Argument-free TCC request; macOS shows its prompt at most once
        // per app and otherwise only returns the current state.
        unsafe { CGRequestScreenCaptureAccess() };
    });
    Err(DesktopError::permission_denied(
        "macOS Screen Recording permission is not granted for this process. Dial asked macOS for access; allow it in System Settings > Privacy & Security > Screen & System Audio Recording, then restart Dial",
    ))
}

pub(super) fn capture_available() -> bool {
    screen_capture_kit::available()
}

#[derive(Debug, Clone)]
pub(super) struct MacCapture {
    selector: DisplaySelector,
    /// The displays replay last chose, and when.
    replay: Option<(Instant, Vec<DesktopDisplay>)>,
}

impl MacCapture {
    pub(super) const fn new(selector: DisplaySelector) -> Self {
        Self {
            selector,
            replay: None,
        }
    }

    #[allow(
        clippy::unused_self,
        reason = "keeps discovery on the backend capture object"
    )]
    pub(super) fn displays(&self) -> CoreResult<Vec<DesktopDisplay>> {
        require_capture_permission()?;
        list_displays()
    }

    // Discovery stays on the capture object for backend symmetry; Quartz needs
    // no selector state.
    #[allow(
        clippy::unused_self,
        reason = "keeps discovery on the backend capture object"
    )]
    pub(super) fn windows(&self) -> CoreResult<Vec<DesktopWindow>> {
        Ok(self.window_snapshot()?.windows)
    }

    #[allow(
        clippy::unused_self,
        reason = "keeps discovery on the backend capture object"
    )]
    pub(super) fn window_snapshot(&self) -> CoreResult<DesktopWindowSnapshot> {
        window_snapshot(None)
    }

    #[allow(
        clippy::unused_self,
        reason = "keeps discovery on the backend capture object"
    )]
    pub(super) fn window(&self, id: &str) -> CoreResult<DesktopWindow> {
        let missing = || {
            DesktopError::window_not_found(format!(
                "window '{id}' is not currently available as an on-screen, shareable window; it may be closed, hidden, minimized, on another Space, or excluded by capture policy. Refresh windows() before choosing a target; no sibling window was substituted"
            ))
        };
        let id = id.parse::<u32>().map_err(|_| missing())?;
        window_snapshot(Some(id))?
            .windows
            .into_iter()
            .next()
            .ok_or_else(missing)
    }

    pub(super) fn capture(
        &self,
        target: &Target,
        selector: Option<&DisplaySelector>,
    ) -> CoreResult<(RgbaImage, FrameGeometry)> {
        match target {
            Target::Desktop | Target::Display(_) => {
                let explicit = target.display_selector();
                self.capture_displays(selector.or(explicit.as_ref()).unwrap_or(&self.selector))
            }
            Target::Window(id) => self.capture_window(id),
        }
    }

    fn capture_window(&self, id: &str) -> CoreResult<(RgbaImage, FrameGeometry)> {
        let mut window = self.window(id)?;
        let window_id = id
            .parse::<u32>()
            .map_err(|_| DesktopError::invalid_target(format!("invalid macOS window id '{id}'")))?;
        let capture = screen_capture_kit::capture(vec![CaptureRequest {
            target: CaptureTarget::Window(window_id),
            max_edge: None,
            bounds: capture_bounds(window.x, window.y, window.width, window.height),
        }])?
        .pop()
        .ok_or_else(|| DesktopError::capture_failed("native window capture returned no image"))?;
        (window.x, window.y, window.width, window.height) = logical_bounds(capture.bounds)?;
        let geometry =
            FrameGeometry::for_window(&window, capture.image.width(), capture.image.height());
        Ok((capture.image, geometry))
    }

    fn capture_displays(
        &self,
        selector: &DisplaySelector,
    ) -> CoreResult<(RgbaImage, FrameGeometry)> {
        let displays = self.select_displays(selector)?;
        let captures = screen_capture_kit::capture(display_requests(&displays, None)?)?;
        Self::assemble(displays, captures)
    }

    /// The replay picture, or `None` when no display has drawn since the previous call.
    pub(super) fn replay(&mut self, interval: Duration) -> CoreResult<Option<RgbaImage>> {
        let displays = match self.replay.take() {
            Some((at, displays)) if at.elapsed() < REPLAY_RECHECK => {
                self.replay = Some((at, displays.clone()));
                displays
            }
            _ => {
                let displays = self.select_displays(&self.selector)?;
                self.replay = Some((Instant::now(), displays.clone()));
                displays
            }
        };
        // A single replay display needs no native-resolution compositing. Cap it
        // before it crosses the helper pipe.
        let max_edge = (displays.len() == 1).then_some(crate::tools::fs::system::screen::MAX_EDGE);
        let polled = display_requests(&displays, max_edge)
            .and_then(|requests| screen_capture_kit::poll_replay(requests, interval));
        if polled.is_err() {
            self.replay = None;
        }
        polled?
            .map(|captures| Self::assemble(displays, captures).map(|(image, _)| image))
            .transpose()
    }

    fn select_displays(&self, selector: &DisplaySelector) -> CoreResult<Vec<DesktopDisplay>> {
        let focused = if matches!(selector, DisplaySelector::Active) {
            self.windows()?.into_iter().find(|window| window.focused)
        } else {
            None
        };
        selector.select(self.displays()?, focused.as_ref())
    }

    fn assemble(
        displays: Vec<DesktopDisplay>,
        captures: Vec<screen_capture_kit::Captured>,
    ) -> CoreResult<(RgbaImage, FrameGeometry)> {
        let mut regions = Vec::with_capacity(displays.len());
        let mut render_scale = 1.0f64;
        for (display, capture) in displays.into_iter().zip(captures) {
            let display = captured_display(display, &capture)?;
            render_scale = render_scale.max(display.scale);
            regions.push((display, capture.image));
        }
        if regions.len() == 1 {
            let (display, image) = regions.pop().ok_or_else(|| {
                DesktopError::capture_failed("native display capture returned no image")
            })?;
            let geometry = FrameGeometry::for_displays(std::slice::from_ref(&display));
            return Ok((image, geometry));
        }
        let min_x = regions
            .iter()
            .map(|(display, _)| i64::from(display.x))
            .min()
            .unwrap_or(0);
        let min_y = regions
            .iter()
            .map(|(display, _)| i64::from(display.y))
            .min()
            .unwrap_or(0);
        let max_x = regions
            .iter()
            .map(|(display, _)| i64::from(display.x) + i64::from(display.width))
            .max()
            .unwrap_or(0);
        let max_y = regions
            .iter()
            .map(|(display, _)| i64::from(display.y) + i64::from(display.height))
            .max()
            .unwrap_or(0);
        let logical_width = u32::try_from(max_x - min_x)
            .map_err(|_| DesktopError::capture_failed("desktop logical width overflow"))?;
        let logical_height = u32::try_from(max_y - min_y)
            .map_err(|_| DesktopError::capture_failed("desktop logical height overflow"))?;
        let target_width = scaled_edge(logical_width, render_scale).max(1);
        let target_height = scaled_edge(logical_height, render_scale).max(1);
        if u64::from(target_width) * u64::from(target_height) > MAX_COMPOSITE_PIXELS {
            return Err(DesktopError::capture_failed(format!(
                "composite {target_width}x{target_height} exceeds the native safety limit",
            )));
        }
        let mut metadata = Vec::with_capacity(regions.len());
        let composite = compose(
            target_width,
            target_height,
            Rgba([0, 0, 0, 255]),
            regions.into_iter().map(|(mut display, image)| {
                let offset_x = u32::try_from(i64::from(display.x) - min_x)
                    .map_err(|_| DesktopError::capture_failed("display x offset overflow"))?;
                let offset_y = u32::try_from(i64::from(display.y) - min_y)
                    .map_err(|_| DesktopError::capture_failed("display y offset overflow"))?;
                display.pixel_x = scaled_edge(offset_x, render_scale);
                display.pixel_y = scaled_edge(offset_y, render_scale);
                display.pixel_width = scaled_edge(display.width, render_scale).max(1);
                display.pixel_height = scaled_edge(display.height, render_scale).max(1);
                let rendered = if image.width() == display.pixel_width
                    && image.height() == display.pixel_height
                {
                    image
                } else {
                    image::imageops::resize(
                        &image,
                        display.pixel_width,
                        display.pixel_height,
                        FilterType::Triangle,
                    )
                };
                let placement = (rendered, display.pixel_x, display.pixel_y);
                metadata.push(display);
                Ok(placement)
            }),
        )?;
        let geometry = FrameGeometry::for_displays(&metadata);
        Ok((composite, geometry))
    }
}

fn display_requests(
    displays: &[DesktopDisplay],
    max_edge: Option<u32>,
) -> CoreResult<Vec<CaptureRequest>> {
    displays
        .iter()
        .map(|display| {
            let id = display
                .id
                .parse::<u32>()
                .map_err(|_| DesktopError::invalid_target("invalid macOS display id"))?;
            Ok(CaptureRequest {
                target: CaptureTarget::Display(id),
                max_edge,
                bounds: capture_bounds(display.x, display.y, display.width, display.height),
            })
        })
        .collect()
}

/// Reads the active displays. Runs on any thread, including several at once.
fn list_displays() -> CoreResult<Vec<DesktopDisplay>> {
    let monitors = Monitor::all().map_err(|error| {
        DesktopError::capture_failed(format!("Quartz monitor enumeration failed: {error}"))
    })?;
    let mut displays = Vec::with_capacity(monitors.len());
    for monitor in monitors {
        let id = monitor.id().map_err(metadata_error)?.to_string();
        let x = monitor.x().map_err(metadata_error)?;
        let y = monitor.y().map_err(metadata_error)?;
        let width = monitor.width().map_err(metadata_error)?;
        let height = monitor.height().map_err(metadata_error)?;
        let scale = f64::from(monitor.scale_factor().map_err(metadata_error)?);
        // Not xcap's `friendly_name`: it reads `NSScreen`, which is main-thread only. Desktop
        // sessions run on worker threads, where that call corrupted memory.
        let name = if monitor.is_builtin().map_err(metadata_error)? {
            "Built-in Display".to_owned()
        } else {
            format!("Display {id}")
        };
        displays.push(DesktopDisplay {
            id,
            name,
            x,
            y,
            width,
            height,
            scale,
            pixel_x: 0,
            pixel_y: 0,
            pixel_width: scaled_edge(width, scale),
            pixel_height: scaled_edge(height, scale),
            is_primary: monitor.is_primary().map_err(metadata_error)?,
        });
    }
    if displays.is_empty() {
        return Err(DesktopError::capture_failed(
            "Quartz reported no active displays",
        ));
    }
    displays.sort_by(|left, right| (left.y, left.x, &left.id).cmp(&(right.y, right.x, &right.id)));
    Ok(displays)
}

fn captured_display(
    mut display: DesktopDisplay,
    capture: &screen_capture_kit::Captured,
) -> CoreResult<DesktopDisplay> {
    (display.x, display.y, display.width, display.height) = logical_bounds(capture.bounds)?;
    (display.pixel_width, display.pixel_height) = capture.image.dimensions();
    // Layout validation uses the physical display scale, not the replay raster.
    display.scale = (f64::from(capture.native_size.0) / f64::from(display.width))
        .max(f64::from(capture.native_size.1) / f64::from(display.height));
    Ok(display)
}

type WindowDictionary = CFDictionary<CFString, CFType>;

/// Reads each window from one immutable Quartz snapshot; individual xcap
/// property getters would re-enumerate the whole desktop for every field.
///
/// Window enumeration does not capture pixels, so it does not require Screen
/// Recording permission (without it Quartz simply omits titles for other apps).
/// Pixel capture paths enforce `require_capture_permission()` directly.
fn window_snapshot(target: Option<u32>) -> CoreResult<DesktopWindowSnapshot> {
    let options = if target.is_some() {
        CGWindowListOption::OptionIncludingWindow
    } else {
        CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements
    };
    let snapshot = CGWindowListCopyWindowInfo(options, target.unwrap_or(0))
        .ok_or_else(|| DesktopError::capture_failed("Quartz window enumeration failed"))?;
    // SAFETY: CoreGraphics returns an immutable array of dictionaries whose
    // documented window keys are CFStrings and whose values are CFTypes.
    let snapshot = unsafe { CFRetained::cast_unchecked::<CFArray<WindowDictionary>>(snapshot) };
    let active_pid = NSWorkspace::sharedWorkspace()
        .frontmostApplication()
        .and_then(|app| u32::try_from(app.processIdentifier()).ok());
    let focused = active_pid
        .and_then(|pid| libc::pid_t::try_from(pid).ok())
        .and_then(ax::focused_window_id);
    // SAFETY: This copy-rule snapshot remains alive and is never mutated.
    let metadata = unsafe { snapshot.iter_unchecked() }
        .filter_map(|dictionary| window_metadata(dictionary, target.is_some()));
    let (mut listing, active) = collect_windows(metadata, target, active_pid, focused);
    // A targeted snapshot cannot infer front-to-back ordering of sibling
    // windows when AX cannot identify the application's focused window.
    let focused = if target.is_some() {
        focused
    } else {
        key_window(&active, focused)
    };
    if let Some(focused) = focused {
        let id = focused.to_string();
        if let Some(window) = listing.windows.iter_mut().find(|window| window.id == id) {
            window.focused = true;
        }
    }
    Ok(listing)
}

/// Applies the discovery cap only after metadata safety filtering, and only
/// for enumeration. Keeping this policy independent of Quartz allows fixtures
/// to exercise exact-cap and explicit-ID behavior without desktop access.
fn collect_windows(
    metadata: impl IntoIterator<Item = (u32, DesktopWindow)>,
    target: Option<u32>,
    active_pid: Option<u32>,
    focused_id: Option<u32>,
) -> (DesktopWindowSnapshot, Vec<u32>) {
    let entries: Vec<(u32, DesktopWindow)> = if target.is_none() {
        let focused_str = focused_id.map(|id| id.to_string());
        super::super::types::filter_auxiliary_untitled(
            metadata.into_iter().map(|(_, window)| window).collect(),
            focused_str.as_deref(),
        )
        .into_iter()
        .filter_map(|window| window.id.parse::<u32>().ok().map(|id| (id, window)))
        .collect()
    } else {
        metadata.into_iter().collect()
    };
    let mut windows = Vec::new();
    let mut active = Vec::new();
    let mut truncated = false;
    for (id, window) in entries {
        if target.is_some_and(|target| target != id) {
            continue;
        }
        if target.is_none() && windows.len() == MAX_LISTED_WINDOWS {
            truncated = true;
            break;
        }
        if window.pid.is_some() && window.pid == active_pid {
            active.push(id);
        }
        windows.push(window);
    }
    (
        DesktopWindowSnapshot {
            windows,
            truncated,
            limit: target.is_none().then_some(MAX_LISTED_WINDOWS),
        },
        active,
    )
}

fn window_value<'a>(dictionary: &'a WindowDictionary, key: &CFString) -> Option<&'a CFType> {
    // SAFETY: All callers borrow an immutable copy-rule Quartz snapshot.
    unsafe { dictionary.get_unchecked(key) }
}

fn window_number(dictionary: &WindowDictionary, key: &CFString) -> Option<i64> {
    let number = window_value(dictionary, key)?.downcast_ref::<CFNumber>()?;
    let mut value = 0i64;
    // SAFETY: The output is writable storage for the requested signed 64-bit
    // type.
    unsafe { number.value(CFNumberType::SInt64Type, ptr::from_mut(&mut value).cast()) }
        .then_some(value)
}

fn window_float(dictionary: &WindowDictionary, key: &CFString) -> Option<f64> {
    let number = window_value(dictionary, key)?.downcast_ref::<CFNumber>()?;
    let mut value = 0.0f64;
    // SAFETY: The output is writable storage for the requested 64-bit float.
    unsafe { number.value(CFNumberType::Float64Type, ptr::from_mut(&mut value).cast()) }
        .then_some(value)
}

fn window_string(dictionary: &WindowDictionary, key: &CFString) -> String {
    window_value(dictionary, key)
        .and_then(CFType::downcast_ref::<CFString>)
        .map(ToString::to_string)
        .unwrap_or_default()
}

fn window_metadata(
    dictionary: &WindowDictionary,
    explicit_target: bool,
) -> Option<(u32, DesktopWindow)> {
    // SAFETY: The CoreGraphics key constants are process-lived. Typed
    // downcasts below reject absent or malformed window metadata.
    unsafe {
        let onscreen = window_value(dictionary, kCGWindowIsOnscreen)?
            .downcast_ref::<CFBoolean>()?
            .value();
        if !onscreen || window_number(dictionary, kCGWindowSharingState)? == 0 {
            return None;
        }
        if window_float(dictionary, kCGWindowAlpha).is_some_and(|alpha| alpha <= 0.0) {
            return None;
        }
        if let Some(layer) = window_number(dictionary, kCGWindowLayer)
            && (layer < 0 || (!explicit_target && layer > MAX_ENUMERATED_WINDOW_LAYER))
        {
            return None;
        }
        let id = u32::try_from(window_number(dictionary, kCGWindowNumber)?).ok()?;
        let bounds = window_value(dictionary, kCGWindowBounds)?.downcast_ref::<CFDictionary>()?;
        let mut rect = CGRect::default();
        if !CGRectMakeWithDictionaryRepresentation(Some(bounds), &mut rect) {
            return None;
        }
        let (x, y, width, height) = logical_bounds(rect).ok()?;
        if width < MIN_WINDOW_EDGE || height < MIN_WINDOW_EDGE {
            return None;
        }
        let title = window_string(dictionary, kCGWindowName);
        let app = window_string(dictionary, kCGWindowOwnerName);
        if (title.is_empty() && app.is_empty())
            || (title == "StatusIndicator" && app == "Window Server")
        {
            return None;
        }
        let pid =
            window_number(dictionary, kCGWindowOwnerPID).and_then(|pid| u32::try_from(pid).ok());
        Some((
            id,
            DesktopWindow {
                id: id.to_string(),
                title,
                app,
                pid,
                x,
                y,
                width,
                height,
                focused: false,
            },
        ))
    }
}

fn metadata_error(error: impl std::fmt::Display) -> DesktopError {
    DesktopError::capture_failed(format!("failed to read native display metadata: {error}"))
}

fn scaled_edge(value: u32, scale: f64) -> u32 {
    (f64::from(value) * scale)
        .round()
        .clamp(0.0, f64::from(u32::MAX)) as u32
}

/// The window holding input focus among the active application's listed
/// windows (front to back): its `AXFocusedWindow`, or the frontmost when
/// accessibility cannot name one (for example without the Accessibility
/// permission). A focused window that was not listed marks nothing.
fn key_window(active: &[u32], ax_focused: Option<u32>) -> Option<u32> {
    match ax_focused {
        Some(id) => active.contains(&id).then_some(id),
        None => active.first().copied(),
    }
}

fn capture_bounds(x: i32, y: i32, width: u32, height: u32) -> CGRect {
    CGRect::new(
        CGPoint::new(f64::from(x), f64::from(y)),
        CGSize::new(f64::from(width), f64::from(height)),
    )
}

fn logical_bounds(bounds: CGRect) -> CoreResult<(i32, i32, u32, u32)> {
    let x = bounds.origin.x.round();
    let y = bounds.origin.y.round();
    let width = bounds.size.width.round();
    let height = bounds.size.height.round();
    if !x.is_finite()
        || !y.is_finite()
        || !width.is_finite()
        || !height.is_finite()
        || x < f64::from(i32::MIN)
        || x > f64::from(i32::MAX)
        || y < f64::from(i32::MIN)
        || y > f64::from(i32::MAX)
        || width < 1.0
        || width > f64::from(u32::MAX)
        || height < 1.0
        || height > f64::from(u32::MAX)
    {
        return Err(DesktopError::capture_failed(
            "native capture returned invalid logical bounds",
        ));
    }
    Ok((x as i32, y as i32, width as u32, height as u32))
}

#[cfg(test)]
mod tests;
