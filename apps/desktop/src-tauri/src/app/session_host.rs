//! The window's session owner. Selecting a project changes what is published, not which
//! engine owns a conversation. Each project's `Tabs` still routes work to its own workers.

use crate::model::Model;
use crate::tabs::{SCOPE_CHANGED, Tab, Tabs};
use crate::view::Workspace;
use std::collections::HashMap;

#[cfg(test)]
mod tests;

#[derive(Debug, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub(super) enum RestartDecision {
    Busy,
    ConfirmTerminals { ids: Vec<u32> },
    Reserved,
}

pub(super) struct SessionHost {
    workspace: Option<Workspace>,
    selected: Tabs,
    parked: HashMap<String, Tabs>,
    restart_reserved: bool,
}

impl Default for SessionHost {
    fn default() -> Self {
        Self {
            workspace: None,
            selected: Tabs::new(Tab::new(Model::default(), None)),
            parked: HashMap::new(),
            restart_reserved: false,
        }
    }
}

impl SessionHost {
    pub(super) fn workspace(&self) -> Option<&Workspace> {
        self.workspace.as_ref()
    }

    pub(super) fn root(&self) -> Option<&str> {
        self.workspace().map(|w| w.root.as_str())
    }

    pub(super) fn tabs(&self) -> &Tabs {
        &self.selected
    }

    pub(super) fn tabs_mut(&mut self) -> &mut Tabs {
        &mut self.selected
    }

    pub(super) fn select(
        &mut self,
        workspace: Workspace,
        start: impl FnOnce() -> Tab,
    ) -> Result<bool, String> {
        self.allow_work()?;
        if self.root() == Some(&workspace.root) {
            return Ok(false);
        }
        let tabs = self
            .parked
            .remove(&workspace.root)
            .unwrap_or_else(|| Tabs::new(start()));
        let previous = std::mem::replace(&mut self.selected, tabs);
        if let Some(old) = self.workspace.replace(workspace) {
            self.parked.insert(old.root, previous);
        }
        Ok(true)
    }

    pub(super) fn project_mut(&mut self, root: &str) -> Option<&mut Tabs> {
        if self.root() == Some(root) {
            Some(&mut self.selected)
        } else {
            self.parked.get_mut(root)
        }
    }

    pub(super) fn parked_mut(&mut self) -> impl Iterator<Item = (&str, &mut Tabs)> {
        self.parked
            .iter_mut()
            .map(|(root, tabs)| (root.as_str(), tabs))
    }

    pub(super) fn check_scope(
        &self,
        root: &str,
        engine: Option<u64>,
        session: Option<&str>,
    ) -> Result<(), String> {
        let tab = self.selected.active();
        if self.root() != Some(root) || engine.is_some_and(|id| id != tab.id) {
            return Err(SCOPE_CHANGED.into());
        }
        tab.check_scope(session)
    }

    fn projects(&self) -> impl Iterator<Item = &Tabs> {
        std::iter::once(&self.selected).chain(self.parked.values())
    }

    /// Include background workers and use the saved write's original root, not the selected one.
    pub(super) fn tabs_for_settings_write(
        &self,
        root: &str,
        scope: crate::engine::SettingScope,
    ) -> impl Iterator<Item = &Tab> {
        std::iter::once((self.root(), &self.selected))
            .chain(
                self.parked
                    .iter()
                    .map(|(root, tabs)| (Some(root.as_str()), tabs)),
            )
            .filter(move |(project, _)| {
                matches!(scope, crate::engine::SettingScope::Global) || *project == Some(root)
            })
            .flat_map(|(_, tabs)| tabs.iter())
    }

    pub(super) fn active_session_count(&self) -> usize {
        self.projects().map(Tabs::active_session_count).sum()
    }

    pub(super) fn voice_busy(&self) -> bool {
        self.projects()
            .flat_map(Tabs::iter)
            .any(|tab| tab.model.voice.prevents_restart())
    }

    pub(super) fn check_model_removal(&self, model: &str) -> Result<(), String> {
        self.projects()
            .try_for_each(|tabs| tabs.check_model_removal(model))
    }

    /// Called under the same Inner lock as turn submissions, voice starts and terminal opens.
    pub(super) fn reserve_restart(
        &mut self,
        terminals: Vec<u32>,
        confirmed: &[u32],
    ) -> Result<RestartDecision, String> {
        self.allow_work()?;
        if self.active_session_count() != 0 {
            return Ok(RestartDecision::Busy);
        }
        if terminals.iter().any(|id| !confirmed.contains(id)) {
            return Ok(RestartDecision::ConfirmTerminals { ids: terminals });
        }
        self.restart_reserved = true;
        Ok(RestartDecision::Reserved)
    }

    pub(super) fn allow_work(&self) -> Result<(), String> {
        if self.restart_reserved {
            Err(
                "Dial Desktop is installing an update and restarting. Try again after restart."
                    .into(),
            )
        } else {
            Ok(())
        }
    }

    pub(super) fn release_restart(&mut self) {
        self.restart_reserved = false;
    }

    pub(super) fn take_workers(&mut self) -> Vec<Tab> {
        let previous = std::mem::take(self);
        previous
            .selected
            .into_tabs()
            .into_iter()
            .chain(previous.parked.into_values().flat_map(Tabs::into_tabs))
            .collect()
    }
}
