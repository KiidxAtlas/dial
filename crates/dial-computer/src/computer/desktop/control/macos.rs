//! Listen-only physical Escape monitoring for operation and durable task
//! ownership.
use std::{
    ffi::c_void,
    ptr,
    sync::{
        Arc,
        atomic::{AtomicPtr, Ordering},
    },
    thread::{self, JoinHandle},
};

use super::{CancelReason, CancellationSource, EmergencyStop, OperationToken};
use crate::computer::desktop::error::{CoreResult, DesktopError};
use parking_lot::Mutex;

pub(crate) const SYNTHETIC_EVENT_TAG: i64 = 0x7069_6465_736b;
const SOURCE_USER_DATA: u32 = 42;
const SOURCE_UNIX_PID: u32 = 41;
const KEYBOARD_KEYCODE: u32 = 9;
const MOUSE_DELTA_X: u32 = 4;
const MOUSE_DELTA_Y: u32 = 5;
const MOUSE_MOVED: u32 = 5;
const KEY_DOWN: u32 = 10;
/// Net pointer displacement (in points) required before `MouseMoved` interrupts
/// foreground control, so 1–2 px trackpad jitter or desk vibration does not
/// abort an active foreground action. Clicks, drags, scrolls, and keys still
/// interrupt immediately.
const MOTION_DEADZONE_PX: i64 = 24;
type Ref = *mut c_void;
type ConstRef = *const c_void;
type Callback = unsafe extern "C" fn(Ref, u32, Ref, Ref) -> Ref;

#[repr(C)]
struct SourceContext {
    version: isize,
    info: Ref,
    retain: Option<unsafe extern "C" fn(ConstRef) -> ConstRef>,
    release: Option<unsafe extern "C" fn(ConstRef)>,
    description: Option<unsafe extern "C" fn(ConstRef) -> ConstRef>,
    equal: Option<unsafe extern "C" fn(ConstRef, ConstRef) -> bool>,
    hash: Option<unsafe extern "C" fn(ConstRef) -> usize>,
    schedule: Option<unsafe extern "C" fn(Ref, Ref, Ref)>,
    cancel: Option<unsafe extern "C" fn(Ref, Ref, Ref)>,
    perform: Option<unsafe extern "C" fn(Ref)>,
}

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn CGEventTapCreate(
        tap: u32,
        place: u32,
        options: u32,
        mask: u64,
        callback: Callback,
        user: Ref,
    ) -> Ref;
    fn CGEventGetIntegerValueField(event: Ref, field: u32) -> i64;
    fn CGEventTapEnable(tap: Ref, enable: bool);
}
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFRunLoopDefaultMode: Ref;
    fn CFMachPortCreateRunLoopSource(allocator: Ref, port: Ref, order: isize) -> Ref;
    fn CFMachPortInvalidate(port: Ref);
    fn CFRunLoopGetCurrent() -> ConstRef;
    fn CFRunLoopAddSource(run_loop: ConstRef, source: Ref, mode: Ref);
    fn CFRunLoopRemoveSource(run_loop: ConstRef, source: Ref, mode: Ref);
    fn CFRunLoopSourceCreate(allocator: Ref, order: isize, context: *mut SourceContext) -> Ref;
    fn CFRunLoopSourceSignal(source: Ref);
    fn CFRunLoopRun();
    fn CFRunLoopStop(run_loop: ConstRef);
    fn CFRunLoopWakeUp(run_loop: ConstRef);
    fn CFRetain(object: ConstRef) -> ConstRef;
    fn CFRelease(object: ConstRef);
}

struct ForegroundGuard {
    generation: u64,
    motion_x: i64,
    motion_y: i64,
}

impl ForegroundGuard {
    const fn new(generation: u64) -> Self {
        Self {
            generation,
            motion_x: 0,
            motion_y: 0,
        }
    }

    fn record_motion(&mut self, dx: i64, dy: i64) -> bool {
        self.motion_x = self.motion_x.saturating_add(dx);
        self.motion_y = self.motion_y.saturating_add(dy);
        let dist_sq = self
            .motion_x
            .saturating_mul(self.motion_x)
            .saturating_add(self.motion_y.saturating_mul(self.motion_y));
        dist_sq >= MOTION_DEADZONE_PX * MOTION_DEADZONE_PX
    }
}

struct TapContext {
    stop: EmergencyStop,
    tap: AtomicPtr<c_void>,
    foreground: Mutex<Option<ForegroundGuard>>,
}

// Movement, drag and wheel events supplement the button/keyboard events
// already observed by the Escape tap. Subscribe only during foreground input.
const MOTION: u64 = (1 << MOUSE_MOVED) | (1 << 6) | (1 << 7) | (1 << 22) | (1 << 27);

impl TapContext {
    fn new(stop: EmergencyStop) -> Self {
        Self {
            stop,
            tap: AtomicPtr::new(ptr::null_mut()),
            foreground: Mutex::new(None),
        }
    }

