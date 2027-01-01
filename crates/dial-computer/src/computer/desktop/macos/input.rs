use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use objc2_core_foundation::{CFRetained, CGPoint};
use objc2_core_graphics::{
    CGAssociateMouseAndMouseCursorPosition, CGError, CGEvent, CGEventField, CGEventFilterMask,
    CGEventFlags, CGEventSource, CGEventSourceStateID, CGEventSuppressionState, CGEventTapLocation,
    CGEventType, CGMouseButton, CGScrollEventUnit, CGWarpMouseCursorPosition,
    kCGEventFilterMaskPermitAllEvents,
};

use super::{ax, capture::MacCapture, process, skylight};
use crate::computer::desktop::{
    backend::{
        DeliveryMode, Modifiers, MouseButton, NativeBatchOutcome, NativeBatchStep, PointerEvent,
        newly_opened_dialogs,
    },
    control,
    error::{CoreResult, DesktopError, ErrorCode},
    keys::KeyName,
    types::{DesktopWindow, Target},
};

// Keep only the public state selector across worker transfers. Native event
// sources are created and dropped on the calling thread, never asserted Send.
pub(super) struct MacInput {
    source_state: CGEventSourceStateID,
}

impl MacInput {
    pub(super) fn new() -> CoreResult<Self> {
        let source_state = CGEventSourceStateID::HIDSystemState;
        // Preserve the constructor's early failure without retaining its native
        // object across threads. HIDSystemState uses the shared HID state, not
        // a private source state that would need to persist between operations.
        event_source(source_state)?;
        Ok(Self { source_state })
    }

    pub(super) fn pointer(
        &self,
        target: &Target,
        event: PointerEvent,
        mode: DeliveryMode,
        capture: &MacCapture,
    ) -> CoreResult<()> {
        let source = event_source(self.source_state)?;
        match target {
            Target::Desktop | Target::Display(_) => global_pointer(&source, event, true),
            Target::Window(id) => {
                let window = capture.window(id)?;
                let (pid, wid) = window_identity(&window)?;
                match mode {
                    DeliveryMode::Background => {
                        background_guard(&window, pid, &event)?;
                        skylight::with_background_guard(pid, || {
                            background_pointer(
                                BackgroundRoute {
                                    source: &source,
                                    pid,
                                    wid,
                                    window: &window,
                                },
                                event,
                            )
                        })
                    }
                    DeliveryMode::Foreground => {
                        foreground_pointer(&source, &window, pid, wid, event)
                    }
                }
            }
        }
    }

    pub(super) fn type_text(
        &self,
        target: &Target,
        text: &str,
        mode: DeliveryMode,
        capture: &MacCapture,
    ) -> CoreResult<()> {
        let source = event_source(self.source_state)?;
        match target {
            Target::Desktop | Target::Display(_) => global_type(&source, text),
            Target::Window(id) => {
                let window = capture.window(id)?;
                let (pid, wid) = window_identity(&window)?;
                match mode {
                    DeliveryMode::Background => {
                        if process::is_screen_sharing(pid) {
                            return Err(screen_sharing_refusal(&window, "synthesized text"));
                        }
                        if !process::is_terminal(pid) && ax::insert_native_text(pid, wid, text)? {
                            return Ok(());
                        }
                        ensure_sole_keyboard_destination(pid, wid)?;
                        skylight::with_background_guard(pid, || {
                            skylight::with_focus_without_raise(pid, wid, || {
                                background_type(&source, pid, text)
                            })
                        })
                    }
                    DeliveryMode::Foreground => {
                        // Screen Sharing relays physical key transitions only; map
                        // the whole text before activating so a gap
                        // refuses cleanly.
                        let physical = if process::is_screen_sharing(pid) {
                            Some(physical_transitions(text)?)
                        } else {
                            None
                        };
                        skylight::with_foreground(pid, wid, |activated| {
                            control::wait(first_key_settle(activated))?;
                            match &physical {
                                Some(transitions) => {
                                    skylight::require_front_window(pid, wid)?;
                                    post_bare_keys(transitions)
                                }
                                None => type_text(&source, text, |event| {
                                    post_takeover_key(pid, wid, event)
                                }),
                            }
                        })
                    }
                }
            }
        }
    }

    pub(super) fn key_chord(
        &self,
        target: &Target,
        keys: &[KeyName],
        mode: DeliveryMode,
        capture: &MacCapture,
    ) -> CoreResult<()> {
        let source = event_source(self.source_state)?;
        match target {
            Target::Desktop | Target::Display(_) => global_chord(&source, keys),
            Target::Window(id) => {
                let window = capture.window(id)?;
                let (pid, wid) = window_identity(&window)?;
                match mode {
                    DeliveryMode::Background => {
                        if keys.iter().copied().any(KeyName::is_modifier)
                            && process::is_screen_sharing(pid)
                        {
                            return Err(screen_sharing_refusal(
                                &window,
                                "modifier flags on routed chords",
                            ));
                        }
                        ensure_sole_keyboard_destination(pid, wid)?;
                        skylight::with_background_guard(pid, || {
                            skylight::with_focus_without_raise(pid, wid, || {
                                background_chord(&source, pid, keys)
                            })
                        })
                    }
                    DeliveryMode::Foreground => skylight::with_foreground(pid, wid, |activated| {
                        control::wait(first_key_settle(activated))?;
                        key_chord(&source, keys, |event| post_takeover_key(pid, wid, event))
                    }),
                }
            }
        }
    }
}

impl MacInput {
    pub(super) fn cursor_position() -> CoreResult<crate::computer::desktop::types::DesktopPoint> {
        let event = CGEvent::new(None)
            .ok_or_else(|| DesktopError::input_failed("failed to query Quartz cursor location"))?;
        let loc = CGEvent::location(Some(&event));
        Ok(crate::computer::desktop::types::DesktopPoint { x: loc.x, y: loc.y })
    }

    pub(super) fn key_state(
        &self,
        target: &Target,
        key: KeyName,
        down: bool,
        mode: DeliveryMode,
        capture: &MacCapture,
    ) -> CoreResult<()> {
        let code = key_code(key)?;
        let source = event_source(self.source_state)?;
        let event = CGEvent::new_keyboard_event(Some(&source), code, down).ok_or_else(|| {
            DesktopError::input_failed("failed to create a Quartz keyboard event")
        })?;
        CGEvent::set_flags(Some(&event), CGEventFlags::empty());
        match target {
            Target::Desktop | Target::Display(_) => post_global(&event),
            Target::Window(id) => {
                let window = capture.window(id)?;
                let (pid, wid) = window_identity(&window)?;
                match mode {
                    DeliveryMode::Background => {
                        ensure_sole_keyboard_destination(pid, wid)?;
                        skylight::with_background_guard(pid, || {
                            skylight::with_focus_without_raise(pid, wid, || {
                                skylight::post_keyboard(pid, &event)
                            })
                        })
                    }
                    DeliveryMode::Foreground => skylight::with_foreground(pid, wid, |activated| {
                        control::wait(first_key_settle(activated))?;
                        post_takeover_key(pid, wid, &event)
                    }),
                }
            }
        }
    }

    pub(super) fn hold_keys(
        &self,
        target: &Target,
        keys: &[KeyName],
        duration: Duration,
        mode: DeliveryMode,
        capture: &MacCapture,
    ) -> CoreResult<()> {
        for &key in keys {
            key_code(key)?;
        }
        let source = event_source(self.source_state)?;
        match target {
            Target::Desktop | Target::Display(_) => {
                with_held_keys(&source, keys, post_global, || control::wait(duration))
            }
            Target::Window(id) => {
                let window = capture.window(id)?;
                let (pid, wid) = window_identity(&window)?;
                match mode {
                    DeliveryMode::Background => {
                        if process::is_screen_sharing(pid) {
                            return Err(screen_sharing_refusal(&window, "held keys"));
                        }
                        ensure_sole_keyboard_destination(pid, wid)?;
                        skylight::with_background_guard(pid, || {
                            skylight::with_focus_without_raise(pid, wid, || {
                                with_held_keys(
                                    &source,
                                    keys,
                                    |event| skylight::post_keyboard(pid, event),
                                    || control::wait(duration),
                                )
                            })
                        })
                    }
                    DeliveryMode::Foreground => skylight::with_foreground(pid, wid, |activated| {
                        control::wait(first_key_settle(activated))?;
                        with_held_keys(
                            &source,
                            keys,
                            |event| post_takeover_key(pid, wid, event),
                            || control::wait(duration),
                        )
                    }),
                }
            }
        }
    }

