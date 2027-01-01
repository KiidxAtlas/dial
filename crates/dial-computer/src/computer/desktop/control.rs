//! Cancellation and exclusive task/operation ownership of desktop mutations.
//!
//! Explicit control keeps the kernel lease between operations. Revocation
//! stops fresh work immediately, but an in-flight operation retains ownership
//! until its held input and focus have been restored.
#[cfg(any(test, dial_desktop_macos, dial_desktop_windows, dial_desktop_linux))]
use std::sync::Weak;
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    marker::PhantomData,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use parking_lot::{Condvar, Mutex};

use super::error::{CoreResult, DesktopError};

#[cfg(dial_desktop_linux)]
mod linux;
#[cfg(dial_desktop_macos)]
mod macos;
#[cfg(dial_desktop_windows)]
mod windows;
#[cfg(dial_desktop_macos)]
pub(crate) use macos::SYNTHETIC_EVENT_TAG;

/// Why a generation of desktop work was invalidated. Recorded when the
/// generation is bumped so a cancelled operation can say who ended it instead
/// of guessing. `Unknown` means the record was evicted, not that no one acted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CancelReason {
    /// A computer run ended normally and retired its outstanding work.
    Retired,
    /// A plain session cancel with no more specific caller.
    Cancelled,
    /// A computer run ended with an error.
    RunFailed,
    /// The host aborted a computer run.
    RunAborted,
    RunTimeout,
    /// The computer worker was discarded (crash, bad frame, timeout, restart).
    WorkerTerminated,
    SessionClosed,
    SessionDropped,
    /// Explicit task control was relinquished.
    ControlReleased,
    /// The user's emergency stop key was pressed.
    #[cfg(any(test, dial_desktop_macos, dial_desktop_windows, dial_desktop_linux))]
    EmergencyStop,
    /// Physical keyboard or pointer input interrupted a foreground operation.
    #[cfg(any(test, dial_desktop_macos, dial_desktop_windows, dial_desktop_linux))]
    UserInput,
    /// The caller gave up waiting for the native worker.
    OperationTimeout,
    Unknown,
}

impl CancelReason {
    pub(crate) const fn describe(self) -> &'static str {
        match self {
            Self::Retired => "the computer run that issued it had already finished",
            Self::Cancelled => "the desktop session was cancelled",
            Self::RunFailed => "the computer run that issued it failed",
            Self::RunAborted => "the computer run that issued it was aborted",
            Self::RunTimeout => "the computer run exceeded its execution timeout",
            Self::WorkerTerminated => "the computer worker was terminated",
            Self::SessionClosed => "the desktop session was closed",
            Self::SessionDropped => "the desktop session was dropped",
            Self::ControlReleased => "desktop control was released",
            #[cfg(any(test, dial_desktop_macos, dial_desktop_windows, dial_desktop_linux))]
            Self::EmergencyStop => "the emergency stop key was pressed",
            #[cfg(any(test, dial_desktop_macos, dial_desktop_windows, dial_desktop_linux))]
            Self::UserInput => "physical input interrupted foreground control",
            Self::OperationTimeout => "a native desktop operation timed out",
            Self::Unknown => "the cancellation source was not recorded",
        }
    }
}

/// Recent generation -> reason records; older tokens report `Unknown`.
const REASON_HISTORY: usize = 64;

#[derive(Default)]
struct CancellationState {
    generation: AtomicU64,
    reasons: Mutex<VecDeque<(u64, CancelReason)>>,
    state: Mutex<Option<Arc<ControlLease>>>,
    wake: Condvar,
    #[cfg(dial_desktop_linux)]
    async_wake: tokio::sync::Notify,
}

#[derive(Clone, Default)]
pub(crate) struct CancellationSource(Arc<CancellationState>);

