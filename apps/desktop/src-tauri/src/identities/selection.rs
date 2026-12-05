//! Desktop-wide Identity preferences. The lock and selection share the same transaction
//! boundary as agent mutations, so relocking cannot race an approved host call.

use super::{Store, valid_id, write_atomic};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io;

pub(super) const LOCKED: &str = "Identity changes are locked for agents. Unlock agent access in the Desktop Identities sidebar, then ask again.";
pub(super) const CHANGED: &str = "identity-preferences-changed";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Selection {
    pub id: Option<String>,
    pub changed_by_agent: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Preferences {
    pub agent_locked: bool,
    pub selections: BTreeMap<String, Selection>,
    legacy_imported: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            agent_locked: true,
            selections: BTreeMap::new(),
            legacy_imported: false,
        }
    }
}

pub(super) fn key(root: &str, session: &str) -> Result<String, String> {
    if root.is_empty() || session.is_empty() || root.contains('\0') || session.contains('\0') {
        return Err("An Identity selection needs a workspace and chat id".into());
    }
    Ok(format!("{root}\0{session}"))
}

impl Preferences {
    pub(super) fn clear_identity(&mut self, id: &str, agent: bool) {
        for selected in self.selections.values_mut() {
            if selected.id.as_deref() == Some(id) {
                *selected = Selection {
                    id: None,
                    changed_by_agent: agent,
                };
            }
        }
    }
}

impl Store {
    pub(super) fn edit_preferences<T>(
        &self,
        edit: impl FnOnce(&mut Preferences) -> Result<T, String>,
    ) -> Result<T, String> {
        let root = self.root_dir()?;
        fs::create_dir_all(root).map_err(|e| e.to_string())?;
        // Also serialize with a second Desktop process using the same Identity store. Windows
        // refuses `LockFileEx` on an append-only handle, so open it for writing (never truncated).
        let lock = File::options()
            .create(true)
            .write(true)
            .truncate(false)
            .open(root.join(".preferences.lock"))
            .map_err(|e| format!("Could not open the Identity preferences lock: {e}"))?;
        lock.lock()
            .map_err(|e| format!("Could not lock Identity preferences: {e}"))?;
        let path = root.join("preferences.json");
        let mut prefs = match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice::<Preferences>(&bytes).map_err(|e| {
                format!("Could not read Identity preferences; agent access stays locked: {e}")
            })?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Preferences::default(),
            Err(e) => {
                return Err(format!(
                    "Could not read Identity preferences; agent access stays locked: {e}"
                ));
            }
        };
        let before = prefs.clone();
        let result = edit(&mut prefs)?;
        if before != prefs {
            write_atomic(
                &path,
                &serde_json::to_vec(&prefs).map_err(|e| e.to_string())?,
            )?;
        }
        Ok(result)
    }

    pub fn preferences(
        &self,
        legacy: Option<BTreeMap<String, String>>,
    ) -> Result<Preferences, String> {
        self.edit_preferences(|prefs| {
            if let Some(legacy) = legacy.filter(|_| !prefs.legacy_imported) {
                for (scope, id) in legacy {
                    if scope
                        .split_once('\0')
                        .is_some_and(|(root, session)| key(root, session).is_ok())
                        && valid_id(&id)
                    {
                        prefs.selections.entry(scope).or_insert(Selection {
                            id: Some(id),
                            changed_by_agent: false,
                        });
                    }
                }
                prefs.legacy_imported = true;
            }
            Ok(prefs.clone())
        })
    }

    pub fn set_agent_locked(&self, locked: bool) -> Result<(), String> {
        self.edit_preferences(|prefs| {
            prefs.agent_locked = locked;
            Ok(())
        })
    }

    pub fn select(
        &self,
        root: &str,
        session: &str,
        id: Option<String>,
        draft: bool,
    ) -> Result<(), String> {
        let key = key(root, session)?;
        self.edit_preferences(|prefs| {
            // A late startup handoff must not overwrite a previously saved choice, including Dial.
            if draft && prefs.selections.contains_key(&key) {
                return Ok(());
            }
            self.validate_selection(id.as_deref())?;
            prefs.selections.insert(
                key,
                Selection {
                    id,
                    changed_by_agent: false,
                },
            );
            Ok(())
        })
    }

    /// Outer None means no saved choice yet; inner None is an explicit Default Dial.
    pub fn selected_identity(
        &self,
        root: &str,
        session: &str,
    ) -> Result<Option<Option<String>>, String> {
        let key = key(root, session)?;
        self.edit_preferences(|prefs| {
            Ok(prefs
                .selections
                .get(&key)
                .map(|selection| selection.id.clone()))
        })
    }
    pub(super) fn validate_selection(&self, id: Option<&str>) -> Result<(), String> {
        if let Some(id) = id {
            let _guard = self.guard();
            Self::read_def(&self.identity_dir(id)?)?;
        }
        Ok(())
    }

    pub fn delete_for_user(&self, id: &str) -> Result<(), String> {
        self.edit_preferences(|prefs| {
            self.delete(id)?;
            prefs.clear_identity(id, false);
            Ok(())
        })
    }
}
