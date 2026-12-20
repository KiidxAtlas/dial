//! Local recovery points. Never put deleted content in a project's working tree. The only
//! values sent to the UI are a revision token and version summaries, not saved code or paths.
use super::{
    Item, MAX_ITEMS, MAX_STATE, Store, TypeDef, changed, normalize, write_atomic, write_def_in,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use tauri::{AppHandle, State};

#[cfg(test)]
mod tests;

const KEEP: usize = 20;
const BUDGET: u64 = 64 * 1024 * 1024;
const UNAVAILABLE: &str = "Cannot access Type history. Check available storage and permissions.";
const DAMAGED: &str = "This version is damaged. Choose a different version.";
const STALE: &str = "The Type or its history changed. Reopen History before restoring.";

#[derive(Serialize, Deserialize)]
struct Snapshot {
    def: TypeDef,
    html: String,
    items: Vec<Item>,
    state: Value,
}

#[derive(Serialize)]
pub struct History {
    revision: String,
    versions: Vec<Version>,
}

#[derive(Serialize)]
struct Version {
    key: String,
    at: i64,
    before: String,
    count: usize,
    sequence: u64,
    #[serde(skip)]
    bytes: u64,
}

// Keep the index in file names: listing and pruning need no large reads or second commit.
fn versions(dir: &Path) -> Result<Vec<Version>, String> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(vec![]),
        Err(_) => return Err(UNAVAILABLE.into()),
    };
    let mut out = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|_| UNAVAILABLE)?;
        let Ok(key) = entry.file_name().into_string() else {
            continue;
        };
        let parts: Vec<_> = key.split('.').collect();
        let [seq, at, before, count, hash, "json"] = parts.as_slice() else {
            continue;
        };
        let (Ok(sequence), Ok(at), Ok(count)) = (seq.parse(), at.parse(), count.parse()) else {
            continue;
        };
        if !matches!(*before, "design" | "items" | "state" | "restore")
            || hash.len() != 64
            || !hash.bytes().all(|c| c.is_ascii_hexdigit())
            || !entry.file_type().map_err(|_| UNAVAILABLE)?.is_file()
        {
            continue;
        }
        out.push(Version {
            sequence,
            at,
            before: before.to_string(),
            count,
            key,
            bytes: entry.metadata().map_err(|_| UNAVAILABLE)?.len(),
        });
    }
    out.sort_unstable_by_key(|v| std::cmp::Reverse(v.sequence));
    Ok(out)
}

fn digest(bytes: &[u8]) -> String {
    dial_core::hex(&Sha256::digest(bytes))
}

impl Snapshot {
    fn bytes(&self) -> Result<Vec<u8>, String> {
        serde_json::to_vec(self).map_err(|_| UNAVAILABLE.into())
    }

    // A project can contain a copy with exactly the same id and content.
    fn revision(&self, dir: &Path) -> Result<String, String> {
        let mut hash = Sha256::new();
        hash.update(dir.as_os_str().as_encoded_bytes());
        hash.update(self.bytes()?);
        Ok(dial_core::hex(&hash.finalize()))
    }

    fn save(&self, dir: &Path, before: &str) -> Result<(), String> {
        let bytes = self.bytes()?;
        let old = versions(dir)?;
        let seq = old
            .first()
            .map_or(0, |v| v.sequence)
            .checked_add(1)
            .ok_or(UNAVAILABLE)?;
        let at = crate::time::now();
        let key = format!(
            "{seq}.{at}.{before}.{}.{}.json",
            self.items.len(),
            digest(&bytes)
        );
        write_atomic(&dir.join(key), &bytes).map_err(|_| UNAVAILABLE)?;
        // Never evict the new recovery point, even for a legacy collection over budget.
        let mut used = bytes.len() as u64;
        for (i, version) in old.iter().enumerate() {
            used = used.saturating_add(version.bytes);
            if i + 1 >= KEEP || used > BUDGET {
                fs::remove_file(dir.join(&version.key)).map_err(|_| UNAVAILABLE)?;
            }
        }
        Ok(())
    }

    fn apply(&self, dir: &Path) -> Result<(), String> {
        let items = serde_json::to_vec_pretty(&self.items).map_err(|_| DAMAGED)?;
        let state = serde_json::to_vec(&self.state).map_err(|_| DAMAGED)?;
        write_atomic(&dir.join("items.json"), &items)?;
        write_atomic(&dir.join("state.json"), &state)?;
        write_def_in(dir, &self.def)
    }
}

impl Store {
    fn history_dir(&self, id: &str) -> Result<PathBuf, String> {
        let root = self
            .root
            .as_ref()
            .ok_or("Type history requires an app folder")?;
        let key = digest(self.dir(id)?.as_os_str().as_encoded_bytes());
        Ok(root.join(".history").join(key))
    }