impl CancellationSource {
    pub(crate) fn token(&self) -> OperationToken {
        OperationToken {
            source: self.clone(),
            generation: self.0.generation.load(Ordering::Acquire),
            mutation_started: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Ends a successful run without surrendering an explicitly granted task
    /// lease.
    pub(crate) fn retire(&self) {
        let _state = self.0.state.lock();
        self.bump(CancelReason::Retired);
    }

    /// Aborts current/queued work and revokes any explicit task ownership.
    #[cfg(test)]
    pub(crate) fn cancel(&self) {
        self.cancel_with(CancelReason::Cancelled);
    }

    pub(crate) fn cancel_with(&self, reason: CancelReason) {
        self.cancel_generation(None, reason);
    }

    fn cancel_generation(&self, expected: Option<u64>, reason: CancelReason) {
        let lease = {
            let mut state = self.0.state.lock();
            if expected
                .is_some_and(|generation| generation != self.0.generation.load(Ordering::Acquire))
            {
                return;
            }
            self.bump(reason);
            state.take()
        };
        drop(lease);
    }

    /// Invalidates the current generation; the caller holds the state lock so
    /// waiters cannot miss the wake-up.
    fn bump(&self, reason: CancelReason) {
        {
            // Publish the reason under the same lock readers use before they
            // can observe the incremented generation without its provenance.
            let mut reasons = self.0.reasons.lock();
            let previous = self.0.generation.fetch_add(1, Ordering::AcqRel);
            if reasons.len() == REASON_HISTORY {
                reasons.pop_front();
            }
            reasons.push_back((previous, reason));
        }
        self.0.wake.notify_all();
        #[cfg(dial_desktop_linux)]
        self.0.async_wake.notify_waiters();
    }

    fn reason_for(&self, generation: u64) -> CancelReason {
        self.0
            .reasons
            .lock()
            .iter()
            .rev()
            .find(|(recorded, _)| *recorded == generation)
            .map_or(CancelReason::Unknown, |(_, reason)| *reason)
    }

    pub(crate) fn acquire_control(&self, token: &OperationToken) -> CoreResult<()> {
        let mut state = self.0.state.lock();
        token.check()?;
        if !Arc::ptr_eq(&self.0, &token.source.0) {
            return Err(busy());
        }
        if state.is_none() {
            *state = Some(Arc::new(ControlLease::acquire(self)?));
        }
        Ok(())
    }

    pub(crate) fn release_control(&self) {
        // A release is also a generation boundary: queued work authorized by the
        // relinquished grant must never execute under a later acquisition.
        self.cancel_with(CancelReason::ControlReleased);
    }

    pub(crate) fn control_active(&self) -> bool {
        self.0.state.lock().is_some()
    }
}

/// Weak callback ownership avoids a lease -> monitor -> source -> lease cycle.
#[cfg(any(test, dial_desktop_macos, dial_desktop_windows, dial_desktop_linux))]
#[derive(Clone)]
pub(super) struct EmergencyStop(Weak<CancellationState>);

#[cfg(any(test, dial_desktop_macos, dial_desktop_windows, dial_desktop_linux))]
impl EmergencyStop {
    fn cancel(&self) {
        if let Some(source) = self.0.upgrade() {
            CancellationSource(source).cancel_with(CancelReason::EmergencyStop);
        }
    }
}

#[derive(Clone)]
pub(crate) struct OperationToken {
    source: CancellationSource,
    generation: u64,
    /// Shared by clones of this token: set once native mutation dispatch
    /// began. It does not prove input was delivered, only that it may have been.
    mutation_started: Arc<AtomicBool>,
}

impl OperationToken {
    pub(crate) fn control_active(&self) -> bool {
        self.source.control_active()
    }

    pub(crate) fn enter(&self) -> OperationScope {
        let previous = CURRENT.with_borrow_mut(|current| current.replace(self.clone()));
        OperationScope {
            previous,
            _thread: PhantomData,
        }
    }

    /// Records that the native layer is about to dispatch a mutation.
    pub(crate) fn mark_mutation_started(&self) {
        self.mutation_started.store(true, Ordering::Release);
    }

    pub(crate) fn mutation_started(&self) -> bool {
        self.mutation_started.load(Ordering::Acquire)
    }

    pub(crate) fn check(&self) -> CoreResult<()> {
        if self.source.0.generation.load(Ordering::Acquire) == self.generation {
            Ok(())
        } else {
            Err(self.cancelled_error())
        }
    }

    /// An operation cancelled before its own mutation dispatch must not claim
    /// partial input. Earlier operations of the same script may have mutated,
    /// so the text stays scoped to this operation.
    fn cancelled_error(&self) -> DesktopError {
        let cause = self.source.reason_for(self.generation);
        let reason = cause.describe();
        let started = self.mutation_started();
        let effect = if started {
            "native input may be partial"
        } else {
            "native mutation not started for this operation"
        };
        let guidance = match cause {
            #[cfg(any(test, dial_desktop_macos, dial_desktop_windows, dial_desktop_linux))]
            CancelReason::UserInput => {
                ". Stop and wait for the user to resume. Do not retry, switch routes or reacquire control automatically; inspect the target before continuing."
            }
            _ if started => "; inspect before retrying",
            _ => "",
        };
        DesktopError::cancelled(format!(
            "desktop operation cancelled: {reason}; {effect}{guidance}"
        ))
    }

    #[cfg(dial_desktop_linux)]
    pub(crate) async fn cancelled(&self) -> DesktopError {
        loop {
            let notified = self.source.0.async_wake.notified();
            let mut notified = std::pin::pin!(notified);
            notified.as_mut().enable();
            if let Err(error) = self.check() {
                return error;
            }
            notified.await;
        }
    }

    pub(crate) fn wait(&self, duration: Duration) -> CoreResult<()> {
        let deadline = Instant::now() + duration;
        let mut state = self.source.0.state.lock();
        loop {
            self.check()?;
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Ok(());
            }
            self.source.0.wake.wait_for(&mut state, remaining);
        }
    }
}

thread_local! {
    static CURRENT: RefCell<Option<OperationToken>> = const { RefCell::new(None) };
    static CLEANUP: Cell<bool> = const { Cell::new(false) };
}

pub(crate) struct OperationScope {
    previous: Option<OperationToken>,
    _thread: PhantomData<Rc<()>>,
}

impl Drop for OperationScope {
    fn drop(&mut self) {
        CURRENT.with_borrow_mut(|current| *current = self.previous.take());
    }
}

#[cfg(dial_desktop_linux)]
pub(crate) fn is_cleaning_up() -> bool {
    CLEANUP.get()
}

#[cfg(dial_desktop_linux)]
pub(crate) fn current_token() -> Option<OperationToken> {
    if CLEANUP.get() {
        None
    } else {
        CURRENT.with_borrow(Clone::clone)
    }
}

#[cfg(any(test, dial_desktop_macos, dial_desktop_windows, dial_desktop_linux))]
pub(crate) fn check() -> CoreResult<()> {
    if CLEANUP.get() {
        return Ok(());
    }
    CURRENT.with_borrow(|token| token.as_ref().map_or(Ok(()), OperationToken::check))
}

#[cfg(any(test, dial_desktop_macos, dial_desktop_windows, dial_desktop_linux))]
pub(crate) fn wait(duration: Duration) -> CoreResult<()> {
    if CLEANUP.get() {
        thread::sleep(duration);
        return Ok(());
    }
    CURRENT.with_borrow(|token| {
        if let Some(token) = token {
            token.wait(duration)
        } else {
            thread::sleep(duration);
            Ok(())
        }
    })
}

/// Cleanup must release already-held input even after cancellation. This does
/// not clear a token or authorize any later operation. Nested cleanup is safe.
#[cfg(any(test, dial_desktop_macos, dial_desktop_windows, dial_desktop_linux))]
pub(crate) fn cleanup<T>(action: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            CLEANUP.set(self.0);
        }
    }
    let _restore = Restore(CLEANUP.replace(true));
    action()
}