    /// Executes a foreground window batch under a single `with_foreground`
    /// focus lease and single cursor restoration, eliminating per-step focus
    /// flicker.
    pub(super) fn foreground_batch(
        &self,
        id: &str,
        steps: &[NativeBatchStep],
        stop_on_dialog: bool,
        capture: &MacCapture,
    ) -> CoreResult<NativeBatchOutcome> {
        let source = event_source(self.source_state)?;
        let window = capture.window(id)?;
        let (pid, wid) = window_identity(&window)?;
        let screen_sharing = process::is_screen_sharing(pid);
        // Pre-validate keycodes and Screen Sharing text before stealing focus.
        for step in steps {
            match step {
                NativeBatchStep::KeyChord(keys) => {
                    for &key in keys {
                        key_code(key)?;
                    }
                }
                NativeBatchStep::TypeText(text) if screen_sharing => {
                    physical_transitions(text)?;
                }
                _ => {}
            }
        }
        let prior_dialogs = if stop_on_dialog {
            window.pid.map(|u32_pid| {
                let ids: std::collections::HashSet<String> = capture
                    .windows()
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|w| w.pid == Some(u32_pid) && w.id != window.id)
                    .map(|w| w.id)
                    .collect();
                (u32_pid, ids)
            })
        } else {
            None
        };
        let has_pointer = steps.iter().any(NativeBatchStep::is_pointer);
        let mut batch_outcome = None;
        let mut run = || {
            skylight::with_foreground(pid, wid, |activated| {
                let activity = control::user_activity();
                let mut occluder = None;
                let mut key_settled = false;
                let mut completed = 0usize;
                let mut opened_dialogs = Vec::new();
                let step_result: CoreResult<()> = (|| {
                    for step in steps {
                        control::check()?;
                        match step {
                            NativeBatchStep::Pointer(event) => {
                                uncover(&window, pid, wid, event, &mut occluder)?;
                                skylight::require_front_window(pid, wid)?;
                                match event {
                                    PointerEvent::Scroll { x, y, dx, dy } => {
                                        let side = primer_side(&window, *x);
                                        global_scroll(&source, *x, *y, *dx, *dy, side, || {
                                            skylight::require_front_window(pid, wid)
                                        })?;
                                    }
                                    event => global_pointer(&source, event.clone(), false)?,
                                }
                            }
                            NativeBatchStep::TypeText(text) => {
                                if !key_settled {
                                    control::wait(first_key_settle(activated))?;
                                    key_settled = true;
                                }
                                if screen_sharing {
                                    let transitions = physical_transitions(text)?;
                                    skylight::require_front_window(pid, wid)?;
                                    post_bare_keys(&transitions)?;
                                } else {
                                    type_text(&source, text, |event| {
                                        post_takeover_key(pid, wid, event)
                                    })?;
                                }
                            }
                            NativeBatchStep::KeyChord(keys) => {
                                if !key_settled {
                                    control::wait(first_key_settle(activated))?;
                                    key_settled = true;
                                }
                                key_chord(&source, keys, |event| {
                                    post_takeover_key(pid, wid, event)
                                })?;
                            }
                            NativeBatchStep::Wait(duration) => {
                                control::wait(*duration)?;
                            }
                        }
                        completed += 1;
                        if !step.is_wait()
                            && let Some((u32_pid, prior)) = &prior_dialogs
                            && let Ok(windows) = capture.windows()
                        {
                            let opened = newly_opened_dialogs(windows, &window.id, *u32_pid, prior);
                            if !opened.is_empty() {
                                opened_dialogs = opened;
                                break;
                            }
                        }
                    }
                    Ok(())
                })();
                if step_result.is_ok() {
                    batch_outcome = Some(NativeBatchOutcome {
                        completed,
                        dialogs: opened_dialogs,
                    });
                }
                let Some(occluder) = occluder else {
                    return step_result;
                };
                let cleanup = if control::user_activity() == activity
                    && skylight::is_front_window(pid, wid)
                {
                    control::cleanup(|| ax::raise_window_id(occluder.pid, occluder.window))
                } else {
                    Ok(())
                };
                skylight::after_cleanup(step_result, cleanup)
            })
        };
        if has_pointer {
            preserving_cursor(&source, run)?;
        } else {
            run()?;
        }
        Ok(batch_outcome.unwrap_or(NativeBatchOutcome {
            completed: 0,
            dialogs: Vec::new(),
        }))
    }
}

fn window_identity(window: &DesktopWindow) -> CoreResult<(libc::pid_t, u32)> {
    let pid = window.pid.ok_or_else(|| {
        DesktopError::input_failed(format!("window {} has no owning process id", window.id))
    })?;
    let pid = i32::try_from(pid).map_err(|_| {
        DesktopError::input_failed(format!("window {} has an invalid process id", window.id))
    })?;
    let wid = window.id.parse::<u32>().map_err(|_| {
        DesktopError::invalid_target(format!("invalid macOS window id '{}'", window.id))
    })?;
    Ok((pid, wid))
}

fn screen_sharing_refusal(window: &DesktopWindow, dropped: &str) -> DesktopError {
    DesktopError::background_unavailable(format!(
        "window {} ({}) forwards only physical key transitions to the remote host and drops \
		 background {dropped}; retry with takeover:true or use ax actions",
        window.id, window.app,
    ))
}

/// Why process-scoped background keystrokes could reach a window other than
/// the target.
#[derive(Debug, PartialEq, Eq)]
enum KeyboardConflict {
    /// The target is not among the process's accessibility windows, so no
    /// claim about its key status can be proven.
    Unmapped,
    /// Other windows of the process could be the key window.
    Siblings(usize),
}

/// Refuses background keystrokes unless `wid` is provably the only window of
/// its process that can be key.
///
/// macOS posts key events to a *process*, which hands them to whichever window
/// it treats as key; unlike pointer events they carry no window id, and no
/// focus record or accessibility attribute reliably redirects that choice.
/// Candidates come from the process's accessibility windows, not
/// `WindowServer`'s list, which also holds the per-window compositor surfaces
/// of Chromium, Electron, and `WebKit` apps. `DesktopWindow::focused` cannot
/// disambiguate: it names only the active application's key window.
fn ensure_sole_keyboard_destination(pid: libc::pid_t, wid: u32) -> CoreResult<()> {
    let conflict = ax::window_records(pid).map_or(Some(KeyboardConflict::Unmapped), |records| {
        keyboard_conflict(wid, &records)
    });
    match conflict {
        None => Ok(()),
        Some(KeyboardConflict::Unmapped) => Err(DesktopError::background_unavailable(format!(
            "window {wid} is not among its application's accessibility windows, so background \
			 keystrokes cannot be proven to reach it; retry with takeover:true or use ax actions",
        ))),
        Some(KeyboardConflict::Siblings(siblings)) => {
            Err(DesktopError::background_unavailable(format!(
                "window {wid} shares its application with {siblings} other window(s); macOS delivers \
				 background keystrokes to whichever window the application treats as key, so retry \
				 with takeover:true or use ax actions",
            )))
        }
    }
}

fn keyboard_conflict(wid: u32, records: &[ax::AxWindowRecord]) -> Option<KeyboardConflict> {
    if !records.iter().any(|record| record.id == wid) {
        return Some(KeyboardConflict::Unmapped);
    }
    // A minimized window cannot be key; an unreadable state could be.
    let siblings = records
        .iter()
        .filter(|record| record.id != wid && record.minimized != Some(true))
        .count();
    (siblings > 0).then_some(KeyboardConflict::Siblings(siblings))
}

const fn pointer_kind(event: &PointerEvent) -> &'static str {
    match event {
        PointerEvent::Click { .. } => "click",
        PointerEvent::Move { .. } => "pointer move",
        PointerEvent::Drag { .. } => "drag",
        PointerEvent::Hold { .. } => "mouse hold",
        PointerEvent::Scroll { .. } => "scroll",
        PointerEvent::MouseDown { .. } => "mouse down",
        PointerEvent::MouseUp { .. } => "mouse up",
    }
}

