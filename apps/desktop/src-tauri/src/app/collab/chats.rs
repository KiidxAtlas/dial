//! Project catalog for existing Companion chat owners. Each slot keeps its own journal binding,
//! memory board and runtime state, including when it is not the selected chat.
use super::{Chat, binding_path, lock_binding};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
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
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::app) enum Action {
    Create,
    Select,
    Rename,
}

impl Catalog {
    pub(super) fn selected_id(&self) -> &str {
        &self.selected
    }
}

impl Catalog {
    fn read(path: &Path) -> io::Result<Self> {
        let bytes = match fs::read(path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            result => result?,
        };
        let catalog: Self = serde_json::from_slice(&bytes)?;
        if !catalog
            .chats
            .iter()
            .zip(1_u64..)
            .all(|(item, index)| item.id == index.to_string())
            || !catalog.chats.iter().any(|item| item.id == catalog.selected)
        {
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

    pub(in crate::app) fn selected_and_parked(
        &mut self,
    ) -> (&mut Chat, impl Iterator<Item = &mut Chat>) {
        (&mut self.selected, self.parked.values_mut())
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
                let count = next.chats.len() + 1;
                let id = count.to_string();
                created = Some(Chat::load_binding(home, root, Some(binding(base, &id))));
                next.chats.push(Item {
                    id: id.clone(),
                    title: format!("Companion chat {count}"),
                });
                next.selected = id;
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
}

#[cfg(test)]
mod tests;