/// Owns one bounded button hold. An attempted press can be partially delivered,
/// so release is mandatory even when that press reports an error.
#[cfg(any(test, dial_desktop_macos, dial_desktop_windows, dial_desktop_linux))]
pub(crate) fn bounded_hold(
    duration: Duration,
    mut transition: impl FnMut(bool) -> CoreResult<()>,
) -> CoreResult<()> {
    check()?;
    let result = transition(true).and_then(|()| wait(duration));
    let released = cleanup(|| transition(false));
    match (result, released) {
        (Err(mut error), Err(release)) => {
            error.message.push_str("; input release also failed: ");
            error.message.push_str(&release.message);
            Err(error)
        }
        (Err(error), _) | (_, Err(error)) => Err(error),
        (Ok(()), Ok(())) => Ok(()),
    }
}

#[cfg(any(dial_desktop_macos, dial_desktop_windows, dial_desktop_linux))]
pub(crate) fn key_modifiers(keys: &[super::keys::KeyName]) -> super::backend::Modifiers {
    use super::keys::KeyName;
    super::backend::Modifiers {
        ctrl: keys.contains(&KeyName::Ctrl),
        alt: keys.contains(&KeyName::Alt),
        shift: keys.contains(&KeyName::Shift),
        meta: keys.contains(&KeyName::Meta),
    }
}