/// Refuses background pointer input the target is known to drop or misplace,
/// before anything is posted.
fn background_guard(
    window: &DesktopWindow,
    pid: libc::pid_t,
    event: &PointerEvent,
) -> CoreResult<()> {
    let refuse = |reason: &str| {
        Err(DesktopError::background_unavailable(format!(
            "window {} ({}) {reason}; retry with takeover:true or use ax actions",
            window.id, window.app,
        )))
    };
    let kind = pointer_kind(event);
    match event {
        PointerEvent::Hold { .. }
        | PointerEvent::MouseDown { .. }
        | PointerEvent::MouseUp { .. } => {
            return refuse("cannot establish reliable background held-button capture on macOS");
        }
        PointerEvent::Drag { .. } => {
            return refuse(
                "cannot receive a background drag: pid-routed events neither move the pointer nor \
				 establish the pointer capture a drag needs on macOS",
            );
        }
        PointerEvent::Click { modifiers, .. } if *modifiers != Modifiers::default() => {
            return refuse(
                "cannot receive a background modified click: pid-routed events cannot establish live \
				 modifier-key state on macOS",
            );
        }
        _ => {}
    }
    let app = window.app.to_ascii_lowercase();
    if process::is_chromium(pid)
        && matches!(
            event,
            PointerEvent::Click {
                button: MouseButton::Right,
                ..
            }
        )
    {
        return refuse("coerces synthetic background right-click events to left-clicks");
    }
    let canvas_or_game = ["blender", "unity", "godot", "unreal"]
        .iter()
        .any(|name| app.contains(name));
    if canvas_or_game {
        return refuse(
            format!("drops background {kind} events in its canvas/game input stack").as_str(),
        );
    }
    match event {
        PointerEvent::Click { .. } if process::reads_hardware_pointer(pid) => refuse(
            "uses the Tk toolkit, which places clicks at the hardware pointer rather than the event \
			 location, so a background click would land wherever the user's pointer is",
        ),
        PointerEvent::Scroll { .. } if process::is_electron(pid) => {
            refuse("is an Electron app, whose renderer drops background wheel events")
        }
        _ => Ok(()),
    }
}

const LOCAL_EVENT_FILTER: CGEventFilterMask = CGEventFilterMask(kCGEventFilterMaskPermitAllEvents);
const SUPPRESSION_INTERVAL: CGEventSuppressionState =
    CGEventSuppressionState::EventSuppressionStateSuppressionInterval;
const REMOTE_MOUSE_DRAG: CGEventSuppressionState =
    CGEventSuppressionState::EventSuppressionStateRemoteMouseDrag;

/// Background pointer event fields, in `SkyLight`'s raw field numbering.
const FIELD_MOUSE_EVENT_NUMBER: u32 = 0;
const FIELD_CLICK_STATE: u32 = 1;
const FIELD_BUTTON_NUMBER: u32 = 3;
const FIELD_SUBTYPE: u32 = 7;
/// Target pid, checked by Chromium's synthetic-event filter.
const FIELD_TARGET_PID: u32 = 40;
const FIELD_WINDOW_NUMBER: u32 = 51;
/// Shared id that makes `WindowServer` coalesce one gesture's events.
const FIELD_CLICK_GROUP: u32 = 58;
const FIELD_WINDOW_UNDER_POINTER: u32 = 91;
const FIELD_WINDOW_UNDER_POINTER_THAT_CAN_HANDLE: u32 = 92;
/// `NSEventSubtypeTouch`.
const SUBTYPE_TOUCH: i64 = 3;

/// Lets `WindowServer` apply a pointer warp before HID input at the new
/// location, and lets the target consume a click before focus or the pointer
/// moves on.
const POINTER_SETTLE: Duration = Duration::from_millis(40);
/// Press-to-release gap: an `NSButton` press enters a tracking loop that can
/// miss a release arriving before its first poll.
const PRESS_GAP: Duration = Duration::from_millis(28);
const MULTI_CLICK_GAP: Duration = Duration::from_millis(80);
const KEY_GAP: Duration = Duration::from_millis(8);
/// How long raising an occluded target may take to become visible to
/// hit-testing.
const UNCOVER_TIMEOUT: Duration = Duration::from_millis(300);
/// Largest pixel delta per axis in one wheel event of an ordinary scroll.
const MAX_WHEEL_STEP: u32 = 30;
/// Upper bound on the wheel events of one scroll, which keeps the wheel train
/// under about 0.6 s; beyond 1200 px the events grow instead.
const MAX_WHEEL_EVENTS: u32 = 40;
/// Pacing between the wheel events of one scroll, roughly one 60 Hz frame
/// like a physical wheel's detents.
const WHEEL_STEP_GAP: Duration = Duration::from_millis(16);
/// Distances from the scroll point of the `MouseMoved` primer's moves, in
/// order. They lie on the side of the point facing the target window's
/// centre, and the farthest is hit-tested before a takeover scroll.
const PRIMER_OFFSETS: [f64; 3] = [2.0, 1.0, 0.0];
/// Spacing of the primer's moves.
const PRIMER_GAP: Duration = Duration::from_millis(20);
/// Wait after the primer for the surface under the pointer to take the new
/// position before the first wheel.
const PRIMER_SETTLE: Duration = Duration::from_millis(50);

#[cfg(test)]
fn source() -> CoreResult<CFRetained<CGEventSource>> {
    event_source(CGEventSourceStateID::HIDSystemState)
}

fn event_source(state: CGEventSourceStateID) -> CoreResult<CFRetained<CGEventSource>> {
    let source = CGEventSource::new(state).ok_or_else(|| {
        DesktopError::input_failed("failed to create a Quartz input event source")
    })?;
    CGEventSource::set_local_events_suppression_interval(Some(&source), 0.0);
    for state in [SUPPRESSION_INTERVAL, REMOTE_MOUSE_DRAG] {
        CGEventSource::set_local_events_filter_during_suppression_state(
            Some(&source),
            LOCAL_EVENT_FILTER,
            state,
        );
    }
    Ok(source)
}

fn modifier_flags(modifiers: Modifiers) -> CGEventFlags {
    let mut flags = CGEventFlags::empty();
    if modifiers.ctrl {
        flags |= CGEventFlags::MaskControl;
    }
    if modifiers.alt {
        flags |= CGEventFlags::MaskAlternate;
    }
    if modifiers.shift {
        flags |= CGEventFlags::MaskShift;
    }
    if modifiers.meta {
        flags |= CGEventFlags::MaskCommand;
    }
    flags
}

const fn button_types(
    button: MouseButton,
) -> (CGMouseButton, CGEventType, CGEventType, CGEventType, i64) {
    match button {
        MouseButton::Left => (
            CGMouseButton::Left,
            CGEventType::LeftMouseDown,
            CGEventType::LeftMouseUp,
            CGEventType::LeftMouseDragged,
            0,
        ),
        MouseButton::Right => (
            CGMouseButton::Right,
            CGEventType::RightMouseDown,
            CGEventType::RightMouseUp,
            CGEventType::RightMouseDragged,
            1,
        ),
        MouseButton::Middle => (
            CGMouseButton::Center,
            CGEventType::OtherMouseDown,
            CGEventType::OtherMouseUp,
            CGEventType::OtherMouseDragged,
            2,
        ),
    }
}

/// The window a background pointer or keyboard event is routed to.
#[derive(Clone, Copy)]
struct BackgroundRoute<'a> {
    source: &'a CGEventSource,
    pid: libc::pid_t,
    wid: u32,
    window: &'a DesktopWindow,
}

fn background_pointer(route: BackgroundRoute<'_>, event: PointerEvent) -> CoreResult<()> {
    match event {
        PointerEvent::Click {
            x,
            y,
            button: MouseButton::Left,
            count,
            ..
        } => skylight::with_focus_without_raise(route.pid, route.wid, || {
            background_left_click(route, x, y, count)
        }),
        PointerEvent::Click {
            x,
            y,
            button,
            count,
            ..
        } => background_button_click(route, x, y, button, count),
        PointerEvent::Move { x, y } => post_hover(route, x, y, click_group_id()),
        PointerEvent::Scroll { x, y, dx, dy } => background_scroll(route, x, y, dx, dy),
        PointerEvent::Drag { .. }
        | PointerEvent::Hold { .. }
        | PointerEvent::MouseDown { .. }
        | PointerEvent::MouseUp { .. } => Err(DesktopError::background_unavailable(format!(
            "window {} cannot receive a background drag/press on macOS; retry with takeover:true or \
				 use ax actions",
            route.wid
        ))),
    }
}

