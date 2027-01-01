//! Low-level physical Escape and foreground user-input observation with an
//! event-driven message loop.
use std::{
    cell::RefCell,
    sync::Arc,
    thread::{self, JoinHandle},
};

use windows_sys::Win32::{
    Foundation::{LPARAM, LRESULT, WPARAM},
    System::Threading::GetCurrentThreadId,
    UI::{
        Input::KeyboardAndMouse::VK_ESCAPE,
        WindowsAndMessaging::{
            CallNextHookEx, GetMessageW, KBDLLHOOKSTRUCT, LLKHF_INJECTED, LLMHF_INJECTED,
            LLMHF_LOWER_IL_INJECTED, MSG, MSLLHOOKSTRUCT, PM_NOREMOVE, PeekMessageW,
            PostThreadMessageW, SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL,
            WH_MOUSE_LL, WM_KEYDOWN, WM_LBUTTONDOWN, WM_MBUTTONDOWN, WM_MOUSEHWHEEL, WM_MOUSEMOVE,
            WM_MOUSEWHEEL, WM_QUIT, WM_RBUTTONDOWN, WM_SYSKEYDOWN, WM_XBUTTONDOWN,
        },
    },
};

use super::{CoreResult, DesktopError, EmergencyStop, OperationToken, PhysicalInputState};

thread_local! {
    static CONTEXT: RefCell<Option<Arc<PhysicalInputState>>> = const { RefCell::new(None) };
}

fn handle_keyboard(message: WPARAM, vk_code: u32, flags: u32, context: &PhysicalInputState) {
    if (message == WM_KEYDOWN as usize || message == WM_SYSKEYDOWN as usize)
        && flags & LLKHF_INJECTED == 0
    {
        context.record_physical(vk_code == u32::from(VK_ESCAPE));
    }
}

fn handle_mouse(message: WPARAM, x: i32, y: i32, flags: u32, context: &PhysicalInputState) {
    if flags & (LLMHF_INJECTED | LLMHF_LOWER_IL_INJECTED) != 0 {
        return;
    }
    match message as u32 {
        WM_MOUSEMOVE => context.record_motion_point(i64::from(x), i64::from(y)),
        WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_MOUSEWHEEL | WM_MOUSEHWHEEL
        | WM_XBUTTONDOWN => context.record_physical(false),
        _ => {}
    }
}

/// # Safety
/// Invoked only as the WH_KEYBOARD_LL hook installed by `start`. When `code >= 0`,
/// `data` borrows a `KBDLLHOOKSTRUCT` for this call; forward the original arguments.
unsafe extern "system" fn observe_keyboard(code: i32, message: WPARAM, data: LPARAM) -> LRESULT {
    if code >= 0 {
        // SAFETY: a nonnegative keyboard hook callback provides this structure.
        let key = unsafe { &*(data as *const KBDLLHOOKSTRUCT) };
        CONTEXT.with_borrow(|slot| {
            if let Some(context) = slot {
                handle_keyboard(message, key.vkCode, key.flags, context);
            }
        });
    }
    // SAFETY: forward the original callback unchanged; never swallow input.
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, message, data) }
}

/// # Safety
/// Invoked only as the WH_MOUSE_LL hook installed by `start`. When `code >= 0`,
/// `data` borrows an `MSLLHOOKSTRUCT` for this call; forward the original arguments.
unsafe extern "system" fn observe_mouse(code: i32, message: WPARAM, data: LPARAM) -> LRESULT {
    if code >= 0 {
        // SAFETY: a nonnegative mouse hook callback provides this structure.
        let mouse = unsafe { &*(data as *const MSLLHOOKSTRUCT) };
        CONTEXT.with_borrow(|slot| {
            if let Some(context) = slot {
                handle_mouse(message, mouse.pt.x, mouse.pt.y, mouse.flags, context);
            }
        });
    }
    // SAFETY: forward the original callback unchanged; never swallow input.
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, message, data) }
}

pub(super) struct EscapeMonitor {
    context: Arc<PhysicalInputState>,
    thread: Option<JoinHandle<()>>,
    id: u32,
}

/// Disarms foreground physical-input interruption when the foreground operation completes.
pub(in super::super) struct Foreground<'a> {
    monitor: &'a EscapeMonitor,
}

impl Drop for Foreground<'_> {
    fn drop(&mut self) {
        self.monitor.context.disarm_foreground();
    }
}