/// Merge modifier options into the already-owned arbitrary-key gesture list.
#[cfg(any(dial_desktop_macos, dial_desktop_windows))]
pub(crate) fn add_modifiers(
    keys: &mut Vec<super::keys::KeyName>,
    modifiers: super::backend::Modifiers,
) {
    use super::keys::KeyName;
    for (enabled, key) in [
        (modifiers.ctrl, KeyName::Ctrl),
        (modifiers.alt, KeyName::Alt),
        (modifiers.shift, KeyName::Shift),
        (modifiers.meta, KeyName::Meta),
    ] {
        if enabled && !keys.contains(&key) {
            keys.push(key);
        }
    }
}

#[cfg(test)]
pub(crate) fn with_token_for_test<T>(token: &OperationToken, action: impl FnOnce() -> T) -> T {
    let _scope = token.enter();
    action()
}

#[cfg(any(test, dial_desktop_macos, dial_desktop_windows, dial_desktop_linux))]
static USER_ACTIVITY: AtomicU64 = AtomicU64::new(0);

#[cfg(any(test, dial_desktop_macos, dial_desktop_windows, dial_desktop_linux))]
#[allow(dead_code)]
pub(crate) fn user_activity() -> u64 {
    USER_ACTIVITY.load(Ordering::Acquire)
}

/// Net pointer displacement (in points/pixels) required before mouse motion
/// interrupts foreground control, so minor trackpad jitter or desk vibration
/// does not abort an active foreground action. Clicks, drags, scrolls, and
/// keys still interrupt immediately.
#[cfg(any(test, dial_desktop_macos, dial_desktop_windows, dial_desktop_linux))]
#[allow(dead_code)]
pub(super) const MOTION_DEADZONE_PX: i64 = 24;

#[cfg(any(test, dial_desktop_macos, dial_desktop_windows, dial_desktop_linux))]
#[allow(dead_code)]
struct ForegroundMotionState {
    generation: u64,
    motion_x: i64,
    motion_y: i64,
    anchor: Option<(i64, i64)>,
}

#[cfg(any(test, dial_desktop_macos, dial_desktop_windows, dial_desktop_linux))]
#[allow(dead_code)]
impl ForegroundMotionState {
    const fn new(generation: u64) -> Self {
        Self {
            generation,
            motion_x: 0,
            motion_y: 0,
            anchor: None,
        }
    }

    fn record_delta(&mut self, dx: i64, dy: i64) -> bool {
        self.motion_x = self.motion_x.saturating_add(dx);
        self.motion_y = self.motion_y.saturating_add(dy);
        let dist_sq = self
            .motion_x
            .saturating_mul(self.motion_x)
            .saturating_add(self.motion_y.saturating_mul(self.motion_y));
        dist_sq >= MOTION_DEADZONE_PX * MOTION_DEADZONE_PX
    }

    fn record_point(&mut self, x: i64, y: i64) -> bool {
        let (ax, ay) = *self.anchor.get_or_insert((x, y));
        let dx = x.saturating_sub(ax);
        let dy = y.saturating_sub(ay);
        let dist_sq = dx.saturating_mul(dx).saturating_add(dy.saturating_mul(dy));
        dist_sq >= MOTION_DEADZONE_PX * MOTION_DEADZONE_PX
    }
}

/// Shared physical-input interrupt state used by the OS monitors across macOS,
/// Windows, and Linux so touching the mouse or keyboard yields foreground control.
#[cfg(any(test, dial_desktop_macos, dial_desktop_windows, dial_desktop_linux))]
#[allow(dead_code)]
pub(super) struct PhysicalInputState {
    stop: EmergencyStop,
    foreground: Mutex<Option<ForegroundMotionState>>,
}