/// Background left click on the Chromium-compatible route: a hover primer at
/// the target, a press/release off-screen that satisfies Chromium's
/// user-activation gate without hitting any element, then the real presses.
///
/// Quartz event locations are global; the separate window-location field is
/// relative to the window's top-left, including its title bar. Chromium uses
/// that field for hit-testing even on the `SkyLight`-only route.
fn background_left_click(route: BackgroundRoute<'_>, x: f64, y: f64, count: u32) -> CoreResult<()> {
    let BackgroundRoute {
        source,
        pid,
        wid,
        window,
    } = route;
    let group = click_group_id();
    let target = CGPoint::new(x, y);
    let local = window_local(window, x, y);
    let offscreen = CGPoint::new(-1.0, -1.0);
    let post = |event_type: CGEventType,
                location: CGPoint,
                window_location: CGPoint,
                phase: i64,
                click_state: i64|
     -> CoreResult<()> {
        let event = mouse_event(source, event_type, location, CGMouseButton::Left)?;
        skylight::set_fields(
            &event,
            &[
                (FIELD_MOUSE_EVENT_NUMBER, phase),
                (FIELD_CLICK_STATE, click_state),
                (FIELD_BUTTON_NUMBER, 0),
                (FIELD_SUBTYPE, SUBTYPE_TOUCH),
                (FIELD_TARGET_PID, i64::from(pid)),
                (FIELD_WINDOW_NUMBER, i64::from(wid)),
                (FIELD_CLICK_GROUP, group),
                (FIELD_WINDOW_UNDER_POINTER, i64::from(wid)),
                (FIELD_WINDOW_UNDER_POINTER_THAT_CAN_HANDLE, i64::from(wid)),
            ],
        )?;
        skylight::set_window_location(&event, window_location)?;
        skylight::post_routed(pid, &event)
    };
    post(CGEventType::MouseMoved, target, local, 2, 0)?;
    control::wait(Duration::from_millis(15))?;
    post(CGEventType::LeftMouseDown, offscreen, offscreen, 1, 1)?;
    let result = control::wait(Duration::from_millis(1));
    let release = control::cleanup(|| post(CGEventType::LeftMouseUp, offscreen, offscreen, 2, 1));
    skylight::after_cleanup(result, release)?;
    control::wait(Duration::from_millis(100))?;
    let count = count.max(1);
    for click_state in 1..=count {
        post(
            CGEventType::LeftMouseDown,
            target,
            local,
            3,
            i64::from(click_state),
        )?;
        let result = control::wait(Duration::from_millis(1));
        let release = control::cleanup(|| {
            post(
                CGEventType::LeftMouseUp,
                target,
                local,
                3,
                i64::from(click_state),
            )
        });
        skylight::after_cleanup(result, release)?;
        if click_state < count {
            control::wait(MULTI_CLICK_GAP)?;
        }
    }
    Ok(())
}

/// Background right or middle click: a hover primer, then presses stamped with
/// their button number (a right press stamped as button 0 is handled as a left
/// press) and the window-routing fields that reach a non-key window.
fn background_button_click(
    route: BackgroundRoute<'_>,
    x: f64,
    y: f64,
    button: MouseButton,
    count: u32,
) -> CoreResult<()> {
    let BackgroundRoute { source, .. } = route;
    let group = click_group_id();
    let (cg_button, down, up, _, number) = button_types(button);
    post_hover(route, x, y, group)?;
    control::wait(Duration::from_millis(12))?;
    let count = count.max(1);
    for click_state in 1..=count {
        let press = mouse_event(source, down, CGPoint::new(x, y), cg_button)?;
        let release = mouse_event(source, up, CGPoint::new(x, y), cg_button)?;
        let result =
            post_window_pointer(route, &press, x, y, i64::from(click_state), number, group)
                .and_then(|()| control::wait(PRESS_GAP));
        let cleanup = control::cleanup(|| {
            post_window_pointer(route, &release, x, y, i64::from(click_state), number, group)
        });
        skylight::after_cleanup(result, cleanup)?;
        if click_state < count {
            control::wait(MULTI_CLICK_GAP)?;
        }
    }
    Ok(())
}

/// Moves the target window's notion of the pointer to `(x, y)`, so hover
/// state and the next press hit-test at the right view.
fn post_hover(route: BackgroundRoute<'_>, x: f64, y: f64, group: i64) -> CoreResult<()> {
    let source = route.source;
    let event = mouse_event(
        source,
        CGEventType::MouseMoved,
        CGPoint::new(x, y),
        CGMouseButton::Left,
    )?;
    post_window_pointer(route, &event, x, y, 0, 0, group)
}

/// Stamps the window-routing fields on a background pointer event and posts it
/// with `skylight::post_dual`. The window location is window-local, as the
/// public route expects.
fn post_window_pointer(
    route: BackgroundRoute<'_>,
    event: &CGEvent,
    x: f64,
    y: f64,
    click_state: i64,
    button_number: i64,
    group: i64,
) -> CoreResult<()> {
    let BackgroundRoute {
        pid, wid, window, ..
    } = route;
    skylight::set_fields(
        event,
        &[
            (FIELD_CLICK_STATE, click_state),
            (FIELD_BUTTON_NUMBER, button_number),
            (FIELD_SUBTYPE, SUBTYPE_TOUCH),
            (FIELD_TARGET_PID, i64::from(pid)),
            (FIELD_WINDOW_NUMBER, i64::from(wid)),
            (FIELD_CLICK_GROUP, group),
            (FIELD_WINDOW_UNDER_POINTER, i64::from(wid)),
            (FIELD_WINDOW_UNDER_POINTER_THAT_CAN_HANDLE, i64::from(wid)),
        ],
    )?;
    skylight::set_window_location(event, window_local(window, x, y))?;
    skylight::post_dual(pid, event)
}

fn background_scroll(
    route: BackgroundRoute<'_>,
    x: f64,
    y: f64,
    dx: f64,
    dy: f64,
) -> CoreResult<()> {
    let BackgroundRoute {
        source,
        pid,
        wid,
        window,
    } = route;
    let wheel_x = finite_i32(dx, "horizontal scroll delta")?;
    let wheel_y = finite_i32(dy, "vertical scroll delta")?;
    // A stale hover location makes a nested scroller miss the wheel even though
    // the event reaches the process.
    post_hover(route, x, y, click_group_id())?;
    control::wait(Duration::from_millis(12))?;
    let event = CGEvent::new_scroll_wheel_event2(
        Some(source),
        CGScrollEventUnit::Pixel,
        2,
        wheel_y,
        wheel_x,
        0,
    )
    .ok_or_else(|| DesktopError::input_failed("failed to create a Quartz scroll event"))?;
    CGEvent::set_flags(Some(&event), CGEventFlags::empty());
    CGEvent::set_location(Some(&event), CGPoint::new(x, y));
    skylight::set_fields(
        &event,
        &[
            (FIELD_TARGET_PID, i64::from(pid)),
            (FIELD_WINDOW_NUMBER, i64::from(wid)),
            (FIELD_WINDOW_UNDER_POINTER, i64::from(wid)),
            (FIELD_WINDOW_UNDER_POINTER_THAT_CAN_HANDLE, i64::from(wid)),
        ],
    )?;
    skylight::set_window_location(&event, window_local(window, x, y))?;
    skylight::post_dual(pid, &event)
}

/// A pointer event whose flags carry no modifiers: a `HIDSystemState` source
/// would otherwise inherit whatever the user is physically holding.
fn mouse_event(
    source: &CGEventSource,
    event_type: CGEventType,
    location: CGPoint,
    button: CGMouseButton,
) -> CoreResult<CFRetained<CGEvent>> {
    let event = CGEvent::new_mouse_event(Some(source), event_type, location, button)
        .ok_or_else(|| DesktopError::input_failed("failed to create a Quartz pointer event"))?;
    CGEvent::set_flags(Some(&event), CGEventFlags::empty());
    Ok(event)
}

fn window_local(window: &DesktopWindow, x: f64, y: f64) -> CGPoint {
    CGPoint::new(x - f64::from(window.x), y - f64::from(window.y))
}

fn click_group_id() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos()
        .into()
}

fn background_type(source: &CGEventSource, pid: libc::pid_t, text: &str) -> CoreResult<()> {
    type_text(source, text, |event| skylight::post_keyboard(pid, event))?;
    // Both background focus wrappers can pass through without settling.
    control::wait(KEY_GAP)
}

fn global_type(source: &CGEventSource, text: &str) -> CoreResult<()> {
    type_text(source, text, post_global)?;
    control::wait(KEY_GAP)
}

fn post_takeover_key(pid: libc::pid_t, wid: u32, event: &CGEvent) -> CoreResult<()> {
    if matches!(CGEvent::r#type(Some(event)), CGEventType::KeyDown) {
        // Stop rather than typing into a newly user-selected app/window. Key
        // releases must still pass through so held modifiers do not leak.
        skylight::require_front_window(pid, wid)?;
    }
    post_global(event)
}