    fn input(
        &self,
        kind: u32,
        pid: i64,
        tag: i64,
        keycode: impl FnOnce() -> i64,
        delta: impl FnOnce() -> (i64, i64),
    ) {
        if pid != 0 || tag == SYNTHETIC_EVENT_TAG {
            return;
        }
        if kind == MOUSE_MOVED {
            let (dx, dy) = delta();
            let generation = {
                let mut active = self.foreground.lock();
                active
                    .as_mut()
                    .and_then(|guard| guard.record_motion(dx, dy).then_some(guard.generation))
            };
            if let Some(generation) = generation {
                super::USER_ACTIVITY.fetch_add(1, Ordering::AcqRel);
                if let Some(state) = self.stop.0.upgrade() {
                    CancellationSource(state)
                        .cancel_generation(Some(generation), CancelReason::UserInput);
                }
            }
            return;
        }
        super::USER_ACTIVITY.fetch_add(1, Ordering::AcqRel);
        if kind == KEY_DOWN && keycode() == 53 {
            self.stop.cancel();
        } else {
            self.interrupt();
        }
    }

    fn interrupt(&self) {
        // Serialize disarming with cancellation, including on a durable grant.
        let active = self.foreground.lock();
        if let Some(guard) = active.as_ref()
            && let Some(state) = self.stop.0.upgrade()
        {
            CancellationSource(state)
                .cancel_generation(Some(guard.generation), CancelReason::UserInput);
        }
    }
}

/// # Safety
/// Called only on the monitor loop: `user` points to that worker's
/// live TapContext and any non-null `event` is borrowed until callback return.
unsafe extern "C" fn observe(_proxy: Ref, kind: u32, event: Ref, user: Ref) -> Ref {
    // SAFETY: both sources execute on the same worker loop. Its Arc owns
    // the context through teardown, including any in-flight callback.
    let context = unsafe { &*(user.cast::<TapContext>()) };
    if kind == u32::MAX || kind == u32::MAX - 1 {
        context.stop.cancel();
        // SAFETY: the event tap remains alive until this callback returns.
        unsafe {
            CGEventTapEnable(context.tap.load(Ordering::Acquire), true);
        }
        return event;
    }
    if !event.is_null() {
        // SAFETY: Quartz lends this non-null CGEvent for the callback duration;
        // each field is a public integer CGEventField selector, read only here.
        let (pid, tag) = unsafe {
            (
                CGEventGetIntegerValueField(event, SOURCE_UNIX_PID),
                CGEventGetIntegerValueField(event, SOURCE_USER_DATA),
            )
        };
        // Only the existing emergency Escape check needs a key code. Never
        // decode or retain keyboard content for takeover detection.
        context.input(
            kind,
            pid,
            tag,
            || {
                // SAFETY: borrowed key-down event, valid until callback return.
                unsafe { CGEventGetIntegerValueField(event, KEYBOARD_KEYCODE) }
            },
            || {
                // SAFETY: borrowed mouse-moved event, valid until callback return.
                unsafe {
                    (
                        CGEventGetIntegerValueField(event, MOUSE_DELTA_X),
                        CGEventGetIntegerValueField(event, MOUSE_DELTA_Y),
                    )
                }
            },
        );
    }
    event
}

/// # Safety
/// Installed only as the monitor's version-zero run-loop source callback; it
/// must execute on the run loop that owns that source. The info pointer is unused.
unsafe extern "C" fn stop_loop(_: Ref) {
    // SAFETY: this callback runs on the monitor's own run loop.
    unsafe {
        CFRunLoopStop(CFRunLoopGetCurrent());
    }
}

pub(super) struct EscapeMonitor {
    context: Arc<TapContext>,
    thread: Option<JoinHandle<()>>,
    run_loop: usize,
    stop_source: usize,
}