#[cfg(any(test, dial_desktop_macos, dial_desktop_windows, dial_desktop_linux))]
#[allow(dead_code)]
impl PhysicalInputState {
    pub(super) fn new(stop: EmergencyStop) -> Self {
        Self {
            stop,
            foreground: Mutex::new(None),
        }
    }

    pub(super) fn record_physical(&self, is_escape: bool) {
        USER_ACTIVITY.fetch_add(1, Ordering::AcqRel);
        if is_escape {
            self.stop.cancel();
        } else {
            self.interrupt_foreground();
        }
    }

    pub(super) fn record_motion_delta(&self, dx: i64, dy: i64) {
        let generation = {
            let mut active = self.foreground.lock();
            active
                .as_mut()
                .and_then(|guard| guard.record_delta(dx, dy).then_some(guard.generation))
        };
        if let Some(generation) = generation {
            USER_ACTIVITY.fetch_add(1, Ordering::AcqRel);
            if let Some(state) = self.stop.0.upgrade() {
                CancellationSource(state)
                    .cancel_generation(Some(generation), CancelReason::UserInput);
            }
        }
    }

    pub(super) fn record_motion_point(&self, x: i64, y: i64) {
        let generation = {
            let mut active = self.foreground.lock();
            active
                .as_mut()
                .and_then(|guard| guard.record_point(x, y).then_some(guard.generation))
        };
        if let Some(generation) = generation {
            USER_ACTIVITY.fetch_add(1, Ordering::AcqRel);
            if let Some(state) = self.stop.0.upgrade() {
                CancellationSource(state)
                    .cancel_generation(Some(generation), CancelReason::UserInput);
            }
        }
    }

    pub(super) fn interrupt_foreground(&self) {
        let active = self.foreground.lock();
        if let Some(guard) = active.as_ref()
            && let Some(state) = self.stop.0.upgrade()
        {
            CancellationSource(state)
                .cancel_generation(Some(guard.generation), CancelReason::UserInput);
        }
    }

    pub(super) fn arm_foreground(&self, generation: u64) {
        *self.foreground.lock() = Some(ForegroundMotionState::new(generation));
    }

    pub(super) fn disarm_foreground(&self) {
        *self.foreground.lock() = None;
    }

    pub(super) fn emergency_cancel(&self) {
        self.stop.cancel();
    }
}

static OWNED: AtomicBool = AtomicBool::new(false);

struct ProcessLease;
impl ProcessLease {
    fn acquire() -> CoreResult<Self> {
        OWNED
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| busy())?;
        Ok(Self)
    }
}
impl Drop for ProcessLease {
    fn drop(&mut self) {
        OWNED.store(false, Ordering::Release);
    }
}

fn busy() -> DesktopError {
    DesktopError::input_busy(
        "another desktop operation owns input/focus control; no input was sent",
    )
}

/// The kernel owner lives on its own thread: Windows mutex release must happen
/// on the same thread that acquired it, even when the session is disposed from
/// another host thread. Closing/crashing the process releases the OS resource.
struct ControlLease {
    #[cfg(dial_desktop_macos)]
    _escape: Option<macos::EscapeMonitor>,
    #[cfg(dial_desktop_windows)]
    _escape: Option<windows::EscapeMonitor>,
    #[cfg(dial_desktop_linux)]
    _escape: Option<linux::EscapeMonitor>,
    _kernel: KernelOwner,
    running: AtomicBool,
}

impl ControlLease {
    fn acquire(_source: &CancellationSource) -> CoreResult<Self> {
        let kernel = KernelOwner::acquire()?;
        // Unit tests drive simulated backends: real ownership, but no OS key monitor, which needs
        // an interactive desktop (an X display on Linux, Accessibility on macOS).
        #[cfg(dial_desktop_macos)]
        let escape = if cfg!(test) {
            None
        } else {
            Some(macos::EscapeMonitor::start(EmergencyStop(Arc::downgrade(
                &_source.0,
            )))?)
        };
        #[cfg(dial_desktop_windows)]
        let escape = if cfg!(test) {
            None
        } else {
            Some(windows::EscapeMonitor::start(EmergencyStop(
                Arc::downgrade(&_source.0),
            ))?)
        };
        #[cfg(dial_desktop_linux)]
        let escape = if cfg!(test) {
            None
        } else {
            linux::EscapeMonitor::start(EmergencyStop(Arc::downgrade(&_source.0)))?
        };
        Ok(Self {
            #[cfg(any(dial_desktop_macos, dial_desktop_windows, dial_desktop_linux))]
            _escape: escape,
            _kernel: kernel,
            running: AtomicBool::new(false),
        })
    }
}