/// Splits `text` into extended grapheme clusters: a base character followed by
/// combining marks, variation selectors, emoji modifiers, ZWJ-joined
/// sequences, and pairs of regional indicators.
fn graphemes_str(text: &str) -> Vec<&str> {
    const ZWJ: char = '\u{200D}';
    fn is_regional(character: char) -> bool {
        matches!(character, '\u{1F1E6}'..='\u{1F1FF}')
    }
    fn extends(character: char) -> bool {
        matches!(
            character,
            '\u{0300}'..='\u{036F}'
                | '\u{1AB0}'..='\u{1AFF}'
                | '\u{1DC0}'..='\u{1DFF}'
                | '\u{20D0}'..='\u{20FF}'
                | '\u{FE00}'..='\u{FE0F}'
                | '\u{FE20}'..='\u{FE2F}'
                | '\u{1F3FB}'..='\u{1F3FF}'
                | '\u{E0020}'..='\u{E007F}'
                | '\u{E0100}'..='\u{E01EF}'
        )
    }
    let mut clusters = Vec::new();
    let mut start = 0;
    let mut previous: Option<char> = None;
    // Length of the regional-indicator run ending at the previous character.
    let mut regional_run = 0usize;
    for (index, character) in text.char_indices() {
        if let Some(prior) = previous {
            let joins = extends(character)
                || character == ZWJ
                || prior == ZWJ
                || (is_regional(prior) && is_regional(character) && regional_run % 2 == 1);
            if !joins {
                clusters.push(&text[start..index]);
                start = index;
            }
        }
        regional_run = if is_regional(character) {
            regional_run + 1
        } else {
            0
        };
        previous = Some(character);
    }
    if previous.is_some() {
        clusters.push(&text[start..]);
    }
    clusters
}

/// Pace transitions, leaving the final release to the caller's settle wait
/// (`with_foreground` already waits 40 ms before handing back focus).
fn type_text(
    source: &CGEventSource,
    text: &str,
    mut post: impl FnMut(&CGEvent) -> CoreResult<()>,
) -> CoreResult<()> {
    let mut first = true;
    for value in graphemes_str(text) {
        let mut characters = value.chars().peekable();
        while characters.peek().is_some() {
            if first {
                control::check()?;
                first = false;
            } else {
                control::wait(KEY_GAP)?;
            }
            // Quartz keyboard events carry at most 20 UTF-16 units. Keep
            // ordinary graphemes intact and never split a surrogate pair.
            let mut units = [0u16; 20];
            let mut length = 0;
            while let Some(&character) = characters.peek() {
                if length + character.len_utf16() > units.len() {
                    break;
                }
                length += character.encode_utf16(&mut units[length..]).len();
                characters.next();
            }
            let press = CGEvent::new_keyboard_event(Some(source), 0, true).ok_or_else(|| {
                DesktopError::input_failed("failed to create a Quartz keyboard event")
            })?;
            let release = CGEvent::new_keyboard_event(Some(source), 0, false).ok_or_else(|| {
                DesktopError::input_failed("failed to create a Quartz keyboard event")
            })?;
            for event in [&press, &release] {
                // SAFETY: `units` contains `length` initialized UTF-16 units and
                // remains live through the synchronous setter.
                unsafe {
                    CGEvent::keyboard_set_unicode_string(Some(event), length as _, units.as_ptr())
                };
                CGEvent::set_flags(Some(event), CGEventFlags::empty());
            }
            let result = post(&press).and_then(|()| control::wait(KEY_GAP));
            let cleanup = control::cleanup(|| post(&release));
            skylight::after_cleanup(result, cleanup)?;
        }
    }
    control::check()
}

/// Wait before the first foreground keystroke: a surface that was just
/// activated drops keys until it re-arms its input handling (remote-desktop
/// clients re-grab the keyboard over hundreds of milliseconds), and even an
/// already-front one eats a key sent the instant focus settles.
const fn first_key_settle(activated: bool) -> Duration {
    if activated {
        Duration::from_millis(200)
    } else {
        Duration::from_millis(20)
    }
}

/// Physical key transitions `(keycode, down)` that type `text` on a US layout,
/// with Shift pressed around shifted characters. Fails for the whole text
/// before anything is posted when a character has no physical key.
fn physical_transitions(text: &str) -> CoreResult<Vec<(u16, bool)>> {
    let shift = key_code(KeyName::Shift)?;
    let mut transitions = Vec::with_capacity(text.len() * 2);
    for character in text.chars() {
        control::check()?;
        let (code, shifted) = physical_key(character).ok_or_else(|| {
			DesktopError::invalid_key(format!(
				"Screen Sharing needs physical key transitions and '{character}' has no key on the US \
				 layout; no text was typed"
			))
		})?;
        if shifted {
            transitions.push((shift, true));
        }
        transitions.push((code, true));
        transitions.push((code, false));
        if shifted {
            transitions.push((shift, false));
        }
    }
    Ok(transitions)
}

fn physical_key(character: char) -> Option<(u16, bool)> {
    let named = match character {
        '\n' | '\r' => Some(KeyName::Enter),
        '\t' => Some(KeyName::Tab),
        ' ' => Some(KeyName::Space),
        _ => None,
    };
    if let Some(key) = named {
        return key_code(key).ok().map(|code| (code, false));
    }
    let (base, shifted) = match character {
        'A'..='Z' => (character.to_ascii_lowercase(), true),
        '_' => ('-', true),
        '+' => ('=', true),
        '{' => ('[', true),
        '}' => (']', true),
        '|' => ('\\', true),
        ':' => (';', true),
        '"' => ('\'', true),
        '<' => (',', true),
        '>' => ('.', true),
        '?' => ('/', true),
        '~' => ('`', true),
        '!' => ('1', true),
        '@' => ('2', true),
        '#' => ('3', true),
        '$' => ('4', true),
        '%' => ('5', true),
        '^' => ('6', true),
        '&' => ('7', true),
        '*' => ('8', true),
        '(' => ('9', true),
        ')' => ('0', true),
        _ => (character, false),
    };
    char_key_code(base).ok().map(|code| (code, shifted))
}

/// Posts bare key transitions at the HID tap: a null source and no flag or
/// Unicode overrides, so `CoreGraphics` derives modifier state from the
/// transitions exactly as for a hardware keyboard.
fn post_bare_keys(transitions: &[(u16, bool)]) -> CoreResult<()> {
    let post = |code, down| {
        control::check()?;
        let event = CGEvent::new_keyboard_event(None, code, down).ok_or_else(|| {
            DesktopError::input_failed("failed to create a Quartz keyboard event")
        })?;
        post_global(&event)
    };
    let mut held = [false; 128];
    let result = (|| -> CoreResult<()> {
        // The final transition is covered by with_foreground's settle wait.
        for (index, &(code, down)) in transitions.iter().enumerate() {
            if index > 0 {
                control::wait(KEY_GAP)?;
            }
            post(code, down)?;
            held[usize::from(code)] = down;
        }
        control::check()
    })();
    let cleanup = control::cleanup(|| {
        let mut result = Ok(());
        for (code, down) in held.into_iter().enumerate().rev() {
            if down {
                result = skylight::after_cleanup(result, post(code as u16, false));
            }
        }
        result
    });
    skylight::after_cleanup(result, cleanup)
}

fn background_chord(source: &CGEventSource, pid: libc::pid_t, keys: &[KeyName]) -> CoreResult<()> {
    key_chord(source, keys, |event| skylight::post_keyboard(pid, event))
}

fn global_chord(source: &CGEventSource, keys: &[KeyName]) -> CoreResult<()> {
    key_chord(source, keys, post_global)
}

fn key_chord(
    source: &CGEventSource,
    keys: &[KeyName],
    post: impl FnMut(&CGEvent) -> CoreResult<()>,
) -> CoreResult<()> {
    if keys.is_empty() {
        return Err(DesktopError::invalid_key("key chord must not be empty"));
    }
    with_held_keys(source, keys, post, control::check)
}

fn with_held_keys(
    source: &CGEventSource,
    keys: &[KeyName],
    mut post: impl FnMut(&CGEvent) -> CoreResult<()>,
    body: impl FnOnce() -> CoreResult<()>,
) -> CoreResult<()> {
    for &key in keys {
        key_code(key)?;
    }
    let mut active = Modifiers::default();
    let mut pressed = 0;
    let mut result = Ok(());
    // The attempted key counts as pressed before it posts: a failed post may
    // still have reached the target, and its release clears its modifier flag
    // before the held keys' releases carry `active` (unlike `hold_keys`).
    for &key in keys {
        if let Err(error) = control::check() {
            result = Err(error);
            break;
        }
        update_modifier(&mut active, key, true);
        pressed += 1;
        if let Err(error) = control::check()
            .and_then(|()| post_key(source, key, true, modifier_flags(active), &mut post))
            .and_then(|()| control::wait(KEY_GAP))
        {
            // BackgroundUnavailable refuses before posting anything; do not
            // release a key that was never sent and trigger a second error.
            if error.code == ErrorCode::BackgroundUnavailable {
                update_modifier(&mut active, key, false);
                pressed -= 1;
            }
            result = Err(error);
            break;
        }
    }
    if result.is_ok() {
        result = body();
    }
    let cleanup = control::cleanup(|| {
        let mut cleanup = Ok(());
        for &key in keys[..pressed].iter().rev() {
            update_modifier(&mut active, key, false);
            let release = post_key(source, key, false, modifier_flags(active), &mut post);
            cleanup = skylight::after_cleanup(cleanup, release);
        }
        cleanup
    });
    skylight::after_cleanup(result, cleanup)
}

