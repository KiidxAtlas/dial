//! Background reads of the plain RPC controller, bounded and scoped to one connection.
//!
//! Reads run off the controller thread and are admitted to bounded lanes. Local
//! settings and offline model lists stay available when network or history reads fill the general
//! lane. Runtime update checks also have their own lane. A full lane refuses new work with `busy`
//! at once, never queued.
//! Every job belongs to its connection. [`ReadJobs::close`] runs when the connection ends (EOF,
//! shutdown or a dead transport): new reads are refused, answers that have not been delivered are
//! suppressed, and cancellable work sees the connection's cancel token. Work that cannot be
//! cancelled finishes on its own thread under its owner's limits and never blocks the controller.
#[cfg(test)]
use super::RequestError;
use super::coded;
use anyhow::Result;
use dial_protocol::ErrorCode;
use serde_json::Value;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
};

/// General reads one connection may have in flight at once.
pub(super) const MAX_CONCURRENT_READS: usize = 4;

/// Saved-session navigation must remain available during provider and other background reads.
pub(super) const MAX_CONCURRENT_SESSION_READS: usize = 4;

/// The Desktop role picker fans out four local reads at once. Leave two slots for concurrent
/// settings or model UI requests without raising the bound for general reads.
pub(super) const MAX_CONCURRENT_SETTINGS_READS: usize = 6;

#[derive(Clone, Copy)]
pub(super) enum ReadLane {
    General,
    Sessions,
    Settings,
    ModelVerification,
    ScreenChange,
}

/// Runtime update checks one connection may have in flight at once. A check probes package
/// registries for up to minutes, so it has a lane of its own: checks never take a read slot, and
/// reads never wait on a check. Two admit a client that restarts a check before the previous one
/// answered; a third is refused `busy`.
pub(super) const MAX_CONCURRENT_RUNTIME_CHECKS: usize = 2;

/// The background reads of one control connection.
pub(super) struct ReadJobs {
    general: Arc<AtomicUsize>,
    sessions: Arc<AtomicUsize>,
    settings: Arc<AtomicUsize>,
    model_verification: Arc<AtomicUsize>,
    screen_change: Arc<AtomicUsize>,
    /// Runtime update checks in flight, counted apart from the other two lanes.
    runtime_checks: Arc<AtomicUsize>,
    /// Connection lifetime. Set once the connection ends; it is also the cancel token that
    /// cancellable work receives.
    closed: Arc<AtomicBool>,
}

