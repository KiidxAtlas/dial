//! Session hub and explicit single-writer lease arbiter.
//!
//! Every session hosted by `diald` has at most **one** writer lease (owning prompt submission,
//! approvals, and journal mutations) and **N** live read-only observers receiving real-time
//! event fanout.

use dial_protocol::{AttachRole, LeaseTransferMode, SessionLeaseState};
use std::collections::{BTreeMap, BTreeSet};

/// Error returned when a writer lease operation cannot proceed safely.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LeaseError {
    /// Another client holds the writer lease; call `claim_writer` to transfer or attach as observer.
    LeaseHeld { holder: String },
    /// A turn is currently running under another writer; pass `Force` after explicit confirmation.
    TurnActive { holder: String },
    /// The client is not attached to the named session.
    NotAttached,
}

impl std::fmt::Display for LeaseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::LeaseHeld { holder } => {
                write!(f, "session writer lease is currently held by `{holder}`")
            }
            Self::TurnActive { holder } => write!(
                f,
                "cannot transfer writer lease while `{holder}` has an active turn; confirm force handoff or fork"
            ),
            Self::NotAttached => write!(f, "client is not attached to this session"),
        }
    }
}

impl std::error::Error for LeaseError {}

#[derive(Debug, Default)]
struct HostedSession {
    writer: Option<String>,
    observers: BTreeSet<String>,
    turn_running: bool,
}

impl HostedSession {
    fn snapshot(&self, session_id: &str) -> SessionLeaseState {
        SessionLeaseState {
            session_id: session_id.to_owned(),
            writer_client_id: self.writer.clone(),
            observer_count: self.observers.len(),
            turn_running: self.turn_running,
        }
    }

    fn is_empty(&self) -> bool {
        self.writer.is_none() && self.observers.is_empty()
    }
}

/// Coordinates attached clients and single-writer leases across all open daemon sessions.
#[derive(Debug, Default)]
pub struct SessionHub {
    sessions: BTreeMap<String, HostedSession>,
}

impl SessionHub {
    pub fn new() -> Self {
        Self::default()
    }

    /// Attaches `client_id` to `session_id` as either `Writer` or `Observer`.
    /// Requesting `Writer` succeeds when the session has no writer or the same client already
    /// holds it; otherwise returns [`LeaseError::LeaseHeld`].
    pub fn attach(
        &mut self,
        session_id: &str,
        client_id: &str,
        role: AttachRole,
    ) -> Result<SessionLeaseState, LeaseError> {
        let entry = self.sessions.entry(session_id.to_owned()).or_default();
        match role {
            AttachRole::Writer => match entry.writer.as_deref() {
                None => {
                    entry.observers.remove(client_id);
                    entry.writer = Some(client_id.to_owned());
                }
                Some(holder) if holder == client_id => {}
                Some(holder) => {
                    return Err(LeaseError::LeaseHeld {
                        holder: holder.to_owned(),
                    });
                }
            },
            AttachRole::Observer => {
                if entry.writer.as_deref() != Some(client_id) {
                    entry.observers.insert(client_id.to_owned());
                }
            }
        }
        Ok(entry.snapshot(session_id))
    }

    /// Transfers writer ownership to an attached client (demoting any previous writer to observer).
    pub fn claim_writer(
        &mut self,
        session_id: &str,
        client_id: &str,
        mode: LeaseTransferMode,
    ) -> Result<SessionLeaseState, LeaseError> {
        let Some(entry) = self.sessions.get_mut(session_id) else {
            return Err(LeaseError::NotAttached);
        };
        let attached =
            entry.writer.as_deref() == Some(client_id) || entry.observers.contains(client_id);
        if !attached {
            return Err(LeaseError::NotAttached);
        }
        if entry.writer.as_deref() == Some(client_id) {
            return Ok(entry.snapshot(session_id));
        }
        if entry.turn_running
            && mode == LeaseTransferMode::IfIdle
            && let Some(holder) = entry.writer.clone()
        {
            return Err(LeaseError::TurnActive { holder });
        }
        if let Some(prev) = entry.writer.take() {
            entry.observers.insert(prev);
        }
        entry.observers.remove(client_id);
        entry.writer = Some(client_id.to_owned());
        Ok(entry.snapshot(session_id))
    }

    /// Demotes the current writer to observer so another client can claim control seamlessly.
    pub fn release_writer(
        &mut self,
        session_id: &str,
        client_id: &str,
    ) -> Result<SessionLeaseState, LeaseError> {
        let Some(entry) = self.sessions.get_mut(session_id) else {
            return Err(LeaseError::NotAttached);
        };
        if entry.writer.as_deref() == Some(client_id) {
            entry.writer = None;
            entry.observers.insert(client_id.to_owned());
            return Ok(entry.snapshot(session_id));
        }
        if entry.observers.contains(client_id) {
            return Ok(entry.snapshot(session_id));
        }
        Err(LeaseError::NotAttached)
    }

    /// Records whether an active inference/tool turn is currently running on `session_id`.
    pub fn set_turn_running(&mut self, session_id: &str, running: bool) {
        if let Some(entry) = self.sessions.get_mut(session_id) {
            entry.turn_running = running;
        }
    }

    /// Detaches `client_id` (e.g. on disconnect), automatically releasing any held writer lease.
    pub fn detach(&mut self, session_id: &str, client_id: &str) -> Option<SessionLeaseState> {
        let remove = {
            let entry = self.sessions.get_mut(session_id)?;
            if entry.writer.as_deref() == Some(client_id) {
                entry.writer = None;
                entry.turn_running = false;
            }
            entry.observers.remove(client_id);
            entry.is_empty()
        };
        if remove {
            self.sessions.remove(session_id);
            None
        } else {
            self.sessions
                .get(session_id)
                .map(|s| s.snapshot(session_id))
        }
    }

    /// Detaches `client_id` from every session it was connected to (crash/EOF cleanup).
    pub fn detach_client_all(&mut self, client_id: &str) {
        let ids: Vec<String> = self.sessions.keys().cloned().collect();
        for id in ids {
            self.detach(&id, client_id);
        }
    }

    pub fn snapshot(&self, session_id: &str) -> Option<SessionLeaseState> {
        self.sessions
            .get(session_id)
            .map(|s| s.snapshot(session_id))
    }

    pub fn snapshots(&self) -> Vec<SessionLeaseState> {
        self.sessions
            .iter()
            .map(|(id, session)| session.snapshot(id))
            .collect()
    }

    pub fn active_session_count(&self) -> usize {
        self.sessions.len()
    }
}