fn post_key(
    source: &CGEventSource,
    key: KeyName,
    down: bool,
    flags: CGEventFlags,
    post: &mut impl FnMut(&CGEvent) -> CoreResult<()>,
) -> CoreResult<()> {
    let code = key_code(key)?;
    let event = CGEvent::new_keyboard_event(Some(source), code, down)
        .ok_or_else(|| DesktopError::input_failed("failed to create a Quartz keyboard event"))?;
    CGEvent::set_flags(Some(&event), flags);
    post(&event)
}

const fn update_modifier(modifiers: &mut Modifiers, key: KeyName, down: bool) {
    match key {
        KeyName::Ctrl => modifiers.ctrl = down,
        KeyName::Alt => modifiers.alt = down,
        KeyName::Shift => modifiers.shift = down,
        KeyName::Meta => modifiers.meta = down,
        _ => {}
    }
}

fn key_code(key: KeyName) -> CoreResult<u16> {
    let code = match key {
        KeyName::Ctrl => 59,
        KeyName::Alt => 58,
        KeyName::Shift => 56,
        KeyName::Meta => 55,
        KeyName::Enter => 36,
        KeyName::Escape => 53,
        KeyName::Tab => 48,
        KeyName::Space => 49,
        KeyName::Backspace => 51,
        KeyName::Delete => 117,
        KeyName::Insert => 114,
        KeyName::Home => 115,
        KeyName::End => 119,
        KeyName::PageUp => 116,
        KeyName::PageDown => 121,
        KeyName::Up => 126,
        KeyName::Down => 125,
        KeyName::Left => 123,
        KeyName::Right => 124,
        KeyName::CapsLock => 57,
        KeyName::NumLock => 71,
        KeyName::PrintScreen => 105,
        KeyName::F1 => 122,
        KeyName::F2 => 120,
        KeyName::F3 => 99,
        KeyName::F4 => 118,
        KeyName::F5 => 96,
        KeyName::F6 => 97,
        KeyName::F7 => 98,
        KeyName::F8 => 100,
        KeyName::F9 => 101,
        KeyName::F10 => 109,
        KeyName::F11 => 103,
        KeyName::F12 => 111,
        KeyName::F13 => 105,
        KeyName::F14 => 107,
        KeyName::F15 => 113,
        KeyName::F16 => 106,
        KeyName::F17 => 64,
        KeyName::F18 => 79,
        KeyName::F19 => 80,
        KeyName::F20 => 90,
        KeyName::F21 | KeyName::F22 | KeyName::F23 | KeyName::F24 => {
            return Err(DesktopError::invalid_key(
                "F21-F24 have no macOS virtual keycode; no key was sent",
            ));
        }
        KeyName::Char(character) => char_key_code(character)?,
    };
    Ok(code)
}

fn char_key_code(character: char) -> CoreResult<u16> {
    let normalized = character.to_ascii_lowercase();
    let code = match normalized {
        'a' => 0,
        's' => 1,
        'd' => 2,
        'f' => 3,
        'h' => 4,
        'g' => 5,
        'z' => 6,
        'x' => 7,
        'c' => 8,
        'v' => 9,
        'b' => 11,
        'q' => 12,
        'w' => 13,
        'e' => 14,
        'r' => 15,
        'y' => 16,
        't' => 17,
        '1' => 18,
        '2' => 19,
        '3' => 20,
        '4' => 21,
        '6' => 22,
        '5' => 23,
        '=' => 24,
        '9' => 25,
        '7' => 26,
        '-' => 27,
        '8' => 28,
        '0' => 29,
        ']' => 30,
        'o' => 31,
        'u' => 32,
        '[' => 33,
        'i' => 34,
        'p' => 35,
        'l' => 37,
        'j' => 38,
        '\'' => 39,
        'k' => 40,
        ';' => 41,
        '\\' => 42,
        ',' => 43,
        '/' => 44,
        'n' => 45,
        'm' => 46,
        '.' => 47,
        '`' => 50,
        _ => {
            return Err(DesktopError::invalid_key(format!(
                "key '{character}' has no macOS virtual keycode"
            )));
        }
    };
    Ok(code)
}

/// Delivers real HID pointer input to `window` while it is the frontmost key
/// window, then restores focus, any known covering window, and the user's
/// pointer. Raising a single covering window is not an exact z-order snapshot.
fn foreground_pointer(
    source: &CGEventSource,
    window: &DesktopWindow,
    pid: libc::pid_t,
    wid: u32,
    event: PointerEvent,
) -> CoreResult<()> {
    preserving_cursor(source, || {
        skylight::with_foreground(pid, wid, |_| {
            let activity = control::user_activity();
            let mut occluder = None;
            let result = uncover(window, pid, wid, &event, &mut occluder)
                .and_then(|()| skylight::require_front_window(pid, wid))
                .and_then(|()| match event {
                    PointerEvent::Scroll { x, y, dx, dy } => {
                        let side = primer_side(window, x);
                        global_scroll(source, x, y, dx, dy, side, || {
                            skylight::require_front_window(pid, wid)
                        })
                    }
                    // with_foreground already settles for 40 ms, unless we
                    // must let a click land before re-raising an occluder here.
                    event => global_pointer(source, event, occluder.is_some()),
                });
            // Capture before raising, so even a failed raise/re-hit-test retains
            // the restoration token. Never reorder over a user-selected app.
            let Some(occluder) = occluder else {
                return result;
            };
            let cleanup =
                if control::user_activity() == activity && skylight::is_front_window(pid, wid) {
                    control::cleanup(|| ax::raise_window_id(occluder.pid, occluder.window))
                } else {
                    Ok(())
                };
            skylight::after_cleanup(result, cleanup)
        })
    })
}

/// A window that covered part of a takeover target until the target was
/// raised over it.
struct Occluder {
    pid: libc::pid_t,
    window: u32,
}

/// Makes sure every point `event` hits lands on the target window.
///
/// HID input goes to whatever surface is frontmost at the point, and making
/// the target key does not raise it, so a covered target would hand the input
/// to the window above it. The target is raised when anything covers one of
/// the points and the input refuses if it stays covered. Missing hit-test
/// ownership is not evidence that input can safely hit the target.
fn uncover(
    window: &DesktopWindow,
    pid: libc::pid_t,
    wid: u32,
    event: &PointerEvent,
    occluder: &mut Option<Occluder>,
) -> CoreResult<()> {
    let points = event_points(window, event);
    let covering = || -> CoreResult<Option<ax::PointOwner>> {
        let mut first = None;
        for (x, y) in points.into_iter().flatten() {
            control::check()?;
            let owner = ax::point_owner(x, y).ok_or_else(|| {
				DesktopError::input_failed(format!(
					"cannot determine which window owns takeover point ({x}, {y}); no input was sent"
				))
			})?;
            if owner.window.is_none() {
                return Err(DesktopError::input_failed(
                    "takeover point has no identifiable native window; no input was sent",
                ));
            }
            if covers(&owner, pid, wid) && first.is_none() {
                first = Some(owner);
            }
        }
        Ok(first)
    };
    let Some(first) = covering()? else {
        return Ok(());
    };
    *occluder = first.window.map(|window| Occluder {
        pid: first.pid,
        window,
    });
    // Some windows do not support AXRaise (iPhone Mirroring answers
    // kAXErrorActionUnsupported) yet come forward on their own shortly after
    // activation, so a failed raise is not final: the re-hit-test decides.
    control::check()?;
    let raise_error = ax::MacAx::new().raise(window).err();
    let deadline = Instant::now() + UNCOVER_TIMEOUT;
    loop {
        match covering()? {
            None => return Ok(()),
            Some(owner) if Instant::now() >= deadline => {
                let raise = raise_error.map_or_else(String::new, |error| format!(" ({error})"));
                return Err(DesktopError::input_failed(format!(
                    "window {wid} stays covered by process {} at the takeover input point{raise}, so \
					 the input would land on the covering window; no input was sent",
                    owner.pid,
                )));
            }
            Some(_) => control::wait(Duration::from_millis(20))?,
        }
    }
}