impl EscapeMonitor {
    pub(super) fn start(emergency: EmergencyStop) -> CoreResult<Self> {
        let (ready, receive) = crossbeam_channel::bounded(1);
        let shared = Arc::new(TapContext::new(emergency));
        let context = shared.clone();
        let worker = thread::Builder::new()
            .name("desktop-escape".into())
            .spawn(move || {
                // SAFETY: listen-only CGEventTapCreate uses the declared C ABI.
                // `context` owns the registered address until the source is
                // removed and the tap invalidated on this same worker thread.
                let tap = unsafe {
                    CGEventTapCreate(
                        1,
                        0,
                        1,
                        (1 << KEY_DOWN) | (1 << 1) | (1 << 3) | (1 << 25) | (1 << 12),
                        observe,
                        Arc::as_ptr(&context).cast_mut().cast(),
                    )
                };
                if tap.is_null() {
                    let _ = ready.send(None);
                    return;
                }
                context.tap.store(tap, Ordering::Release);
                let mut stop_context = SourceContext {
                    version: 0,
                    info: ptr::null_mut(),
                    retain: None,
                    release: None,
                    description: None,
                    equal: None,
                    hash: None,
                    schedule: None,
                    cancel: None,
                    perform: Some(stop_loop),
                };
                // SAFETY: valid create-rule tap and version-zero run-loop context.
                let (source, stop_source) = unsafe {
                    (
                        CFMachPortCreateRunLoopSource(ptr::null_mut(), tap, 0),
                        CFRunLoopSourceCreate(ptr::null_mut(), -1, &raw mut stop_context),
                    )
                };
                if source.is_null() || stop_source.is_null() {
                    // SAFETY: release exactly the objects successfully created
                    // above.
                    unsafe {
                        if !source.is_null() {
                            CFRelease(source);
                        }
                        if !stop_source.is_null() {
                            CFRelease(stop_source);
                        }
                        CFMachPortInvalidate(tap);
                        CFRelease(tap);
                    }
                    let _ = ready.send(None);
                    return;
                }
                // SAFETY: all Create-rule references stay owned through loop
                // teardown. CFRunLoopSourceCreate copies stop_context; its info
                // is null. Only this worker dispatches callbacks, and it removes
                // both sources and invalidates the tap before dropping context.
                // Separate retains sent to EscapeMonitor keep the loop/source
                // alive for CoreFoundation's cross-thread signal/wakeup calls.
                unsafe {
                    let run_loop = CFRunLoopGetCurrent();
                    CFRunLoopAddSource(run_loop, source, kCFRunLoopDefaultMode);
                    CFRunLoopAddSource(run_loop, stop_source, kCFRunLoopDefaultMode);
                    CGEventTapEnable(tap, true);
                    let _ = ready.send(Some((
                        CFRetain(run_loop) as usize,
                        CFRetain(stop_source) as usize,
                    )));
                    CFRunLoopRun();
                    CFRunLoopRemoveSource(run_loop, source, kCFRunLoopDefaultMode);
                    CFRunLoopRemoveSource(run_loop, stop_source, kCFRunLoopDefaultMode);
                    CFMachPortInvalidate(tap);
                    CFRelease(source);
                    CFRelease(stop_source);
                    CFRelease(tap);
                }
            })
            .map_err(|error| {
                DesktopError::input_failed(format!(
                    "cannot start emergency Escape monitor: {error}"
                ))
            })?;
        let Some((run_loop, stop_source)) = receive.recv().ok().flatten() else {
            let _ = worker.join();
            return Err(DesktopError::permission_denied(
                "cannot monitor emergency Escape; macOS Accessibility/Input Monitoring permission is \
				 required before input",
            ));
        };
        Ok(Self {
            context: shared,
            thread: Some(worker),
            run_loop,
            stop_source,
        })
    }
}

/// Borrows the lease monitor: its worker owns callback state until after
/// this temporary source is removed and invalidated, even during cancellation.
pub(in super::super) struct Foreground<'a> {
    monitor: &'a EscapeMonitor,
    tap: Ref,
    source: Ref,
}

impl EscapeMonitor {
    pub(super) fn foreground(&self, token: &OperationToken) -> CoreResult<Foreground<'_>> {
        token.check()?;
        let denied = || {
            DesktopError::permission_denied(
                "cannot monitor physical pointer input; foreground action refused",
            )
        };
        // SAFETY: listen-only; both callbacks borrow the same worker-owned
        // context, and the monitor owns a retain on this live run loop.
        unsafe {
            let tap = CGEventTapCreate(
                1,
                0,
                1,
                MOTION,
                observe,
                Arc::as_ptr(&self.context).cast_mut().cast(),
            );
            if tap.is_null() {
                return Err(denied());
            }
            let source = CFMachPortCreateRunLoopSource(ptr::null_mut(), tap, 0);
            if source.is_null() {
                CFMachPortInvalidate(tap);
                CFRelease(tap);
                return Err(denied());
            }
            *self.context.foreground.lock() = Some(ForegroundGuard::new(token.generation));
            CFRunLoopAddSource(self.run_loop as ConstRef, source, kCFRunLoopDefaultMode);
            CFRunLoopWakeUp(self.run_loop as ConstRef);
            Ok(Foreground {
                monitor: self,
                tap,
                source,
            })
        }
    }
}

impl Drop for Foreground<'_> {
    fn drop(&mut self) {
        *self.monitor.context.foreground.lock() = None;
        // SAFETY: this guard owns both Create-rule references and borrows
        // the retained run loop. Its worker keeps the callback context live.
        unsafe {
            CFRunLoopRemoveSource(
                self.monitor.run_loop as ConstRef,
                self.source,
                kCFRunLoopDefaultMode,
            );
            CFMachPortInvalidate(self.tap);
            CFRelease(self.source);
            CFRelease(self.tap);
        }
    }
}

impl Drop for EscapeMonitor {
    fn drop(&mut self) {
        // SAFETY: these retains belong to this owner. A signaled source remains
        // pending even when stop races the first CFRunLoopRun call.
        unsafe {
            CFRunLoopSourceSignal(self.stop_source as Ref);
            CFRunLoopWakeUp(self.run_loop as ConstRef);
            CFRelease(self.stop_source as ConstRef);
            CFRelease(self.run_loop as ConstRef);
        }
        if let Some(worker) = self.thread.take()
            && worker.thread().id() != thread::current().id()
        {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests;
