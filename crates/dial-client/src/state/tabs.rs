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
#[derive(Debug, Clone, Default)]
pub struct SessionMux {
    tabs: Vec<SessionTab>,
    active_tab_id: Option<String>,
}

impl SessionMux {
    pub fn tabs(&self) -> &[SessionTab] {
        &self.tabs
    }

    pub fn active_tab(&self) -> Option<&SessionTab> {
        let id = self.active_tab_id.as_deref()?;
        self.tabs.iter().find(|t| t.tab_id == id)
    }

    pub fn open_tab(&mut self, tab: SessionTab) {
        let id = tab.tab_id.clone();
        if let Some(existing) = self.tabs.iter_mut().find(|t| t.tab_id == id) {
            *existing = tab;
        } else {
            self.tabs.push(tab);
        }
        self.active_tab_id = Some(id);
    }

    pub fn activate(&mut self, tab_id: &str) -> bool {
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.tab_id == tab_id) {
            tab.unread = false;
            self.active_tab_id = Some(tab_id.to_owned());
            true
        } else {
            false
        }
    }

    pub fn close(&mut self, tab_id: &str) -> bool {
        let Some(pos) = self.tabs.iter().position(|t| t.tab_id == tab_id) else {
            return false;
        };
        self.tabs.remove(pos);
        if self.active_tab_id.as_deref() == Some(tab_id) {
            self.active_tab_id = self
                .tabs
                .get(pos.saturating_sub(1))
                .or_else(|| self.tabs.first())
                .map(|t| t.tab_id.clone());
        }
        true
    }

    /// Finds the tab currently holding `session_id`, if any (so resuming switches instead of
    /// opening a duplicate writer on the same JSONL journal).
    pub fn tab_for_session(&self, session_id: &str) -> Option<&SessionTab> {
        self.tabs
            .iter()
            .find(|t| t.session_id.as_deref() == Some(session_id))
    }

    /// Marks `tab_id` unread if it is not currently active.
    pub fn mark_activity(&mut self, tab_id: &str) {
        if self.active_tab_id.as_deref() == Some(tab_id) {
            return;
        }
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.tab_id == tab_id) {
            tab.unread = true;
        }
    }
}