impl ReadJobs {
    pub(super) fn new() -> Self {
        Self {
            general: Arc::new(AtomicUsize::new(0)),
            sessions: Arc::new(AtomicUsize::new(0)),
            settings: Arc::new(AtomicUsize::new(0)),
            model_verification: Arc::new(AtomicUsize::new(0)),
            screen_change: Arc::new(AtomicUsize::new(0)),
            runtime_checks: Arc::new(AtomicUsize::new(0)),
            closed: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Starts `work` on its own thread and passes its result to `deliver`, unless the connection
    /// closed before the work finished. `work` receives the connection's cancel token.
    ///
    /// # Errors
    /// Nothing is started and the reason is returned (the caller answers the request with it)
    /// when the connection has closed or the specified lane is full.
    pub(super) fn spawn(
        &self,
        lane: ReadLane,
        work: impl FnOnce(Arc<AtomicBool>) -> Result<Value> + Send + 'static,
        deliver: impl FnOnce(Result<Value>) + Send + 'static,
    ) -> Result<()> {
        let (in_flight, limit) = match lane {
            ReadLane::General => (&self.general, MAX_CONCURRENT_READS),
            ReadLane::Sessions => {
                return self.spawn_in(
                    &self.sessions,
                    MAX_CONCURRENT_SESSION_READS,
                    "session reads",
                    work,
                    deliver,
                );
            }
            ReadLane::Settings => (&self.settings, MAX_CONCURRENT_SETTINGS_READS),
            ReadLane::ScreenChange => {
                return self.spawn_in(&self.screen_change, 1, "screen comparisons", work, deliver);
            }
            ReadLane::ModelVerification => {
                return self.spawn_in(
                    &self.model_verification,
                    2,
                    "model verifications",
                    work,
                    deliver,
                );
            }
        };
        self.spawn_in(in_flight, limit, "reads", work, deliver)
    }

    /// [`ReadJobs::spawn`] for a `runtime_update` check, admitted against
    /// [`MAX_CONCURRENT_RUNTIME_CHECKS`] instead of the read bound. Connection close reaches it
    /// the same way.
    ///
    /// # Errors
    /// As [`ReadJobs::spawn`], with the check bound in place of the read bound.
    pub(super) fn spawn_runtime_check(
        &self,
        work: impl FnOnce(Arc<AtomicBool>) -> Result<Value> + Send + 'static,
        deliver: impl FnOnce(Result<Value>) + Send + 'static,
    ) -> Result<()> {
        self.spawn_in(
            &self.runtime_checks,
            MAX_CONCURRENT_RUNTIME_CHECKS,
            "runtime update checks",
            work,
            deliver,
        )
    }

    fn spawn_in(
        &self,
        lane: &Arc<AtomicUsize>,
        limit: usize,
        what: &str,
        work: impl FnOnce(Arc<AtomicBool>) -> Result<Value> + Send + 'static,
        deliver: impl FnOnce(Result<Value>) + Send + 'static,
    ) -> Result<()> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(coded(ErrorCode::Busy, "the control connection is closing"));
        }
        let slot = Slot::acquire(lane, limit).ok_or_else(|| {
            coded(
                ErrorCode::Busy,
                format!("{limit} {what} are already running; retry when one finishes"),
            )
        })?;
        let closed = self.closed.clone();
        thread::Builder::new()
            .name("rpc-read".into())
            .spawn(move || {
                // Held for the whole job, so the slot frees when the work and its answer are done.
                let _slot = slot;
                let result = work(closed.clone());
                if !closed.load(Ordering::SeqCst) {
                    deliver(result);
                }
            })
            .map(drop)
            .map_err(|error| {
                coded(
                    ErrorCode::Failed,
                    format!("could not start a read: {error}"),
                )
            })
    }

    /// Ends the connection's reads: refuses new ones and suppresses answers not yet delivered.
    pub(super) fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
    }

    /// Reads and runtime update checks currently holding a slot.
    #[cfg(test)]
    pub(super) fn in_flight(&self) -> usize {
        self.general.load(Ordering::SeqCst)
            + self.sessions.load(Ordering::SeqCst)
            + self.settings.load(Ordering::SeqCst)
            + self.runtime_checks.load(Ordering::SeqCst)
            + self.model_verification.load(Ordering::SeqCst)
            + self.screen_change.load(Ordering::SeqCst)
    }
}

/// One admitted read; its slot is released when the read's thread finishes or unwinds.
struct Slot(Arc<AtomicUsize>);

impl Slot {
    fn acquire(in_flight: &Arc<AtomicUsize>, limit: usize) -> Option<Slot> {
        let mut current = in_flight.load(Ordering::SeqCst);
        loop {
            if current >= limit {
                return None;
            }
            match in_flight.compare_exchange_weak(
                current,
                current + 1,
                Ordering::SeqCst,
                Ordering::SeqCst,
            ) {
                Ok(_) => return Some(Slot(in_flight.clone())),
                Err(actual) => current = actual,
            }
        }
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// The refusal code of a request `spawn` declined, for tests and callers that inspect it.
#[cfg(test)]
pub(super) fn refusal_code(error: &anyhow::Error) -> Option<ErrorCode> {
    error
        .downcast_ref::<RequestError>()
        .map(|refused| refused.code)
}

#[cfg(test)]
mod tests;
