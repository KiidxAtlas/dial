//! Headless multi-tab / multi-session multiplexer shared by Desktop and future Mobile frontends.

#[cfg(test)]
mod tests;

/// Role a client tab holds on a session (preparing for `diald` writer-lease handoff).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LeaseRole {
    #[default]
    Writer,
    Observer,
}

/// One open client tab bound to a workspace and optional live session ID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionTab {
    pub tab_id: String,
    pub workspace_root: String,
    pub session_id: Option<String>,
    pub title: String,
    pub turn_running: bool,
    pub unread: bool,
    pub lease: LeaseRole,
}

/// Manages open session tabs, active tab selection, and duplicate-resume routing.
#[derive(Debug, Clone)]
pub struct TabSet<T> {
    tabs: Vec<T>,
    // Zero for an empty mux; otherwise always a valid index.
    active: usize,
}

impl<T> Default for TabSet<T> {
    fn default() -> Self {
        Self {
            tabs: Vec::new(),
            active: 0,
        }
    }
}

impl<T> TabSet<T> {
    /// Open tabs in display order.
    pub fn tabs(&self) -> &[T] {
        &self.tabs
    }

    /// Update tab contents without changing the number of tabs.
    pub fn tabs_mut(&mut self) -> &mut [T] {
        &mut self.tabs
    }

    /// Return all tabs for shutdown.
    pub fn into_tabs(self) -> Vec<T> {
        self.tabs
    }

    /// Selected position, or none before the first tab opens.
    pub fn active_index(&self) -> Option<usize> {
        self.tabs.get(self.active).map(|_| self.active)
    }

    /// Currently selected tab.
    pub fn active_tab(&self) -> Option<&T> {
        self.tabs.get(self.active)
    }

    /// Find the first owner, including pending opens when the frontend tracks them.
    pub fn session_index(&self, id: &str, owns: impl Fn(&T, &str) -> bool) -> Option<usize> {
        self.tabs.iter().position(|tab| owns(tab, id))
    }

    /// Append a new tab without taking focus from another tab.
    pub fn push_background(&mut self, tab: T) {
        self.tabs.push(tab);
    }

    /// Append and select a new tab.
    pub fn push_active(&mut self, tab: T) {
        self.active = self.tabs.len();
        self.tabs.push(tab);
    }

    /// Select a valid position, leaving selection unchanged on a miss.
    pub fn select(&mut self, index: usize) -> Option<&mut T> {
        let tab = self.tabs.get_mut(index)?;
        self.active = index;
        Some(tab)
    }

    /// Keep the same selection on background removal; prefer the previous neighbor on close.
    pub fn remove(&mut self, index: usize) -> Option<T> {
        if index >= self.tabs.len() {
            return None;
        }
        let tab = self.tabs.remove(index);
        if index <= self.active {
            self.active = self.active.saturating_sub(1);
        }
        Some(tab)
    }
}

/// Client tabs with string IDs, unread tracking and session routing.
pub type SessionMux = TabSet<SessionTab>;

impl SessionMux {
    pub fn open_tab(&mut self, tab: SessionTab) {
        if let Some(existing) = self.tabs.iter().position(|t| t.tab_id == tab.tab_id) {
            self.tabs[existing] = tab;
            self.active = existing;
        } else {
            self.push_active(tab);
        }
    }

    pub fn activate(&mut self, tab_id: &str) -> bool {
        if let Some(tab) = self
            .tabs
            .iter()
            .position(|t| t.tab_id == tab_id)
            .and_then(|i| self.select(i))
        {
            tab.unread = false;
            true
        } else {
            false
        }
    }

    pub fn close(&mut self, tab_id: &str) -> bool {
        let Some(pos) = self.tabs.iter().position(|t| t.tab_id == tab_id) else {
            return false;
        };
        self.remove(pos).is_some()
    }

    /// Finds the tab currently holding `session_id`, if any (so resuming switches instead of
    /// opening a duplicate writer on the same JSONL journal).
    pub fn tab_for_session(&self, session_id: &str) -> Option<&SessionTab> {
        self.session_index(session_id, |tab, id| tab.session_id.as_deref() == Some(id))
            .map(|index| &self.tabs[index])
    }

    /// Marks `tab_id` unread if it is not currently active.
    pub fn mark_activity(&mut self, tab_id: &str) {
        if self.active_tab().is_some_and(|tab| tab.tab_id == tab_id) {
            return;
        }
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.tab_id == tab_id) {
            tab.unread = true;
        }
    }
}
