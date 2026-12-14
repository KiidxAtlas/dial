//! Workspace-keyed, reference-counted warm service pools shared across daemon clients.

use dial_protocol::DaemonPoolKind;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

/// Category of long-lived warm service shared across CLI, Desktop, and Mobile sessions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum WarmPoolKind {
    Mcp,
    Lsp,
    CodebaseIndex,
    LocalInference,
    Scheduler,
}

impl From<DaemonPoolKind> for WarmPoolKind {
    fn from(kind: DaemonPoolKind) -> Self {
        match kind {
            DaemonPoolKind::Mcp => Self::Mcp,
            DaemonPoolKind::Lsp => Self::Lsp,
            DaemonPoolKind::CodebaseIndex => Self::CodebaseIndex,
            DaemonPoolKind::LocalInference => Self::LocalInference,
            DaemonPoolKind::Scheduler => Self::Scheduler,
        }
    }
}

/// Unique key identifying one warm service pool for a workspace.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WarmPoolKey {
    pub workspace_root: PathBuf,
    pub kind: WarmPoolKind,
}

impl WarmPoolKey {
    pub fn new(workspace_root: impl Into<PathBuf>, kind: WarmPoolKind) -> Self {
        Self {
            workspace_root: workspace_root.into(),
            kind,
        }
    }
}

/// Tracks which clients hold references to each workspace warm pool so pools stay warm while any
/// client uses the workspace and drain cleanly once all clients detach.
#[derive(Debug, Default)]
pub struct WarmPoolRegistry {
    leases: BTreeMap<WarmPoolKey, BTreeSet<String>>,
}

impl WarmPoolRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Acquires a reference to `key` for `client_id`. Returns `true` if the pool was newly opened.
    pub fn acquire(&mut self, key: WarmPoolKey, client_id: &str) -> bool {
        let holders = self.leases.entry(key).or_default();
        let was_empty = holders.is_empty();
        holders.insert(client_id.to_owned());
        was_empty
    }

    /// Releases `client_id` from every warm pool it holds, returning pools that reached zero refs.
    pub fn release_client(&mut self, client_id: &str) -> Vec<WarmPoolKey> {
        let mut drained = Vec::new();
        for (key, holders) in &mut self.leases {
            if holders.remove(client_id) && holders.is_empty() {
                drained.push(key.clone());
            }
        }
        for key in &drained {
            self.leases.remove(key);
        }
        drained
    }

    pub fn ref_count(&self, key: &WarmPoolKey) -> usize {
        self.leases.get(key).map_or(0, BTreeSet::len)
    }

    pub fn active_pools(&self) -> usize {
        self.leases.len()
    }
}