    pub(super) fn clear_history(&self, id: &str) -> Result<(), String> {
        if self.root.is_some() {
            match fs::remove_dir_all(self.history_dir(id)?) {
                Err(e) if e.kind() != ErrorKind::NotFound => return Err(UNAVAILABLE.into()),
                _ => {}
            }
        }
        Ok(())
    }

    // Caller holds the Store guard. A read failure is not an empty recovery point.
    fn snapshot(&self, id: &str) -> Result<Snapshot, String> {
        let mut def = self.read_def(id).map_err(|_| UNAVAILABLE)?;
        if def.id != id {
            return Err("The Type id does not match its folder".into());
        }
        def.sessions.clear();
        let html = std::mem::take(&mut def.html);
        let mut items = self.read_items(id).map_err(|_| UNAVAILABLE)?;
        for source in items.iter_mut().filter_map(|i| i.source.as_mut()) {
            source.session_id = None;
            source.workspace = None;
        }
        let state = match fs::read(self.dir(id)?.join("state.json")) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| "The Type state is damaged")?,
            Err(e) if e.kind() == ErrorKind::NotFound => Value::Object(Default::default()),
            Err(_) => return Err(UNAVAILABLE.into()),
        };
        Ok(Snapshot {
            def,
            html,
            items,
            state,
        })
    }

    pub(super) fn checkpoint(&self, id: &str, before: &str) -> Result<(), String> {
        // Project-only installations without a home directory have no private storage.
        if self.root.is_some() {
            self.snapshot(id)?.save(&self.history_dir(id)?, before)?;
        }
        Ok(())
    }

    fn history(&self, id: &str) -> Result<History, String> {
        let _guard = self.guard();
        let dir = self.history_dir(id)?;
        Ok(History {
            revision: self.snapshot(id)?.revision(&dir)?,
            versions: versions(&dir)?,
        })
    }

    fn restore(&self, id: &str, revision: &str, key: &str) -> Result<(), String> {
        let _guard = self.guard();
        let dir = self.history_dir(id)?;
        let mut current = self.snapshot(id)?;
        if current.revision(&dir)? != revision {
            return Err(STALE.into());
        }
        // Resolve a listed entry, never a path supplied by the renderer.
        let version = versions(&dir)?
            .into_iter()
            .find(|v| v.key == key)
            .ok_or(STALE)?;
        let bytes = fs::read(dir.join(&version.key)).map_err(|_| DAMAGED)?;
        if !key.ends_with(&format!(".{}.json", digest(&bytes))) {
            return Err(DAMAGED.into());
        }
        let mut target: Snapshot = serde_json::from_slice(&bytes).map_err(|_| DAMAGED)?;
        if target.def.id != id
            || target.def.created != current.def.created
            || target.items.len() > MAX_ITEMS
            || target.items.len() != version.count
            || serde_json::to_vec(&target.state)
                .map_err(|_| DAMAGED)?
                .len()
                > MAX_STATE
        {
            return Err(DAMAGED.into());
        }
        target.def.html = std::mem::take(&mut target.html);
        target.def = normalize(target.def, crate::time::now()).map_err(|_| DAMAGED)?;
        // Conversation links belong to the present, including on recovery after an I/O failure.
        let live = self.read_def(id).map_err(|_| UNAVAILABLE)?;
        let items = self.read_items(id).map_err(|_| UNAVAILABLE)?;
        let sources: std::collections::HashMap<_, _> = items
            .iter()
            .filter_map(|i| Some((&i.id, i.source.as_ref()?)))
            .collect();
        current.save(&dir, "restore")?;
        current.def = live;
        target.def.sessions.clone_from(&current.def.sessions);
        for item in &mut target.items {
            if let Some(source) = &mut item.source {
                let live = sources.get(&item.id);
                source.session_id = live.and_then(|s| s.session_id.clone());
                source.workspace = live.and_then(|s| s.workspace.clone());
            }
        }
        current.items = items;
        let dest = self.dir(id)?;
        if target.apply(&dest).is_err() {
            if current.apply(&dest).is_err() {
                return Err(
                    "Restore interrupted. Reopen History and recover the version before restore."
                        .into(),
                );
            }
            return Err("Restore failed. Your previous version was recovered.".into());
        }
        Ok(())
    }
}

#[tauri::command]
pub fn type_history(
    webview: tauri::Webview,
    store: State<'_, Store>,
    id: String,
) -> Result<History, String> {
    crate::app::main_only(&webview, "list Type history")?;
    store.history(&id)
}

#[tauri::command]
pub fn type_restore(
    webview: tauri::Webview,
    app: AppHandle,
    store: State<'_, Store>,
    id: String,
    revision: String,
    key: String,
) -> Result<(), String> {
    crate::app::main_only(&webview, "restore a Type version")?;
    store.restore(&id, &revision, &key)?;
    changed(&app, Some(&id));
    Ok(())
}
