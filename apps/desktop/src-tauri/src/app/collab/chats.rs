//! Project catalog for existing Companion chat owners. Each slot keeps its own journal binding,
//! memory board and runtime state, including when it is not the selected chat.
use super::{Chat, binding_path, lock_binding};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::{self, Write};
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};

const FIRST: &str = "1";

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Catalog {
    selected: String,
    chats: Vec<Item>,
    // Missing in older contiguous catalogs. Never reuse a deleted slot's binding.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    next_id: Option<u64>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
struct Item {
    id: String,
    title: String,
}

impl Default for Catalog {
    fn default() -> Self {
        Self {
            selected: FIRST.into(),
            chats: vec![Item {
                id: FIRST.into(),
                title: "Companion chat".into(),
            }],
            next_id: None,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::app) enum Action {
    Create,
    Select,
    Rename,
    Delete,
}

impl Catalog {
    pub(super) fn selected_id(&self) -> &str {
        &self.selected
    }

    pub(super) fn wake_chats(&self) -> Vec<crate::engine::WakeChat> {
        self.chats
            .iter()
            .map(|item| crate::engine::WakeChat {
                id: item.id.clone(),
                title: item.title.clone(),
                current: item.id == self.selected,
                route: None,
            })
            .collect()
    }

    pub(super) fn wake_destination(&self, id: &str, title: &str) -> bool {
        id != self.selected
            && self
                .chats
                .iter()
                .any(|item| item.id == id && item.title == title)
    }
}

impl Catalog {
    fn next_slot(&self) -> Result<u64, String> {
        self.next_id.map_or_else(
            || u64::try_from(self.chats.len() + 1).map_err(|error| error.to_string()),
            Ok,
        )
    }

    fn allocate(&mut self) -> Result<Item, String> {
        let slot = self.next_slot()?;
        self.next_id = Some(slot.checked_add(1).ok_or("No Companion chat slots left")?);
        // Titles can be reused; slot IDs cannot, since they own stored chat state.
        let titles: HashSet<_> = self.chats.iter().map(|item| item.title.as_str()).collect();
        let mut number = 2;
        let title = loop {
            let title = format!("Companion chat {number}");
            if !titles.contains(title.as_str()) {
                break title;
            }
            number += 1;
        };
        Ok(Item {
            id: slot.to_string(),
            title,
        })
    }

    fn read(path: &Path) -> io::Result<Self> {
        let bytes = match fs::read(path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            result => result?,
        };
        let catalog: Self = serde_json::from_slice(&bytes)?;
        let mut previous = 0;
        let valid_ids = catalog.chats.iter().all(|item| {
            let Ok(id) = item.id.parse::<u64>() else {
                return false;
            };
            let valid = id > previous
                && item.id == id.to_string()
                && catalog.next_id.map_or(id == previous + 1, |next| id < next);
            previous = id;
            valid
        });
        if !valid_ids || !catalog.chats.iter().any(|item| item.id == catalog.selected) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Invalid Companion chat catalog",
            ));
        }
        Ok(catalog)
    }

    fn write(&self, path: &Path) -> io::Result<()> {
        let mut file = tempfile::NamedTempFile::new_in(path.parent().expect("catalog directory"))?;
        serde_json::to_writer(&mut file, self)?;
        file.flush()?;
        file.as_file().sync_all()?;
        file.persist(path)?;
        Ok(())
    }
}

#[derive(Default)]
pub(in crate::app) struct Chats {
    base: Option<PathBuf>,
    catalog: Catalog,
    selected: Chat,
    parked: BTreeMap<String, Chat>,
}

impl Deref for Chats {
    type Target = Chat;
    fn deref(&self) -> &Chat {
        &self.selected
    }
}

impl DerefMut for Chats {
    fn deref_mut(&mut self) -> &mut Chat {
        &mut self.selected
    }
}

fn base(home: Option<&Path>, root: &str) -> Option<PathBuf> {
    super::launcher::app_dir(home).map(|dir| binding_path(&dir, root))
}

fn binding(base: &Path, id: &str) -> PathBuf {
    if id == FIRST {
        return base.to_owned();
    }
    base.with_extension(format!("chat-{id}.json"))
}

impl Chats {
    pub(in crate::app) fn load(home: Option<&Path>, root: &str) -> Self {
        Self::load_at(home, root, base(home, root))
    }

    fn load_at(home: Option<&Path>, root: &str, base: Option<PathBuf>) -> Self {
        let Some(base) = base else {
            return Self::default();
        };
        let catalog = Catalog::read(&base.with_extension("chats.json")).unwrap_or_default();
        let selected = Chat::load_binding(home, root, Some(binding(&base, &catalog.selected)));
        let parked = catalog
            .chats
            .iter()
            .filter(|item| item.id != catalog.selected)
            .map(|item| {
                let mut chat = Chat::load_binding(home, root, Some(binding(&base, &item.id)));
                chat.defer_notices = true;
                (item.id.clone(), chat)
            })
            .collect();
        Self {
            base: Some(base),
            catalog,
            selected,
            parked,
        }
    }

    pub(in crate::app) fn catalog(&self) -> &Catalog {
        &self.catalog
    }

    pub(in crate::app) fn selected_id(&self) -> &str {
        &self.catalog.selected
    }

    pub(in crate::app) fn title(&self) -> &str {
        self.catalog
            .chats
            .iter()
            .find(|item| item.id == self.catalog.selected)
            .map_or("Companion chat", |item| item.title.as_str())
    }