struct KernelOwner {
    stop: Option<crossbeam_channel::Sender<()>>,
    thread: Option<thread::JoinHandle<()>>,
}

impl KernelOwner {
    fn acquire() -> CoreResult<Self> {
        let (ready, receive) = crossbeam_channel::bounded(1);
        let (stop, stopped) = crossbeam_channel::bounded(1);
        let thread = thread::Builder::new()
            .name("desktop-owner".into())
            .spawn(move || {
                let leases = ProcessLease::acquire()
                    .and_then(|process| KernelLease::acquire().map(|kernel| (kernel, process)));
                match leases {
                    Ok(_leases) => {
                        let _ = ready.send(Ok(()));
                        let _ = stopped.recv();
                    }
                    Err(error) => {
                        let _ = ready.send(Err(error));
                    }
                }
            })
            .map_err(|error| {
                DesktopError::input_failed(format!("cannot start desktop owner: {error}"))
            })?;
        let owner = Self {
            stop: Some(stop),
            thread: Some(thread),
        };
        receive.recv().map_err(|_| {
            DesktopError::input_failed("desktop owner stopped before acquiring input")
        })??;
        Ok(owner)
    }
}

impl Drop for KernelOwner {
    fn drop(&mut self) {
        self.stop.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

pub(crate) struct InputLease {
    _scope: OperationScope,
    owner: Arc<ControlLease>,
    _thread: PhantomData<Rc<()>>,
}

#[cfg(dial_desktop_macos)]
pub(super) type ForegroundGuard<'a> = macos::Foreground<'a>;
#[cfg(dial_desktop_windows)]
pub(super) type ForegroundGuard<'a> = windows::Foreground<'a>;
#[cfg(dial_desktop_linux)]
pub(super) type ForegroundGuard<'a> = linux::Foreground<'a>;

impl InputLease {
    #[cfg(any(dial_desktop_macos, dial_desktop_windows, dial_desktop_linux))]
    pub(super) fn foreground(
        &self,
        token: &OperationToken,
    ) -> CoreResult<Option<ForegroundGuard<'_>>> {
        self.owner
            ._escape
            .as_ref()
            .map(|monitor| monitor.foreground(token))
            .transpose()
    }

    pub(crate) fn acquire(token: &OperationToken) -> CoreResult<Self> {
        token.check()?;
        let owner = {
            let state = token.source.0.state.lock();
            token.check()?;
            match state.as_ref() {
                Some(owner) => owner.clone(),
                None => Arc::new(ControlLease::acquire(&token.source)?),
            }
        };
        owner
            .running
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| busy())?;
        let lease = Self {
            _scope: token.enter(),
            owner,
            _thread: PhantomData,
        };
        token.check()?;
        Ok(lease)
    }
}

impl Drop for InputLease {
    fn drop(&mut self) {
        self.owner.running.store(false, Ordering::Release);
    }
}

#[cfg(unix)]
struct KernelLease(std::fs::File);

#[cfg(unix)]
impl KernelLease {
    fn acquire() -> CoreResult<Self> {
        #[cfg(test)]
        let path = Self::path();
        #[cfg(not(test))]
        let path = Self::path()?;
        #[cfg(not(test))]
        crate::platform::atomic::private_dir(
            path.parent()
                .ok_or_else(|| DesktopError::input_failed("desktop lock has no parent"))?,
        )
        .map_err(|error| {
            DesktopError::input_failed(format!(
                "cannot create private desktop lock directory: {error}"
            ))
        })?;
        Self::at(&path)
    }