/// Whether the surface at a point belongs to something other than the target
/// window. A same-process panel or unknown window id is not exact ownership.
fn covers(owner: &ax::PointOwner, pid: libc::pid_t, wid: u32) -> bool {
    owner.pid != pid || owner.window != Some(wid)
}

/// The global points a pointer event hits first and last. A scroll's primer
/// starts beside the scroll point.
fn event_points(window: &DesktopWindow, event: &PointerEvent) -> [Option<(f64, f64)>; 2] {
    match event {
        PointerEvent::Click { x, y, .. }
        | PointerEvent::Hold { x, y, .. }
        | PointerEvent::MouseDown { x, y, .. }
        | PointerEvent::MouseUp { x, y, .. }
        | PointerEvent::Move { x, y } => [Some((*x, *y)), None],
        PointerEvent::Scroll { x, y, .. } => [
            Some((primer_side(window, *x).mul_add(PRIMER_OFFSETS[0], *x), *y)),
            Some((*x, *y)),
        ],
        PointerEvent::Drag { path, .. } => [path.first().copied(), path.last().copied()],
    }
}

/// The horizontal direction from a scroll point toward the centre of
/// `window`, where the primer starts: `1.0` right, `-1.0` left.
fn primer_side(window: &DesktopWindow, x: f64) -> f64 {
    if x < f64::from(window.x) + f64::from(window.width) / 2.0 {
        1.0
    } else {
        -1.0
    }
}

/// Runs HID-tap pointer input for a window target, then warps the user's
/// cursor back to where it was.
///
/// Foreground delivery must post at the HID tap (canvas/game toolkits drop
/// pid-routed events), which moves the real cursor; without the warp back it
/// stays wherever the agent last clicked. `action` must include its own settle
/// delay (see [`skylight::with_foreground`]) so the target consumes the events
/// before the warp: warps generate no events, so the target keeps its hover and
/// click state. Desktop-root input is left alone because it is meant to drive
/// the user's pointer.
fn preserving_cursor(
    source: &CGEventSource,
    action: impl FnOnce() -> CoreResult<()>,
) -> CoreResult<()> {
    let activity = control::user_activity();
    let prior = CGEvent::new(Some(source))
        .ok_or_else(|| DesktopError::input_failed("failed to read the Quartz cursor location"))?;
    let prior = CGEvent::location(Some(&prior));
    let result = action();
    // Attempt both operations even if one fails, and distinguish restoration
    // failure from non-delivery so callers do not blindly repeat the action.
    // A physical takeover owns the new cursor position. Still re-couple
    // local mouse input, even when the operation was interrupted.
    let warp = if control::user_activity() == activity {
        cursor_result(CGWarpMouseCursorPosition(prior))
    } else {
        Ok(())
    };
    let associate = cursor_result(CGAssociateMouseAndMouseCursorPosition(true));
    let cleanup = warp.and(associate).map_err(|error| {
        DesktopError::input_failed(format!("restoring the user's cursor failed ({error:?})"))
    });
    skylight::after_cleanup(result, cleanup)
}

fn cursor_result(status: CGError) -> Result<(), CGError> {
    if status == CGError::Success {
        Ok(())
    } else {
        Err(status)
    }
}

/// Moves the real pointer to `point` before HID input there, since `AppKit`
/// hit-tests some clicks and pointer captures against the actual cursor
/// rather than the event location.
fn warp_pointer(point: CGPoint) -> CoreResult<()> {
    control::check()?;
    cursor_result(CGWarpMouseCursorPosition(point)).map_err(|error| {
        DesktopError::input_failed(format!(
            "moving the cursor to the target failed ({error:?})"
        ))
    })?;
    // Re-couples the mouse-delta stream so the next event hit-tests at the
    // warped point instead of freezing local input.
    cursor_result(CGAssociateMouseAndMouseCursorPosition(true)).map_err(|error| {
        DesktopError::input_failed(format!("re-coupling the cursor failed ({error:?})"))
    })?;
    control::wait(POINTER_SETTLE)
}

/// Holds `modifiers` as physical key transitions on the HID queue around
/// `gesture`, releasing them in reverse order even when it fails. Flag bits
/// on the pointer events alone do not establish modifier state for every
/// `AppKit` view.
fn with_global_modifiers<T>(
    source: &CGEventSource,
    modifiers: Modifiers,
    gesture: impl FnOnce(CGEventFlags) -> CoreResult<T>,
) -> CoreResult<T> {
    const ORDER: [KeyName; 4] = [KeyName::Ctrl, KeyName::Alt, KeyName::Shift, KeyName::Meta];
    let mut held = Modifiers::default();
    let result = (|| {
        for key in ORDER {
            if !modifier_held(modifiers, key) {
                continue;
            }
            control::check()?;
            update_modifier(&mut held, key, true);
            post_key(source, key, true, modifier_flags(held), &mut post_global)?;
            control::wait(KEY_GAP)?;
        }
        gesture(modifier_flags(held))
    })();
    let release = control::cleanup(|| {
        let mut result = Ok(());
        for key in ORDER.into_iter().rev() {
            if modifier_held(held, key) {
                update_modifier(&mut held, key, false);
                result = skylight::after_cleanup(
                    result,
                    post_key(source, key, false, modifier_flags(held), &mut post_global),
                );
            }
        }
        result
    });
    skylight::after_cleanup(result, release)
}

const fn modifier_held(modifiers: Modifiers, key: KeyName) -> bool {
    match key {
        KeyName::Ctrl => modifiers.ctrl,
        KeyName::Alt => modifiers.alt,
        KeyName::Shift => modifiers.shift,
        KeyName::Meta => modifiers.meta,
        _ => false,
    }
}

fn global_pointer(
    source: &CGEventSource,
    event: PointerEvent,
    settle_click: bool,
) -> CoreResult<()> {
    match event {
        PointerEvent::Click {
            x,
            y,
            button,
            count,
            modifiers,
        } => {
            let point = point(x, y)?;
            let (cg_button, down, up, _, number) = button_types(button);
            warp_pointer(point)?;
            let result = with_global_modifiers(source, modifiers, |flags| {
                if flags != CGEventFlags::empty() {
                    // Primes cursor tracking with the modifiers down so a modified
                    // press extends the existing selection.
                    post_global_mouse(
                        source,
                        CGEventType::MouseMoved,
                        CGMouseButton::Left,
                        point,
                        0,
                        0,
                        flags,
                    )?;
                    control::wait(Duration::from_millis(12))?;
                }
                let count = count.max(1);
                for click_state in 1..=count {
                    post_global_mouse(
                        source,
                        down,
                        cg_button,
                        point,
                        i64::from(click_state),
                        number,
                        flags,
                    )?;
                    let result = control::wait(PRESS_GAP);
                    let release = control::cleanup(|| {
                        post_global_mouse(
                            source,
                            up,
                            cg_button,
                            point,
                            i64::from(click_state),
                            number,
                            flags,
                        )
                    });
                    skylight::after_cleanup(result, release)?;
                    if click_state < count {
                        control::wait(MULTI_CLICK_GAP)?;
                    }
                }
                Ok(())
            });
            result?;
            if settle_click {
                control::wait(POINTER_SETTLE)?;
            }
            Ok(())
        }
        PointerEvent::Move { x, y } => post_global_mouse(
            source,
            CGEventType::MouseMoved,
            CGMouseButton::Left,
            point(x, y)?,
            0,
            0,
            CGEventFlags::empty(),
        ),
        PointerEvent::Drag {
            path,
            button,
            modifiers,
            mut keys,
        } => {
            control::add_modifiers(&mut keys, modifiers);
            global_drag(&path, button, &keys, source)
        }
        PointerEvent::Hold {
            x,
            y,
            button,
            keys,
            duration,
        } => {
            let point = point(x, y)?;
            let (cg_button, down, up, _, number) = button_types(button);
            for &key in &keys {
                key_code(key)?;
            }
            warp_pointer(point)?;
            let flags = held_flags(&keys);
            with_held_keys(source, &keys, post_global, || {
                control::bounded_hold(duration, |pressed| {
                    post_global_mouse(
                        source,
                        if pressed { down } else { up },
                        cg_button,
                        point,
                        1,
                        number,
                        flags,
                    )
                })
            })
        }
        // The desktop root has no window to stay inside; approach from the left.
        PointerEvent::Scroll { x, y, dx, dy } => {
            global_scroll(source, x, y, dx, dy, -1.0, || Ok(()))
        }
        PointerEvent::MouseDown {
            x,
            y,
            button,
            modifiers,
        } => {
            let point = point(x, y)?;
            let (cg_button, down, _, _, number) = button_types(button);
            warp_pointer(point)?;
            let flags = modifier_flags(modifiers);
            post_global_mouse(source, down, cg_button, point, 1, number, flags)
        }
        PointerEvent::MouseUp {
            x,
            y,
            button,
            modifiers,
        } => {
            let point = point(x, y)?;
            let (cg_button, _, up, _, number) = button_types(button);
            warp_pointer(point)?;
            let flags = modifier_flags(modifiers);
            post_global_mouse(source, up, cg_button, point, 1, number, flags)
        }
    }
}