    pub(in crate::app) fn iter(&self) -> impl Iterator<Item = &Chat> {
        std::iter::once(&self.selected).chain(self.parked.values())
    }

    pub(in crate::app) fn iter_mut(&mut self) -> impl Iterator<Item = &mut Chat> {
        std::iter::once(&mut self.selected).chain(self.parked.values_mut())
    }

    /// Only sample live work when Companion is in use. Keep other chats' private tabs
    /// out of the project overview, including when a worker has no journal binding yet.
    pub(in crate::app) fn prepare_work(&self, tabs: &mut super::Tabs, foreground: bool) {
        let sampling = foreground
            && (self.companion_open
                || self.matches(tabs.active())
                || self.voice.retains_tab()
                || self.pending.is_some());
        let now = std::time::Instant::now();
        for tab in tabs.iter_mut() {
            tab.companion_private = self.iter().any(|chat| {
                chat.matches(tab)
                    || chat.is_research_tab(tab.id)
                    || chat.delegations.iter().any(|d| d.tab == tab.id)
                    || tab.session().is_some_and(|id| chat.owned.contains(id))
            });
            // Jobs can outlive their turn. Include connected idle sessions while Companion
            // is in use, but never probe another chat's workers or the chat itself.
            if sampling
                && (!tab.companion_private
                    || self.delegations.iter().any(|d| d.tab == tab.id)
                    || tab.session().is_some_and(|id| {
                        self.shown_delegations()
                            .iter()
                            .any(|d| d.session_id.as_deref() == Some(id))
                    }))
                && matches!(
                    tab.model.connection(),
                    crate::model::Connection::Live { .. }
                )
            {
                tab.sample_work(now);
            }
        }
    }

    pub(in crate::app) fn selected_and_parked(
        &mut self,
    ) -> (&Catalog, &mut Chat, impl Iterator<Item = &mut Chat>) {
        (&self.catalog, &mut self.selected, self.parked.values_mut())
    }

    pub(super) fn by_id_mut(&mut self, id: &str) -> Option<&mut Chat> {
        if id == self.catalog.selected {
            Some(&mut self.selected)
        } else {
            self.parked.get_mut(id)
        }
    }

    pub(super) fn change(
        &mut self,
        home: Option<&Path>,
        root: &str,
        expected: &str,
        action: Action,
        id: Option<&str>,
        title: Option<&str>,
    ) -> Result<bool, String> {
        let stale = "The selected Companion chat changed. Open the chat menu again.";
        if self.catalog.selected != expected {
            return Err(stale.into());
        }
        let base = self
            .base
            .as_deref()
            .ok_or("Companion storage is unavailable")?;
        let path = base.with_extension("chats.json");
        let storage_error = |error| format!("Could not save Companion chats: {error}");
        let _lock = lock_binding(&path).map_err(storage_error)?;
        if Catalog::read(&path).map_err(storage_error)? != self.catalog {
            return Err(stale.into());
        }
        let mut next = self.catalog.clone();
        let mut created = None;
        match action {
            Action::Create => {
                let item = next.allocate()?;
                created = Some(Chat::load_binding(
                    home,
                    root,
                    Some(binding(base, &item.id)),
                ));
                next.selected.clone_from(&item.id);
                next.chats.push(item);
            }
            Action::Select | Action::Rename => {
                let item = next
                    .chats
                    .iter_mut()
                    .find(|item| Some(item.id.as_str()) == id)
                    .ok_or("Companion chat not found")?;
                if matches!(action, Action::Select) {
                    next.selected.clone_from(&item.id);
                } else {
                    let title = title
                        .unwrap_or_default()
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ");
                    if title.is_empty() || title.chars().count() > 80 {
                        return Err(
                            "Enter a Companion chat name between 1 and 80 characters".into()
                        );
                    }
                    item.title = title;
                }
            }
            Action::Delete => {
                let index = next
                    .chats
                    .iter()
                    .position(|item| {
                        Some(item.id.as_str()) == id && Some(item.title.as_str()) == title
                    })
                    .ok_or("Companion chat not found")?;
                next.next_id = Some(next.next_slot()?);
                let removed = next.chats.remove(index);
                if next.chats.is_empty() {
                    let mut item = next.allocate()?;
                    item.title = "Companion chat".into();
                    created = Some(Chat::load_binding(
                        home,
                        root,
                        Some(binding(base, &item.id)),
                    ));
                    next.chats.push(item);
                }
                if removed.id == next.selected {
                    next.selected
                        .clone_from(&next.chats[index.min(next.chats.len() - 1)].id);
                }
            }
        }
        let switched = next.selected != self.catalog.selected;
        if next != self.catalog {
            next.write(&path).map_err(storage_error)?;
            if switched {
                let mut selected = created.unwrap_or_else(|| {
                    self.parked
                        .remove(&next.selected)
                        .expect("catalog slots have Chat owners")
                });
                selected.defer_notices = false;
                let mut previous = std::mem::replace(&mut self.selected, selected);
                previous.defer_notices = true;
                self.parked.insert(self.catalog.selected.clone(), previous);
            }
            self.catalog = next;
        }
        Ok(switched)
    }

    /// The old owner is kept until the switch path can stop its audio and retire its tab.
    pub(super) fn take_removed(&mut self, id: &str) -> Option<Chat> {
        (!self.catalog.chats.iter().any(|item| item.id == id))
            .then(|| self.parked.remove(id))
            .flatten()
    }
}

#[cfg(test)]
mod tests;