    /// A fixed per-login-user inode coordinates independently launched hosts.
    /// Never unlink it: unlinking a locked inode would create two lock domains.
    #[cfg(not(test))]
    fn path() -> CoreResult<std::path::PathBuf> {
        // Keep the lock in the user's private state, never a shared predictable /tmp inode.
        let root = crate::config::paths::user_dir().map_err(|error| {
            DesktopError::input_failed(format!("cannot locate desktop lock directory: {error}"))
        })?;
        Ok(crate::config::paths::desktop_dir(&root).join("input.lock"))
    }

    /// nextest runs every test in its own process; a per-process inode keeps
    /// concurrent test processes and a live host from contending for input.
    #[cfg(test)]
    fn path() -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "dial-desktop-input-test-{}.lock",
            std::process::id()
        ))
    }

    fn at(path: &std::path::Path) -> CoreResult<Self> {
        use std::os::unix::{
            fs::{MetadataExt, OpenOptionsExt},
            io::AsRawFd,
        };
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW)
            .open(path)
            .map_err(|error| {
                DesktopError::input_failed(format!("cannot acquire desktop ownership: {error}"))
            })?;
        let metadata = file.metadata().map_err(|error| {
            DesktopError::input_failed(format!("cannot inspect desktop ownership: {error}"))
        })?;
        // SAFETY: geteuid has no preconditions.
        let uid = unsafe { libc::geteuid() };
        if !metadata.is_file()
            || metadata.uid() != uid
            || metadata.nlink() != 1
            || metadata.mode() & 0o077 != 0
        {
            return Err(DesktopError::input_failed(
                "desktop ownership file is not a private regular file",
            ));
        }
        // SAFETY: the descriptor remains owned by `file`; flock is nonblocking.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            let error = std::io::Error::last_os_error();
            if error.kind() == std::io::ErrorKind::WouldBlock {
                return Err(busy());
            }
            return Err(DesktopError::input_failed(format!(
                "cannot lock desktop ownership: {error}"
            )));
        }
        Ok(Self(file))
    }
}

#[cfg(unix)]
impl Drop for KernelLease {
    fn drop(&mut self) {
        use std::os::fd::AsRawFd;
        // SAFETY: this guard owns the live locked descriptor.
        unsafe {
            libc::flock(self.0.as_raw_fd(), libc::LOCK_UN);
        }
    }
}

#[cfg(windows)]
struct KernelLease(windows_sys::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl KernelLease {
    fn acquire() -> CoreResult<Self> {
        use windows_sys::Win32::{
            Foundation::{CloseHandle, WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT},
            System::Threading::{CreateMutexW, WaitForSingleObject},
        };
        let name = Self::name();
        // SAFETY: nul-terminated name and default security descriptor are valid.
        let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
        if handle.is_null() {
            return Err(DesktopError::input_failed(
                "cannot open desktop ownership mutex",
            ));
        }
        // SAFETY: handle is live; zero timeout never queues or retries input.
        let status = unsafe { WaitForSingleObject(handle, 0) };
        if status == WAIT_OBJECT_0 || status == WAIT_ABANDONED {
            return Ok(Self(handle));
        }
        // SAFETY: the failed acquisition still owns its opened handle.
        unsafe {
            CloseHandle(handle);
        }
        if status == WAIT_TIMEOUT {
            return Err(busy());
        }
        Err(DesktopError::input_failed(
            "cannot acquire desktop ownership mutex",
        ))
    }

    /// Nul-terminated mutex name shared by every host in the login session.
    #[cfg(not(test))]
    fn name() -> Vec<u16> {
        "Local\\PiDesktopInput-v1\0".encode_utf16().collect()
    }

    /// nextest runs every test in its own process; a per-process mutex keeps
    /// concurrent test processes and a live host from contending for input.
    #[cfg(test)]
    fn name() -> Vec<u16> {
        format!("Local\\PiDesktopInput-test-{}\0", std::process::id())
            .encode_utf16()
            .collect()
    }
}

#[cfg(windows)]
impl Drop for KernelLease {
    fn drop(&mut self) {
        // SAFETY: this thread owns both the mutex and its handle.
        unsafe {
            windows_sys::Win32::System::Threading::ReleaseMutex(self.0);
            windows_sys::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

#[cfg(test)]
mod tests;