impl EscapeMonitor {
    pub(super) fn foreground(&self, token: &OperationToken) -> CoreResult<Foreground<'_>> {
        token.check()?;
        self.context.arm_foreground(token.generation);
        Ok(Foreground { monitor: self })
    }

    pub(super) fn start(stop: EmergencyStop) -> CoreResult<Self> {
        let (ready, receive) = crossbeam_channel::bounded(1);
        let shared = Arc::new(PhysicalInputState::new(stop));
        let worker_context = shared.clone();
        let worker = thread::Builder::new()
            .name("desktop-escape".into())
            .spawn(move || {
                CONTEXT.with_borrow_mut(|slot| *slot = Some(worker_context));
                // SAFETY: `observe_keyboard` and `observe_mouse` are code in this executable
                // (no DLL handle). Low-level hooks deliver callbacks on this installing thread
                // while its message loop runs, so `CONTEXT` is this worker's TLS.
                let kb_hook = unsafe {
                    SetWindowsHookExW(
                        WH_KEYBOARD_LL,
                        Some(observe_keyboard),
                        std::ptr::null_mut(),
                        0,
                    )
                };
                if kb_hook.is_null() {
                    CONTEXT.with_borrow_mut(|slot| *slot = None);
                    let _ = ready.send(None);
                    return;
                }
                // SAFETY: same installing thread as `kb_hook`.
                let mouse_hook = unsafe {
                    SetWindowsHookExW(WH_MOUSE_LL, Some(observe_mouse), std::ptr::null_mut(), 0)
                };
                if mouse_hook.is_null() {
                    // SAFETY: `kb_hook` was created on this thread above.
                    unsafe {
                        UnhookWindowsHookEx(kb_hook);
                    }
                    CONTEXT.with_borrow_mut(|slot| *slot = None);
                    let _ = ready.send(None);
                    return;
                }
                // SAFETY: MSG is plain integer/pointer storage; PeekMessage ensures
                // the queue exists before the owner may post its teardown wake.
                let mut message: MSG = unsafe { std::mem::zeroed() };
                // SAFETY: message is writable storage owned by this thread; a null
                // HWND with no filter only creates/inspects this thread's queue.
                unsafe {
                    PeekMessageW(&raw mut message, std::ptr::null_mut(), 0, 0, PM_NOREMOVE);
                }
                // SAFETY: GetCurrentThreadId has no preconditions.
                let _ = ready.send(Some(unsafe { GetCurrentThreadId() }));
                loop {
                    // SAFETY: writable message storage, no filter; WM_QUIT wakes it.
                    let status =
                        unsafe { GetMessageW(&raw mut message, std::ptr::null_mut(), 0, 0) };
                    if status <= 0 {
                        if status < 0 {
                            CONTEXT.with_borrow(|slot| {
                                if let Some(context) = slot {
                                    context.emergency_cancel();
                                }
                            });
                        }
                        break;
                    }
                }
                // SAFETY: this thread owns both installed hooks.
                unsafe {
                    UnhookWindowsHookEx(mouse_hook);
                    UnhookWindowsHookEx(kb_hook);
                }
                CONTEXT.with_borrow_mut(|slot| *slot = None);
            })
            .map_err(|error| {
                DesktopError::input_failed(format!(
                    "cannot start emergency Escape monitor: {error}"
                ))
            })?;
        let Some(id) = receive.recv().ok().flatten() else {
            let _ = worker.join();
            return Err(DesktopError::permission_denied(
                "cannot install the physical Escape/input monitor; desktop control was not granted",
            ));
        };
        Ok(Self {
            context: shared,
            thread: Some(worker),
            id,
        })
    }
}

impl Drop for EscapeMonitor {
    fn drop(&mut self) {
        // A thread that already left its message loop (GetMessageW failure) must not be
        // posted to: Windows may have reused its id for an unrelated thread.
        if self
            .thread
            .as_ref()
            .is_some_and(|worker| !worker.is_finished())
        {
            // SAFETY: this id is the live dedicated monitor thread; it retains no input.
            unsafe {
                PostThreadMessageW(self.id, WM_QUIT, 0, 0);
            }
        }
        if let Some(worker) = self.thread.take()
            && worker.thread().id() != thread::current().id()
        {
            let _ = worker.join();
        }
    }
}
