//! Full-duplex mid-flight steering channel for active System 1 desktop loops.
//!
//! Allows voice or text directives to redirect, pause, resume, or approve/deny
//! risky micro-steps without aborting the surrounding agent turn or discarding
//! verified progress.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use parking_lot::{Condvar, Mutex};
use serde::{Deserialize, Serialize};

/// Origin of a mid-flight steering directive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SteeringSource {
    Voice,
    Text,
    Overlay,
    System,
}

/// Live directive delivered to an in-flight System 1 desktop run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SteeringDirective {
    /// Update or refine the active goal without cancelling verified progress.
    Redirect {
        instruction: String,
        source: SteeringSource,
    },
    /// Hold execution before the next micro-step without tearing down the session.
    Pause {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// Resume a paused System 1 run.
    Resume,
    /// Approve a pending consequential/destructive action pause gate.
    ApproveRisk { step_id: u64 },
    /// Reject a pending consequential/destructive action pause gate.
    DenyRisk {
        step_id: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// Cleanly stop the System 1 loop and return control to System 2.
    Stop {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
}

#[derive(Default)]
struct SteeringInner {
    sequence: AtomicU64,
    pending: AtomicU64,
    queue: Mutex<VecDeque<SteeringDirective>>,
    wake: Condvar,
}

/// Lock-free-checked, thread-safe channel for mid-flight steering directives.
#[derive(Clone, Default)]
pub struct SteeringChannel(Arc<SteeringInner>);

impl std::fmt::Debug for SteeringChannel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SteeringChannel")
            .field("sequence", &self.sequence())
            .field("pending", &self.pending_count())
            .finish()
    }
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<SteeringChannel>();
};

impl SteeringChannel {
    pub fn new() -> Self {
        Self::default()
    }

    /// Enqueue a directive and wake any thread waiting for steering input.
    pub fn push(&self, directive: SteeringDirective) -> u64 {
        let mut queue = self.0.queue.lock();
        queue.push_back(directive);
        self.0.pending.store(queue.len() as u64, Ordering::Release);
        let seq = self.0.sequence.fetch_add(1, Ordering::AcqRel) + 1;
        self.0.wake.notify_all();
        seq
    }

    /// Fast atomic check suitable for every 20–80ms micro-step boundary.
    pub fn has_pending(&self) -> bool {
        self.0.pending.load(Ordering::Acquire) > 0
    }

    pub fn pending_count(&self) -> u64 {
        self.0.pending.load(Ordering::Acquire)
    }

    pub fn sequence(&self) -> u64 {
        self.0.sequence.load(Ordering::Acquire)
    }

    /// Drain all queued directives in FIFO order without blocking.
    pub fn drain(&self) -> Vec<SteeringDirective> {
        if !self.has_pending() {
            return Vec::new();
        }
        let mut queue = self.0.queue.lock();
        let items: Vec<_> = queue.drain(..).collect();
        self.0.pending.store(0, Ordering::Release);
        items
    }

    /// Block until at least one directive is available or `timeout` elapses.
    pub fn wait_for_directives(&self, timeout: Duration) -> Vec<SteeringDirective> {
        let deadline = Instant::now() + timeout;
        let mut queue = self.0.queue.lock();
        while queue.is_empty() {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Vec::new();
            }
            self.0.wake.wait_for(&mut queue, remaining);
        }
        let items: Vec<_> = queue.drain(..).collect();
        self.0.pending.store(0, Ordering::Release);
        items
    }
}

static ACTIVE_CHANNEL: Mutex<Option<SteeringChannel>> = Mutex::new(None);

/// RAII registration binding a [`SteeringChannel`] as the active desktop steering target
/// for the lifetime of a System 1 run.
pub struct ActiveSteeringGuard {
    channel: SteeringChannel,
}

impl ActiveSteeringGuard {
    pub fn register(channel: SteeringChannel) -> Self {
        *ACTIVE_CHANNEL.lock() = Some(channel.clone());
        Self { channel }
    }

    pub fn channel(&self) -> &SteeringChannel {
        &self.channel
    }
}

impl Drop for ActiveSteeringGuard {
    fn drop(&mut self) {
        let mut slot = ACTIVE_CHANNEL.lock();
        if slot
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(&current.0, &self.channel.0))
        {
            *slot = None;
        }
    }
}

/// Returns the currently active System 1 steering channel, if a desktop loop is running.
pub fn active_channel() -> Option<SteeringChannel> {
    ACTIVE_CHANNEL.lock().clone()
}

/// Convenience helper for voice/text/RPC callers to steer an active System 1 run.
/// Returns `true` if a live System 1 loop received the directive.
pub fn try_steer_active(directive: SteeringDirective) -> bool {
    let Some(channel) = active_channel() else {
        return false;
    };
    channel.push(directive);
    true
}

#[cfg(test)]
mod tests;