/// HID wheel scroll at `(x, y)` with the real pointer primed there from the
/// `approach` side (`1.0` right, `-1.0` left).
///
/// The delta goes out as `wheel_steps` paced `WHEEL_STEP_GAP` apart, and
/// `before_wheel` runs before each wheel event so a takeover can stop once the
/// target loses focus instead of scrolling whatever window is under the
/// pointer by then.
fn global_scroll(
    source: &CGEventSource,
    x: f64,
    y: f64,
    dx: f64,
    dy: f64,
    approach: f64,
    mut before_wheel: impl FnMut() -> CoreResult<()>,
) -> CoreResult<()> {
    let point = point(x, y)?;
    let steps = wheel_steps(
        finite_i32(dx, "horizontal scroll delta")?,
        finite_i32(dy, "vertical scroll delta")?,
    );
    if steps.is_empty() {
        return Ok(());
    }
    // Wheel events go to the window under the real pointer.
    warp_pointer(point)?;
    prime_pointer(source, point, approach)?;
    for (index, &(wheel_x, wheel_y)) in steps.iter().enumerate() {
        if index > 0 {
            control::wait(WHEEL_STEP_GAP)?;
        }
        before_wheel()?;
        let event = CGEvent::new_scroll_wheel_event2(
            Some(source),
            CGScrollEventUnit::Pixel,
            2,
            wheel_y,
            wheel_x,
            0,
        )
        .ok_or_else(|| DesktopError::input_failed("failed to create a Quartz scroll event"))?;
        CGEvent::set_flags(Some(&event), CGEventFlags::empty());
        CGEvent::set_location(Some(&event), point);
        post_global(&event)?;
    }
    Ok(())
}

/// Posts real `MouseMoved` events `PRIMER_OFFSETS` away from `point` on
/// `side`, ending at `point`.
///
/// A warp moves the cursor without generating any pointer event, and
/// pixel-forwarding surfaces such as iPhone Mirroring only route wheel input
/// to the view under a pointer position they have been sent since their last
/// activation. Without this, a just-activated surface drops the wheel.
fn prime_pointer(source: &CGEventSource, point: CGPoint, side: f64) -> CoreResult<()> {
    for (index, offset) in PRIMER_OFFSETS.into_iter().enumerate() {
        if index > 0 {
            control::wait(PRIMER_GAP)?;
        }
        post_global_mouse(
            source,
            CGEventType::MouseMoved,
            CGMouseButton::Left,
            CGPoint::new(side.mul_add(offset, point.x), point.y),
            0,
            0,
            CGEventFlags::empty(),
        )?;
    }
    control::wait(PRIMER_SETTLE)?;
    Ok(())
}

/// Splits a pixel scroll into at most `MAX_WHEEL_EVENTS` wheel events whose
/// deltas sum exactly to `(dx, dy)`, each at most `MAX_WHEEL_STEP` pixels per
/// axis unless the distance needs more than `MAX_WHEEL_EVENTS` such events.
///
/// Surfaces that forward wheels to another device cap the distance of one
/// event (iPhone Mirroring moves about 99 points however large it is); in the
/// `AppKit` scroll views measured, per-event pixel deltas add up.
fn wheel_steps(dx: i32, dy: i32) -> Vec<(i32, i32)> {
    let count = dx
        .unsigned_abs()
        .max(dy.unsigned_abs())
        .div_ceil(MAX_WHEEL_STEP)
        .min(MAX_WHEEL_EVENTS);
    // `index <= count` keeps each share between 0 and `total`, so it fits i32.
    let share =
        |total: i32, index: u32| (i64::from(total) * i64::from(index) / i64::from(count)) as i32;
    (0..count)
        .map(|index| {
            (
                share(dx, index + 1) - share(dx, index),
                share(dy, index + 1) - share(dy, index),
            )
        })
        .collect()
}

fn held_flags(keys: &[KeyName]) -> CGEventFlags {
    modifier_flags(control::key_modifiers(keys))
}

/// HID drag along `path` with the real pointer following it.
///
/// Events come from a `CombinedSessionState` source, so `WindowServer` carries
/// the pressed button from the press through every drag event instead of
/// reading each one against the idle hardware state, and they carry the
/// click state and pressure a hardware drag has.
fn global_drag(
    path: &[(f64, f64)],
    button: MouseButton,
    keys: &[KeyName],
    hid_source: &CGEventSource,
) -> CoreResult<()> {
    if path.len() < 2 {
        return Err(DesktopError::input_failed(
            "drag path must contain at least two points",
        ));
    }
    let points = path
        .iter()
        .map(|&(x, y)| point(x, y))
        .collect::<CoreResult<Vec<_>>>()?;
    let start = points[0];
    let source = event_source(CGEventSourceStateID::CombinedSessionState)?;
    let (cg_button, down, up, dragged, number) = button_types(button);
    let post = |event_type: CGEventType,
                location: CGPoint,
                pressed: bool,
                flags: CGEventFlags|
     -> CoreResult<()> {
        let event = CGEvent::new_mouse_event(Some(&source), event_type, location, cg_button)
            .ok_or_else(|| DesktopError::input_failed("failed to create a Quartz pointer event"))?;
        CGEvent::set_integer_value_field(
            Some(&event),
            CGEventField::MouseEventClickState,
            i64::from(pressed),
        );
        CGEvent::set_double_value_field(
            Some(&event),
            CGEventField::MouseEventPressure,
            f64::from(u8::from(pressed)),
        );
        if number != 0 {
            CGEvent::set_integer_value_field(
                Some(&event),
                CGEventField::MouseEventButtonNumber,
                number,
            );
        }
        CGEvent::set_flags(Some(&event), flags);
        post_global(&event)
    };
    for &key in keys {
        key_code(key)?;
    }
    warp_pointer(start)?;
    let flags = held_flags(keys);
    let result = with_held_keys(hid_source, keys, post_global, || {
        post(CGEventType::MouseMoved, start, false, flags)?;
        control::wait(Duration::from_millis(30))?;
        post(down, start, true, flags)?;
        let mut last = start;
        let result = (|| {
            for &location in &points[1..] {
                control::wait(Duration::from_millis(16))?;
                post(dragged, location, true, flags)?;
                last = location;
            }
            control::wait(Duration::from_millis(50))
        })();
        let release = control::cleanup(|| post(up, last, false, flags));
        skylight::after_cleanup(result, release)
    });
    // Lets the target release its pointer capture before focus is restored.
    result.and_then(|()| control::wait(Duration::from_millis(100)))
}

fn post_global_mouse(
    source: &CGEventSource,
    event_type: CGEventType,
    button: CGMouseButton,
    location: CGPoint,
    click_state: i64,
    button_number: i64,
    flags: CGEventFlags,
) -> CoreResult<()> {
    let event = CGEvent::new_mouse_event(Some(source), event_type, location, button)
        .ok_or_else(|| DesktopError::input_failed("failed to create a Quartz pointer event"))?;
    CGEvent::set_integer_value_field(
        Some(&event),
        CGEventField::MouseEventClickState,
        click_state,
    );
    if button_number != 0 {
        CGEvent::set_integer_value_field(
            Some(&event),
            CGEventField::MouseEventButtonNumber,
            button_number,
        );
    }
    CGEvent::set_flags(Some(&event), flags);
    post_global(&event)
}

fn post_global(event: &CGEvent) -> CoreResult<()> {
    control::check()?;
    CGEvent::set_integer_value_field(
        Some(event),
        CGEventField::EventSourceUserData,
        control::SYNTHETIC_EVENT_TAG,
    );
    CGEvent::post(CGEventTapLocation::HIDEventTap, Some(event));
    Ok(())
}

fn point(x: f64, y: f64) -> CoreResult<CGPoint> {
    Ok(CGPoint::new(
        f64::from(finite_i32(x, "x coordinate")?),
        f64::from(finite_i32(y, "y coordinate")?),
    ))
}

fn finite_i32(value: f64, name: &str) -> CoreResult<i32> {
    if !value.is_finite() || value < f64::from(i32::MIN) || value > f64::from(i32::MAX) {
        return Err(DesktopError::input_failed(format!(
            "{name} {value} is outside the macOS input range"
        )));
    }
    Ok(value.round() as i32)
}

#[cfg(test)]
mod tests;
