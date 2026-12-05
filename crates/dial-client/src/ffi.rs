//! UniFFI-ready facade for future iOS/Android (`apps/mobile`) clients.
//!
//! Exposes a flat, FFI-safe surface over `dial-client`'s headless state projections
//! (`CommandIndex`, `SessionMux`, `SettingsTreeBuilder`) and writer-lease roles so mobile apps
//! never duplicate transcript folding, command filtering, or lease arbitration.

use crate::state::{CommandIndex, LeaseRole, LiveCommandContext, SessionMux, SessionTab};
use dial_protocol::CommandDescriptor;

#[cfg(test)]
mod tests;

/// Flat snapshot handed across the FFI boundary to Swift / Kotlin UI layers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MobileSessionSnapshot {
    pub active_session_id: Option<String>,
    pub active_tab_id: Option<String>,
    pub lease_is_writer: bool,
    pub open_tab_count: u32,
}

/// FFI-safe handle owning headless client state for a mobile app session.
#[derive(Debug, Default)]
pub struct MobileSessionHandle {
    mux: SessionMux,
    commands: CommandIndex,
}

impl MobileSessionHandle {
    pub fn new(descriptors: Vec<CommandDescriptor>) -> Self {
        Self {
            mux: SessionMux::default(),
            commands: CommandIndex::new(descriptors),
        }
    }

    pub fn open_session(
        &mut self,
        tab_id: String,
        workspace_root: String,
        session_id: String,
        writer: bool,
    ) {
        self.mux.open_tab(SessionTab {
            tab_id: tab_id.clone(),
            workspace_root,
            session_id: Some(session_id),
            title: tab_id,
            turn_running: false,
            unread: false,
            lease: if writer {
                LeaseRole::Writer
            } else {
                LeaseRole::Observer
            },
        });
    }

    pub fn snapshot(&self) -> MobileSessionSnapshot {
        let active = self.mux.active_tab();
        MobileSessionSnapshot {
            active_session_id: active.and_then(|t| t.session_id.clone()),
            active_tab_id: active.map(|t| t.tab_id.clone()),
            lease_is_writer: active.is_some_and(|t| t.lease == LeaseRole::Writer),
            open_tab_count: self.mux.tabs().len() as u32,
        }
    }

    pub fn search_command_names(&self, query: &str, turn_running: bool) -> Vec<String> {
        let ctx = LiveCommandContext {
            has_git: None,
            turn_running,
            has_session: self
                .mux
                .active_tab()
                .and_then(|t| t.session_id.as_ref())
                .is_some(),
        };
        self.commands
            .search(query, ctx)
            .into_iter()
            .map(|m| m.descriptor.name.clone())
            .collect()
    }
}
