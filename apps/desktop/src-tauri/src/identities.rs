//! Identities: named, reusable agent personas that can be created, configured, and switched
//! into any session at any time across all projects.
//!
//! Each Identity lives in `<app_dir>/identities/<id>/`:
//! - `identity.json`: metadata, file manifest, link manifest, documentation manifest
//! - `agents.md`: alignment & behavioral rules for the agent
//! - `files/`: attached resource files (PDFs, markdown, specs, code, etc.), mounted read-only
//!   by the engine during turns so `read` can decode PDFs and large files on demand
//! - `links/`: fetched & internalized site snapshots (`<link_id>.md`)
//! - `docs/`: stack & project documentation entries (`<doc_id>.md`)

use crate::types::{valid_color, valid_id};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use tauri::{AppHandle, Emitter};

mod actions;
mod address;
pub(crate) use address::address_voice;
pub(crate) mod agent;
mod commands;
pub mod fetch;
mod selection;
#[cfg(test)]
mod tests;

pub use actions::{ActionDraft, ActionRun, IdentityAction};
pub use commands::*;
pub use selection::Preferences;

pub const VERSION: u32 = 1;
/// Event emitted whenever the Identity list or an Identity's contents change.
pub const CHANGED: &str = "identities-changed";

const MAX_IDENTITIES: usize = 100;
const MAX_FILES: usize = 32;
const MAX_LINKS: usize = 32;
const MAX_DOCS: usize = 32;
const MAX_ACTIONS: usize = 32;
const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_AGENTS_MD_BYTES: usize = 64 * 1024;
const MAX_DOC_BYTES: usize = 128 * 1024;
const MAX_LINK_CONTENT_BYTES: usize = 128 * 1024;
const MAX_IDENTITY_JSON_BYTES: u64 = 1024 * 1024;
const MAX_ARCHIVE_ENTRIES: usize = 512;
const MAX_TEXT_EXCERPT_FILE_BYTES: u64 = 8 * 1024;
const MAX_INLINE_EXCERPT_BYTES: usize = 4 * 1024;
const MAX_RPC_ITEM_BYTES: usize = 24 * 1024;
const MAX_RPC_TOTAL_BYTES: usize = 200 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct IdentityFile {
    pub id: String,
    pub name: String,
    pub stored_name: String,
    pub kind: String,
    pub size: u64,
    pub note: String,
    pub added: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct IdentityLink {
    pub id: String,
    pub url: String,
    pub title: String,
    pub usage: String,
    pub fetched_at: Option<i64>,
    pub fetch_error: Option<String>,
    pub content_bytes: usize,
    pub added: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct IdentityDoc {
    pub id: String,
    pub title: String,
    pub topic: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub updated: i64,
    pub content_bytes: usize,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct IdentityDef {
    pub version: u32,
    pub id: String,
    pub name: String,
    /// Optional name for typed/voice addressing; `name` remains the display title.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub address_name: Option<String>,
    pub description: String,
    pub icon: String,
    pub accent: String,
    pub created: i64,
    pub updated: i64,
    pub changed_by_agent: bool,
    pub files: Vec<IdentityFile>,
    pub links: Vec<IdentityLink>,
    pub docs: Vec<IdentityDoc>,
    pub actions: Vec<IdentityAction>,
    /// Workspace root this Identity is listed in; empty lists it in every project.
    pub project: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IdentitySummary {
    pub id: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub address_name: Option<String>,
    pub description: String,
    pub icon: String,
    pub accent: String,
    pub updated: i64,
    pub changed_by_agent: bool,
    pub has_agents_md: bool,
    pub file_count: usize,
    pub link_count: usize,
    pub doc_count: usize,
    pub project: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IdentityLinkFull {
    #[serde(flatten)]
    pub meta: IdentityLink,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IdentityDocFull {
    #[serde(flatten)]
    pub meta: IdentityDoc,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IdentityFull {
    pub def: IdentityDef,
    pub agents_md: String,
    pub links: Vec<IdentityLinkFull>,
    pub docs: Vec<IdentityDocFull>,
    pub resources_dir: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MetaPatch {
    pub name: Option<String>,
    /// An empty string clears the address name and falls back to the title.
    pub address_name: Option<String>,
    pub description: Option<String>,
    pub icon: Option<String>,
    pub accent: Option<String>,
    pub agents_md: Option<String>,
    /// Workspace root to list the Identity in only; an empty string lists it everywhere.
    pub project: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LinkPatch {
    pub url: Option<String>,
    pub title: Option<String>,
    pub usage: Option<String>,
    pub content: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DocPatch {
    pub title: Option<String>,
    pub topic: Option<String>,
    pub enabled: Option<bool>,
    pub content: Option<String>,
}

pub fn changed<R: tauri::Runtime>(app: &AppHandle<R>, id: Option<&str>) {
    let _ = app.emit(CHANGED, id);
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn clip(text: &str, max: usize) -> String {
    dial_core::text::truncate_bytes(text.trim(), max).to_owned()
}

fn clip_raw(text: &str, max: usize) -> String {
    dial_core::text::truncate_bytes(text, max).to_owned()
}

fn slug_id(name: &str) -> String {
    let mut out = String::new();
    for ch in name.trim().chars().flat_map(char::to_lowercase) {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let out = out.trim_matches('-');
    let clipped = clip(out, 48).trim_end_matches('-').to_owned();
    if clipped.is_empty() {
        "identity".to_owned()
    } else {
        clipped
    }
}

fn short_id(seed: &str, now: i64) -> String {
    let mut hasher = Sha256::new();
    hasher.update(seed.as_bytes());
    hasher.update(now.to_le_bytes());
    dial_core::hex(&hasher.finalize()[..6])
}

fn sanitize_filename(name: &str) -> String {
    let leaf = name.rsplit(['/', '\\']).next().unwrap_or("");
    let clean = |s: &str, max: usize| -> String {
        s.chars()
            .take(max)
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                    c
                } else {
                    '_'
                }
            })
            .collect()
    };
    let (stem, ext) = leaf.rsplit_once('.').unwrap_or((leaf, ""));
    let stem = clean(stem, 48).trim_matches('.').to_owned();
    let ext = clean(ext, 16).trim_matches('.').to_owned();
    match (stem.is_empty(), ext.is_empty()) {
        (true, true) => "file".to_owned(),
        (true, false) => format!("file.{ext}"),
        (false, true) => stem,
        (false, false) => format!("{stem}.{ext}"),
    }
}

fn file_kind(name: &str) -> String {
    let ext = Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    if ext.is_empty() {
        "file".to_owned()
    } else {
        clip(&ext, 24)
    }
}

fn is_inline_text_kind(kind: &str) -> bool {
    matches!(
        kind,
        "md" | "markdown"
            | "txt"
            | "json"
            | "toml"
            | "yaml"
            | "yml"
            | "xml"
            | "csv"
            | "tsv"
            | "rs"
            | "ts"
            | "tsx"
            | "js"
            | "jsx"
            | "vue"
            | "py"
            | "go"
            | "java"
            | "kt"
            | "swift"
            | "c"
            | "h"
            | "cpp"
            | "hpp"
            | "css"
            | "scss"
            | "html"
            | "sql"
            | "sh"
            | "bash"
            | "zsh"
    )
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    dial_core::platform::atomic::write_durable(path, bytes)
        .map_err(|err| format!("Could not save file: {err}"))
}

pub struct Store {
    root: Option<PathBuf>,
    lock: Arc<Mutex<()>>,
    agent: bool,
}

impl Store {
    pub fn new(root: Option<PathBuf>) -> Self {
        Self {
            root,
            lock: Arc::default(),
            agent: false,
        }
    }

    pub fn for_home(home: Option<&Path>) -> Self {
        Self::new(crate::launcher::app_dir(home).map(|dir| dir.join("identities")))
    }

    fn guard(&self) -> MutexGuard<'_, ()> {
        self.lock.lock().unwrap_or_else(PoisonError::into_inner)
    }

    // Desktop project windows can be separate processes. Serialize the full read/modify/write
    // of identity.json so an unrelated edit can't restore a one-time date another window claimed.
    fn lock_defs(&self) -> Result<File, String> {
        let root = self.root_dir()?;
        fs::create_dir_all(root).map_err(|e| format!("Could not create identities folder: {e}"))?;
        let lock = File::options()
            .create(true)
            .write(true)
            .truncate(false)
            .open(root.join(".identities.lock"))
            .map_err(|e| format!("Could not open the Identity definitions lock: {e}"))?;
        lock.lock()
            .map_err(|e| format!("Could not lock Identity definitions: {e}"))?;
        Ok(lock)
    }

    fn guard_edit(&self) -> Result<(MutexGuard<'_, ()>, File), String> {
        let guard = self.guard();
        Ok((guard, self.lock_defs()?))
    }

    fn root_dir(&self) -> Result<&Path, String> {
        self.root
            .as_deref()
            .ok_or_else(|| "Identity storage folder is unavailable".to_owned())
    }

    fn identity_dir(&self, id: &str) -> Result<PathBuf, String> {
        if !valid_id(id) {
            return Err("Invalid identity id".into());
        }
        Ok(self.root_dir()?.join(id))
    }

    fn read_def(dir: &Path) -> Result<IdentityDef, String> {
        let raw = fs::read(dir.join("identity.json"))
            .map_err(|e| format!("Could not read identity: {e}"))?;
        let mut def: IdentityDef = serde_json::from_slice(&raw)
            .map_err(|e| format!("Could not parse identity metadata: {e}"))?;
        def.version = VERSION;
        if def.icon.trim().is_empty() {
            def.icon = "◈".into();
        }
        Ok(def)
    }

    fn write_def(&self, dir: &Path, def: &mut IdentityDef) -> Result<(), String> {
        def.changed_by_agent = self.agent;
        Self::persist_def(dir, def)
    }

    fn persist_def(dir: &Path, def: &IdentityDef) -> Result<(), String> {
        let bytes = serde_json::to_vec_pretty(def).map_err(|e| e.to_string())?;
        write_atomic(&dir.join("identity.json"), &bytes)
    }

    fn read_optional_text(path: &Path) -> String {
        fs::read_to_string(path).unwrap_or_default()
    }

    fn read_full_unlocked(&self, id: &str) -> Result<IdentityFull, String> {
        let dir = self.identity_dir(id)?;
        let def = Self::read_def(&dir)?;
        let agents_md = Self::read_optional_text(&dir.join("agents.md"));
        let links = def
            .links
            .iter()
            .cloned()
            .map(|meta| {
                let content =
                    Self::read_optional_text(&dir.join("links").join(format!("{}.md", meta.id)));
                IdentityLinkFull { meta, content }
            })
            .collect();
        let docs = def
            .docs
            .iter()
            .cloned()
            .map(|meta| {
                let content =
                    Self::read_optional_text(&dir.join("docs").join(format!("{}.md", meta.id)));
                IdentityDocFull { meta, content }
            })
            .collect();
        let canonical = dir.canonicalize().unwrap_or(dir);
        Ok(IdentityFull {
            def,
            agents_md,
            links,
            docs,
            resources_dir: canonical.to_string_lossy().into_owned(),
        })
    }

    pub fn list(&self) -> Result<Vec<IdentitySummary>, String> {
        let _guard = self.guard();
        let root = self.root_dir()?;
        if !root.exists() {
            return Ok(Vec::new());
        }
        let mut summaries = Vec::new();
        let entries = fs::read_dir(root).map_err(|e| format!("Could not list identities: {e}"))?;
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() || !path.join("identity.json").is_file() {
                continue;
            }
            let Ok(def) = Self::read_def(&path) else {
                continue;
            };
            let has_agents_md = fs::read_to_string(path.join("agents.md"))
                .map(|text| !text.trim().is_empty())
                .unwrap_or(false);
            summaries.push(IdentitySummary {
                id: def.id,
                name: def.name,
                address_name: def.address_name,
                description: def.description,
                icon: def.icon,
                accent: def.accent,
                updated: def.updated,
                changed_by_agent: def.changed_by_agent,
                has_agents_md,
                file_count: def.files.len(),
                link_count: def.links.len(),
                doc_count: def.docs.len(),
                project: def.project,
            });
        }
        summaries.sort_by(|a, b| {
            b.updated
                .cmp(&a.updated)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        Ok(summaries)
    }

    pub fn get(&self, id: &str) -> Result<IdentityFull, String> {
        let _guard = self.guard();
        self.read_full_unlocked(id)
    }

    fn allocate_id(&self, base: &str) -> Result<String, String> {
        let root = self.root_dir()?;
        let slug = slug_id(base);
        if !root.join(&slug).exists() {
            return Ok(slug);
        }
        for n in 2..=999 {
            let candidate = format!("{slug}-{n}");
            if !root.join(&candidate).exists() {
                return Ok(candidate);
            }
        }
        Err("Too many identities with that name".into())
    }

    pub fn create(
        &self,
        name: &str,
        description: Option<&str>,
        icon: Option<&str>,
        accent: Option<&str>,
    ) -> Result<IdentityFull, String> {
        let _guard = self.guard_edit()?;
        let root = self.root_dir()?;
        let existing_count = fs::read_dir(root)
            .map(|it| {
                it.flatten()
                    .filter(|e| e.path().join("identity.json").is_file())
                    .count()
            })
            .unwrap_or(0);
        if existing_count >= MAX_IDENTITIES {
            return Err(format!(
                "You can create at most {MAX_IDENTITIES} identities"
            ));
        }
        let name = clip(name, 80);
        if name.is_empty() {
            return Err("An identity needs a name".into());
        }
        let id = self.allocate_id(&name)?;
        let now = now_ms();
        let icon = icon
            .map(|s| s.trim().chars().take(4).collect::<String>())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "◈".to_owned());
        let accent = accent
            .map(str::trim)
            .filter(|s| valid_color(s))
            .unwrap_or("")
            .to_owned();
        let mut def = IdentityDef {
            version: VERSION,
            id: id.clone(),
            name,
            address_name: None,
            description: description.map(|d| clip(d, 400)).unwrap_or_default(),
            icon,
            accent,
            created: now,
            updated: now,
            changed_by_agent: false,
            files: Vec::new(),
            links: Vec::new(),
            docs: Vec::new(),
            actions: Vec::new(),
            project: String::new(),
        };
        let dir = root.join(&id);
        fs::create_dir_all(dir.join("files")).map_err(|e| e.to_string())?;
        fs::create_dir_all(dir.join("links")).map_err(|e| e.to_string())?;
        fs::create_dir_all(dir.join("docs")).map_err(|e| e.to_string())?;
        self.write_def(&dir, &mut def)?;
        self.read_full_unlocked(&id)
    }

    pub fn duplicate(&self, id: &str) -> Result<IdentityFull, String> {
        let _guard = self.guard_edit()?;
        let source_dir = self.identity_dir(id)?;
        let mut def = Self::read_def(&source_dir)?;
        let new_name = clip(&format!("{} Copy", def.name), 80);
        let new_id = self.allocate_id(&new_name)?;
        let now = now_ms();
        def.id = new_id.clone();
        def.name = new_name;
        // Give the copy its own address rather than making the original name ambiguous.
        def.address_name = None;
        def.created = now;
        def.updated = now;
        for action in &mut def.actions {
            action.on_load = false;
            action.every_minutes = None;
            action.scheduled_at = None;
        }
        let dest_dir = self.root_dir()?.join(&new_id);
        fs::create_dir_all(dest_dir.join("files")).map_err(|e| e.to_string())?;
        fs::create_dir_all(dest_dir.join("links")).map_err(|e| e.to_string())?;
        fs::create_dir_all(dest_dir.join("docs")).map_err(|e| e.to_string())?;
        if source_dir.join("agents.md").is_file() {
            let _ = fs::copy(source_dir.join("agents.md"), dest_dir.join("agents.md"));
        }
        for sub in ["files", "links", "docs"] {
            let src_sub = source_dir.join(sub);
            let dst_sub = dest_dir.join(sub);
            if let Ok(entries) = fs::read_dir(&src_sub) {
                for entry in entries.flatten() {
                    if entry.path().is_file() {
                        let _ = fs::copy(entry.path(), dst_sub.join(entry.file_name()));
                    }
                }
            }
        }
        self.write_def(&dest_dir, &mut def)?;
        self.read_full_unlocked(&new_id)
    }

    fn export_zip(&self, id: &str, path: &Path) -> Result<(), String> {
        let _guard = self.guard_edit()?;
        let dir = self.identity_dir(id)?;
        if !dir.symlink_metadata().is_ok_and(|meta| meta.is_dir()) {
            return Err("Identity directory is unavailable".into());
        }
        let mut def = Self::read_def(&dir)?;
        def.project.clear();
        def.changed_by_agent = false;
        let parent = path.parent().ok_or("Choose a ZIP file")?;
        let mut temp = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
        write_archive(&dir, &def, temp.as_file_mut()).map_err(|e| e.to_string())?;
        temp.persist(path).map_err(|e| e.error.to_string())?;
        Ok(())
    }

    pub fn import_zip(&self, path: &Path) -> Result<IdentityFull, String> {
        let _guard = self.guard_edit()?;
        let root = self.root_dir()?;
        let existing_count = fs::read_dir(root)
            .map(|it| {
                it.flatten()
                    .filter(|e| e.path().join("identity.json").is_file())
                    .count()
            })
            .unwrap_or(0);
        if existing_count >= MAX_IDENTITIES {
            return Err(format!(
                "You can create at most {MAX_IDENTITIES} identities"
            ));
        }
        let file =
            File::open(path).map_err(|e| format!("Could not open {}: {e}", path.display()))?;
        let meta = file.metadata().map_err(|e| e.to_string())?;
        if !meta.is_file() {
            return Err("Selected path is not a regular file".into());
        }
        let mut archive =
            zip::ZipArchive::new(file).map_err(|e| format!("Could not read ZIP archive: {e}"))?;
        if archive.len() > MAX_ARCHIVE_ENTRIES {
            return Err("Identity archive contains too many entries".into());
        }

        let prefix = find_archive_prefix(&mut archive)?;
        let raw_json = read_zip_bounded(
            &mut archive,
            &format!("{prefix}identity.json"),
            MAX_IDENTITY_JSON_BYTES,
            "identity.json",
        )?;
        let source_def: IdentityDef = serde_json::from_slice(&raw_json)
            .map_err(|e| format!("Could not parse identity.json: {e}"))?;
        if source_def.version == 0 || source_def.version > VERSION {
            return Err(format!(
                "Unsupported Identity archive version ({})",
                source_def.version
            ));
        }
        let name = clip(&source_def.name, 80);
        if name.is_empty() {
            return Err("The Identity archive is missing a name".into());
        }
        if source_def.files.len() > MAX_FILES {
            return Err(format!("An identity can hold at most {MAX_FILES} files"));
        }
        if source_def.links.len() > MAX_LINKS {
            return Err(format!("An identity can hold at most {MAX_LINKS} links"));
        }
        if source_def.docs.len() > MAX_DOCS {
            return Err(format!(
                "An identity can hold at most {MAX_DOCS} documentation entries"
            ));
        }
        if source_def.actions.len() > MAX_ACTIONS {
            return Err(format!(
                "An Identity can have at most {MAX_ACTIONS} actions"
            ));
        }

        let id = self.allocate_id(&name)?;
        let now = now_ms();
        let stage = tempfile::TempDir::new_in(root)
            .map_err(|e| format!("Could not prepare Identity folder: {e}"))?;
        let stage_dir = stage.path();
        fs::create_dir_all(stage_dir.join("files")).map_err(|e| e.to_string())?;
        fs::create_dir_all(stage_dir.join("links")).map_err(|e| e.to_string())?;
        fs::create_dir_all(stage_dir.join("docs")).map_err(|e| e.to_string())?;

        if let Some(agents_bytes) = read_zip_optional_bounded(
            &mut archive,
            &format!("{prefix}agents.md"),
            MAX_AGENTS_MD_BYTES as u64,
            "agents.md",
        )? {
            let text = String::from_utf8(agents_bytes)
                .map_err(|_| "agents.md in archive is not valid UTF-8".to_owned())?;
            if !text.trim().is_empty() {
                write_atomic(&stage_dir.join("agents.md"), text.as_bytes())?;
            }
        }

        let mut files = Vec::with_capacity(source_def.files.len());
        for (idx, file_meta) in source_def.files.iter().enumerate() {
            if !valid_resource_name(&file_meta.stored_name) {
                return Err("Invalid file name in Identity archive".into());
            }
            let orig_name = if file_meta.name.trim().is_empty() {
                "file".to_owned()
            } else {
                clip(&file_meta.name, 200)
            };
            let file_id = short_id(&format!("{orig_name}-{idx}"), now);
            let stored_name = format!("{file_id}-{}", sanitize_filename(&orig_name));
            let entry_name = format!("{prefix}files/{}", file_meta.stored_name);
            let mut entry = archive
                .by_name(&entry_name)
                .map_err(|_| format!("Missing file resource in archive: {}", file_meta.name))?;
            let dest = stage_dir.join("files").join(&stored_name);
            let mut out =
                File::create_new(&dest).map_err(|e| format!("Could not save file: {e}"))?;
            let copied = io::copy(&mut (&mut entry).take(MAX_FILE_BYTES + 1), &mut out)
                .map_err(|e| format!("Could not extract {}: {e}", file_meta.name))?;
            if copied > MAX_FILE_BYTES {
                return Err("Files are limited to 64 MiB each".into());
            }
            files.push(IdentityFile {
                id: file_id,
                kind: file_kind(&orig_name),
                name: orig_name,
                stored_name,
                size: copied,
                note: clip(&file_meta.note, 800),
                added: now,
            });
        }

        let mut docs = Vec::with_capacity(source_def.docs.len());
        for (idx, doc_meta) in source_def.docs.iter().enumerate() {
            if !valid_resource_name(&doc_meta.id) {
                return Err("Invalid documentation id in Identity archive".into());
            }
            let title = {
                let t = clip(&doc_meta.title, 200);
                if t.is_empty() {
                    "Documentation".to_owned()
                } else {
                    t
                }
            };
            let entry_name = format!("{prefix}docs/{}.md", doc_meta.id);
            let raw = read_zip_bounded(&mut archive, &entry_name, MAX_DOC_BYTES as u64, &title)?;
            let text = String::from_utf8(raw)
                .map_err(|_| format!("Documentation '{title}' in archive is not valid UTF-8"))?;
            let doc_id = short_id(&format!("{title}-{idx}"), now);
            write_atomic(
                &stage_dir.join("docs").join(format!("{doc_id}.md")),
                text.as_bytes(),
            )?;
            docs.push(IdentityDoc {
                id: doc_id,
                title,
                topic: clip(&doc_meta.topic, 100),
                enabled: doc_meta.enabled,
                updated: now,
                content_bytes: text.len(),
            });
        }

        let mut links = Vec::with_capacity(source_def.links.len());
        for (idx, link_meta) in source_def.links.iter().enumerate() {
            let url = fetch::normalize_url(&link_meta.url)?;
            let link_id = short_id(&format!("{url}-{idx}"), now);
            let (content_bytes, fetched_at, fetch_error) = if link_meta.content_bytes > 0 {
                if !valid_resource_name(&link_meta.id) {
                    return Err("Invalid link id in Identity archive".into());
                }
                let entry_name = format!("{prefix}links/{}.md", link_meta.id);
                let raw = read_zip_bounded(
                    &mut archive,
                    &entry_name,
                    MAX_LINK_CONTENT_BYTES as u64,
                    &url,
                )?;
                let text = String::from_utf8(raw)
                    .map_err(|_| format!("Link snapshot for '{url}' is not valid UTF-8"))?;
                write_atomic(
                    &stage_dir.join("links").join(format!("{link_id}.md")),
                    text.as_bytes(),
                )?;
                (text.len(), link_meta.fetched_at.or(Some(now)), None)
            } else {
                (
                    0,
                    link_meta.fetched_at,
                    link_meta.fetch_error.as_deref().map(|e| clip(e, 400)),
                )
            };
            links.push(IdentityLink {
                id: link_id,
                url,
                title: clip(&link_meta.title, 200),
                usage: clip(&link_meta.usage, 800),
                fetched_at,
                fetch_error,
                content_bytes,
                added: now,
            });
        }

        let mut actions = Vec::with_capacity(source_def.actions.len());
        for action in &source_def.actions {
            let action_name = action.name.trim();
            let prompt = action.prompt.trim();
            if action_name.is_empty() || action_name.chars().count() > 80 {
                return Err("Invalid action name in Identity archive".into());
            }
            if prompt.is_empty() || prompt.len() > 16 * 1024 {
                return Err("Invalid action prompt in Identity archive".into());
            }
            let revision = format!("{:032x}", rand::random::<u128>());
            actions.push(IdentityAction {
                id: revision.clone(),
                revision,
                name: action_name.to_owned(),
                prompt: prompt.to_owned(),
                on_load: false,
                every_minutes: None,
                scheduled_at: None,
            });
        }

        let address_name = source_def
            .address_name
            .as_deref()
            .map(|s| clip(s, 80))
            .filter(|s| !s.is_empty());
        let icon = {
            let ic: String = source_def.icon.trim().chars().take(4).collect();
            if ic.is_empty() { "◈".to_owned() } else { ic }
        };
        let accent = {
            let trimmed = source_def.accent.trim();
            if valid_color(trimmed) {
                trimmed.to_owned()
            } else {
                String::new()
            }
        };
        let mut def = IdentityDef {
            version: VERSION,
            id: id.clone(),
            name,
            address_name,
            description: clip(&source_def.description, 400),
            icon,
            accent,
            created: now,
            updated: now,
            changed_by_agent: false,
            files,
            links,
            docs,
            actions,
            project: String::new(),
        };
        self.write_def(stage_dir, &mut def)?;

        let dest_dir = root.join(&id);
        let staged_path = stage.keep();
        if let Err(err) = fs::rename(&staged_path, &dest_dir) {
            let _ = fs::remove_dir_all(&staged_path);
            return Err(format!("Could not finish importing Identity: {err}"));
        }
        self.read_full_unlocked(&id)
    }

    pub fn update_meta(&self, id: &str, patch: MetaPatch) -> Result<IdentityFull, String> {
        let _guard = self.guard_edit()?;
        let dir = self.identity_dir(id)?;
        let mut def = Self::read_def(&dir)?;
        if let Some(name) = patch.name {
            let name = clip(&name, 80);
            if name.is_empty() {
                return Err("An identity needs a name".into());
            }
            def.name = name;
        }
        if let Some(address_name) = patch.address_name {
            let address_name = clip(&address_name, 80);
            def.address_name = (!address_name.is_empty()).then_some(address_name);
        }
        if let Some(description) = patch.description {
            def.description = clip(&description, 400);
        }
        if let Some(icon) = patch.icon {
            let icon: String = icon.trim().chars().take(4).collect();
            def.icon = if icon.is_empty() { "◈".into() } else { icon };
        }
        if let Some(accent) = patch.accent {
            let trimmed = accent.trim();
            def.accent = if valid_color(trimmed) {
                trimmed.to_owned()
            } else {
                String::new()
            };
        }
        if let Some(agents_md) = patch.agents_md {
            let trimmed = clip_raw(&agents_md, MAX_AGENTS_MD_BYTES);
            let path = dir.join("agents.md");
            if trimmed.trim().is_empty() {
                let _ = fs::remove_file(&path);
            } else {
                write_atomic(&path, trimmed.as_bytes())?;
            }
        }
        if let Some(project) = patch.project {
            let project = project.trim();
            if project.len() > 4096 || (!project.is_empty() && !Path::new(project).is_absolute()) {
                return Err("A project must be an absolute folder path".into());
            }
            def.project = project.to_owned();
        }
        def.updated = now_ms();
        self.write_def(&dir, &mut def)?;
        self.read_full_unlocked(id)
    }

    pub fn delete(&self, id: &str) -> Result<(), String> {
        let _guard = self.guard_edit()?;
        let dir = self.identity_dir(id)?;
        if dir.exists() {
            fs::remove_dir_all(&dir).map_err(|e| format!("Could not delete identity: {e}"))?;
        }
        Ok(())
    }

    pub fn import_agents_md(&self, id: &str, source_path: &Path) -> Result<IdentityFull, String> {
        let meta = fs::metadata(source_path)
            .map_err(|e| format!("Could not read {}: {e}", source_path.display()))?;
        if !meta.is_file() {
            return Err("Selected path is not a regular file".into());
        }
        if meta.len() > MAX_AGENTS_MD_BYTES as u64 {
            return Err(format!(
                "AGENTS.md exceeds the {} KiB limit",
                MAX_AGENTS_MD_BYTES / 1024
            ));
        }
        let text = fs::read_to_string(source_path).map_err(|e| {
            format!(
                "Could not read UTF-8 text from {}: {e}",
                source_path.display()
            )
        })?;
        self.update_meta(
            id,
            MetaPatch {
                agents_md: Some(text),
                ..MetaPatch::default()
            },
        )
    }

    pub fn import_file(
        &self,
        id: &str,
        source_path: &Path,
        note: Option<&str>,
    ) -> Result<IdentityFile, String> {
        let _guard = self.guard_edit()?;
        let dir = self.identity_dir(id)?;
        let mut def = Self::read_def(&dir)?;
        if def.files.len() >= MAX_FILES {
            return Err(format!("An identity can hold at most {MAX_FILES} files"));
        }
        let file = File::open(source_path)
            .map_err(|e| format!("Could not open {}: {e}", source_path.display()))?;
        let meta = file.metadata().map_err(|e| e.to_string())?;
        if !meta.is_file() {
            return Err("Selected path is not a regular file".into());
        }
        if meta.len() > MAX_FILE_BYTES {
            return Err("Files are limited to 64 MiB each".into());
        }
        let orig_name = source_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file")
            .to_owned();
        let now = now_ms();
        let file_id = short_id(&format!("{orig_name}-{}", def.files.len()), now);
        let stored_name = format!("{file_id}-{}", sanitize_filename(&orig_name));
        let dest_dir = dir.join("files");
        fs::create_dir_all(&dest_dir).map_err(|e| e.to_string())?;
        let dest = dest_dir.join(&stored_name);
        let mut out = File::create_new(&dest).map_err(|e| format!("Could not save file: {e}"))?;
        let copied = io::copy(&mut file.take(MAX_FILE_BYTES + 1), &mut out)
            .map_err(|e| format!("Could not copy file: {e}"))?;
        if copied > MAX_FILE_BYTES {
            let _ = fs::remove_file(&dest);
            return Err("Files are limited to 64 MiB each".into());
        }
        let entry = IdentityFile {
            id: file_id,
            kind: file_kind(&orig_name),
            name: clip(&orig_name, 200),
            stored_name,
            size: copied,
            note: note.map(|n| clip(n, 800)).unwrap_or_default(),
            added: now,
        };
        def.files.push(entry.clone());
        def.updated = now;
        self.write_def(&dir, &mut def)?;
        Ok(entry)
    }

    pub fn import_file_bytes(
        &self,
        id: &str,
        name: &str,
        bytes: &[u8],
        note: Option<&str>,
    ) -> Result<IdentityFile, String> {
        let _guard = self.guard_edit()?;
        let dir = self.identity_dir(id)?;
        let mut def = Self::read_def(&dir)?;
        if def.files.len() >= MAX_FILES {
            return Err(format!("An identity can hold at most {MAX_FILES} files"));
        }
        if bytes.len() as u64 > MAX_FILE_BYTES {
            return Err("Files are limited to 64 MiB each".into());
        }
        let orig_name = if name.trim().is_empty() {
            "file".to_owned()
        } else {
            clip(name, 200)
        };
        let now = now_ms();
        let file_id = short_id(&format!("{orig_name}-{}", def.files.len()), now);
        let stored_name = format!("{file_id}-{}", sanitize_filename(&orig_name));
        let dest_dir = dir.join("files");
        fs::create_dir_all(&dest_dir).map_err(|e| e.to_string())?;
        let dest = dest_dir.join(&stored_name);
        let mut out = File::create_new(&dest).map_err(|e| format!("Could not save file: {e}"))?;
        out.write_all(bytes)
            .map_err(|e| format!("Could not save file: {e}"))?;
        let entry = IdentityFile {
            id: file_id,
            kind: file_kind(&orig_name),
            name: orig_name,
            stored_name,
            size: bytes.len() as u64,
            note: note.map(|n| clip(n, 800)).unwrap_or_default(),
            added: now,
        };
        def.files.push(entry.clone());
        def.updated = now;
        self.write_def(&dir, &mut def)?;
        Ok(entry)
    }

    pub fn update_file_note(
        &self,
        id: &str,
        file_id: &str,
        note: &str,
    ) -> Result<IdentityFile, String> {
        let _guard = self.guard_edit()?;
        let dir = self.identity_dir(id)?;
        let mut def = Self::read_def(&dir)?;
        let file = def
            .files
            .iter_mut()
            .find(|f| f.id == file_id)
            .ok_or_else(|| "File not found in this identity".to_owned())?;
        file.note = clip(note, 800);
        let updated = file.clone();
        def.updated = now_ms();
        self.write_def(&dir, &mut def)?;
        Ok(updated)
    }

    pub fn remove_file(&self, id: &str, file_id: &str) -> Result<(), String> {
        let _guard = self.guard_edit()?;
        let dir = self.identity_dir(id)?;
        let mut def = Self::read_def(&dir)?;
        let Some(pos) = def.files.iter().position(|f| f.id == file_id) else {
            return Ok(());
        };
        let removed = def.files.remove(pos);
        let _ = fs::remove_file(dir.join("files").join(&removed.stored_name));
        def.updated = now_ms();
        self.write_def(&dir, &mut def)?;
        Ok(())
    }

    pub fn file_path(&self, id: &str, file_id: &str) -> Result<PathBuf, String> {
        let _guard = self.guard();
        let dir = self.identity_dir(id)?;
        let def = Self::read_def(&dir)?;
        let file = def
            .files
            .iter()
            .find(|f| f.id == file_id)
            .ok_or_else(|| "File not found in this identity".to_owned())?;
        let path = dir.join("files").join(&file.stored_name);
        if !path.is_file() {
            return Err("Attached file is missing on disk".into());
        }
        Ok(path)
    }

    pub fn add_link(
        &self,
        id: &str,
        url: &str,
        title: Option<&str>,
        usage: Option<&str>,
    ) -> Result<IdentityLinkFull, String> {
        let _guard = self.guard_edit()?;
        let dir = self.identity_dir(id)?;
        let mut def = Self::read_def(&dir)?;
        if def.links.len() >= MAX_LINKS {
            return Err(format!("An identity can hold at most {MAX_LINKS} links"));
        }
        let url = fetch::normalize_url(url)?;
        let now = now_ms();
        let link_id = short_id(&format!("{url}-{}", def.links.len()), now);
        let meta = IdentityLink {
            id: link_id,
            url,
            title: title.map(|t| clip(t, 200)).unwrap_or_default(),
            usage: usage.map(|u| clip(u, 800)).unwrap_or_default(),
            fetched_at: None,
            fetch_error: None,
            content_bytes: 0,
            added: now,
        };
        def.links.push(meta.clone());
        def.updated = now;
        self.write_def(&dir, &mut def)?;
        Ok(IdentityLinkFull {
            meta,
            content: String::new(),
        })
    }

    pub fn update_link(
        &self,
        id: &str,
        link_id: &str,
        patch: LinkPatch,
    ) -> Result<IdentityLinkFull, String> {
        let _guard = self.guard_edit()?;
        let dir = self.identity_dir(id)?;
        let mut def = Self::read_def(&dir)?;
        let link = def
            .links
            .iter_mut()
            .find(|l| l.id == link_id)
            .ok_or_else(|| "Link not found in this identity".to_owned())?;
        if let Some(url) = patch.url {
            link.url = fetch::normalize_url(&url)?;
        }
        if let Some(title) = patch.title {
            link.title = clip(&title, 200);
        }
        if let Some(usage) = patch.usage {
            link.usage = clip(&usage, 800);
        }
        let content_path = dir.join("links").join(format!("{link_id}.md"));
        let content = if let Some(new_content) = patch.content {
            let bounded = clip_raw(&new_content, MAX_LINK_CONTENT_BYTES);
            if bounded.trim().is_empty() {
                let _ = fs::remove_file(&content_path);
                link.content_bytes = 0;
            } else {
                write_atomic(&content_path, bounded.as_bytes())?;
                link.content_bytes = bounded.len();
                link.fetch_error = None;
                if link.fetched_at.is_none() {
                    link.fetched_at = Some(now_ms());
                }
            }
            bounded
        } else {
            Self::read_optional_text(&content_path)
        };
        let meta = link.clone();
        def.updated = now_ms();
        self.write_def(&dir, &mut def)?;
        Ok(IdentityLinkFull { meta, content })
    }

    pub fn save_link_fetch(
        &self,
        id: &str,
        link_id: &str,
        fetched: Result<fetch::FetchedPage, String>,
    ) -> Result<IdentityLinkFull, String> {
        let _guard = self.guard_edit()?;
        let dir = self.identity_dir(id)?;
        let mut def = Self::read_def(&dir)?;
        let link = def
            .links
            .iter_mut()
            .find(|l| l.id == link_id)
            .ok_or_else(|| "Link not found in this identity".to_owned())?;
        let content_path = dir.join("links").join(format!("{link_id}.md"));
        let content = match fetched {
            Ok(page) => {
                let bounded = clip_raw(&page.content, MAX_LINK_CONTENT_BYTES);
                write_atomic(&content_path, bounded.as_bytes())?;
                if link.title.trim().is_empty()
                    && let Some(title) = page.title
                {
                    link.title = clip(&title, 200);
                }
                link.fetched_at = Some(now_ms());
                link.fetch_error = None;
                link.content_bytes = bounded.len();
                bounded
            }
            Err(error) => {
                link.fetch_error = Some(clip(&error, 400));
                Self::read_optional_text(&content_path)
            }
        };
        let meta = link.clone();
        def.updated = now_ms();
        self.write_def(&dir, &mut def)?;
        Ok(IdentityLinkFull { meta, content })
    }

    pub fn link_url(&self, id: &str, link_id: &str) -> Result<String, String> {
        let _guard = self.guard();
        let dir = self.identity_dir(id)?;
        let def = Self::read_def(&dir)?;
        def.links
            .iter()
            .find(|l| l.id == link_id)
            .map(|l| l.url.clone())
            .ok_or_else(|| "Link not found in this identity".to_owned())
    }

    pub fn remove_link(&self, id: &str, link_id: &str) -> Result<(), String> {
        let _guard = self.guard_edit()?;
        let dir = self.identity_dir(id)?;
        let mut def = Self::read_def(&dir)?;
        let Some(pos) = def.links.iter().position(|l| l.id == link_id) else {
            return Ok(());
        };
        def.links.remove(pos);
        let _ = fs::remove_file(dir.join("links").join(format!("{link_id}.md")));
        def.updated = now_ms();
        self.write_def(&dir, &mut def)?;
        Ok(())
    }

    pub fn add_doc(
        &self,
        id: &str,
        title: &str,
        topic: Option<&str>,
        content: &str,
    ) -> Result<IdentityDocFull, String> {
        let _guard = self.guard_edit()?;
        let dir = self.identity_dir(id)?;
        let mut def = Self::read_def(&dir)?;
        if def.docs.len() >= MAX_DOCS {
            return Err(format!(
                "An identity can hold at most {MAX_DOCS} documentation entries"
            ));
        }
        let title = clip(title, 200);
        if title.is_empty() {
            return Err("Documentation needs a title".into());
        }
        let bounded = clip_raw(content, MAX_DOC_BYTES);
        let now = now_ms();
        let doc_id = short_id(&format!("{title}-{}", def.docs.len()), now);
        write_atomic(
            &dir.join("docs").join(format!("{doc_id}.md")),
            bounded.as_bytes(),
        )?;
        let meta = IdentityDoc {
            id: doc_id,
            title,
            topic: topic.map(|t| clip(t, 100)).unwrap_or_default(),
            enabled: true,
            updated: now,
            content_bytes: bounded.len(),
        };
        def.docs.push(meta.clone());
        def.updated = now;
        self.write_def(&dir, &mut def)?;
        Ok(IdentityDocFull {
            meta,
            content: bounded,
        })
    }

    pub fn import_doc_file(
        &self,
        id: &str,
        source_path: &Path,
        topic: Option<&str>,
    ) -> Result<IdentityDocFull, String> {
        let meta = fs::metadata(source_path)
            .map_err(|e| format!("Could not read {}: {e}", source_path.display()))?;
        if !meta.is_file() {
            return Err("Selected path is not a regular file".into());
        }
        if meta.len() > MAX_DOC_BYTES as u64 {
            return Err(format!(
                "Imported doc exceeds the {} KiB text limit (attach larger files in the Files tab instead)",
                MAX_DOC_BYTES / 1024
            ));
        }
        let content = fs::read_to_string(source_path).map_err(|e| {
            format!(
                "Could not read UTF-8 text from {}: {e}",
                source_path.display()
            )
        })?;
        let title = source_path
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("Documentation");
        self.add_doc(id, title, topic, &content)
    }

    pub fn update_doc(
        &self,
        id: &str,
        doc_id: &str,
        patch: DocPatch,
    ) -> Result<IdentityDocFull, String> {
        let _guard = self.guard_edit()?;
        let dir = self.identity_dir(id)?;
        let mut def = Self::read_def(&dir)?;
        let doc = def
            .docs
            .iter_mut()
            .find(|d| d.id == doc_id)
            .ok_or_else(|| "Documentation entry not found".to_owned())?;
        if let Some(title) = patch.title {
            let title = clip(&title, 200);
            if title.is_empty() {
                return Err("Documentation needs a title".into());
            }
            doc.title = title;
        }
        if let Some(topic) = patch.topic {
            doc.topic = clip(&topic, 100);
        }
        if let Some(enabled) = patch.enabled {
            doc.enabled = enabled;
        }
        let content_path = dir.join("docs").join(format!("{doc_id}.md"));
        let content = if let Some(new_content) = patch.content {
            let bounded = clip_raw(&new_content, MAX_DOC_BYTES);
            write_atomic(&content_path, bounded.as_bytes())?;
            doc.content_bytes = bounded.len();
            bounded
        } else {
            Self::read_optional_text(&content_path)
        };
        let now = now_ms();
        doc.updated = now;
        let meta = doc.clone();
        def.updated = now;
        self.write_def(&dir, &mut def)?;
        Ok(IdentityDocFull { meta, content })
    }

    pub fn remove_doc(&self, id: &str, doc_id: &str) -> Result<(), String> {
        let _guard = self.guard_edit()?;
        let dir = self.identity_dir(id)?;
        let mut def = Self::read_def(&dir)?;
        let Some(pos) = def.docs.iter().position(|d| d.id == doc_id) else {
            return Ok(());
        };
        def.docs.remove(pos);
        let _ = fs::remove_file(dir.join("docs").join(format!("{doc_id}.md")));
        def.updated = now_ms();
        self.write_def(&dir, &mut def)?;
        Ok(())
    }

    /// Build the bounded RPC `identity_context` payload for a turn.
    pub fn build_rpc_context(&self, id: &str) -> Option<crate::engine::IdentityContext> {
        let full = self.get(id).ok()?;
        let base_dir = PathBuf::from(&full.resources_dir);
        let description = bounded_excerpt(&full.def.description, 1024);
        let agents_md = bounded_excerpt(&full.agents_md, MAX_AGENTS_MD_BYTES);
        let remaining_budget = MAX_RPC_TOTAL_BYTES
            - description.as_ref().map_or(0, String::len)
            - agents_md.as_ref().map_or(0, String::len);

        let mut files: Vec<_> = full
            .def
            .files
            .iter()
            .take(MAX_FILES)
            .map(|f| {
                let abs = base_dir.join("files").join(&f.stored_name);
                let excerpt =
                    if is_inline_text_kind(&f.kind) && f.size <= MAX_TEXT_EXCERPT_FILE_BYTES {
                        fs::read_to_string(&abs)
                            .ok()
                            .and_then(|txt| bounded_excerpt(&txt, MAX_INLINE_EXCERPT_BYTES))
                    } else {
                        None
                    };
                crate::engine::IdentityFileRef {
                    name: f.name.clone(),
                    path: abs.to_string_lossy().into_owned(),
                    kind: (!f.kind.is_empty()).then(|| f.kind.clone()),
                    note: (!f.note.trim().is_empty()).then(|| f.note.clone()),
                    excerpt,
                }
            })
            .collect();

        let mut links: Vec<_> = full
            .links
            .iter()
            .take(MAX_LINKS)
            .map(|l| {
                let cache = base_dir.join("links").join(format!("{}.md", l.meta.id));
                let cache_path = cache
                    .is_file()
                    .then(|| cache.to_string_lossy().into_owned());
                let content =
                    bounded_excerpt(&fetch::clean_reference_text(&l.content), MAX_RPC_ITEM_BYTES);
                crate::engine::IdentityLinkRef {
                    url: l.meta.url.clone(),
                    title: (!l.meta.title.trim().is_empty()).then(|| l.meta.title.clone()),
                    usage: (!l.meta.usage.trim().is_empty()).then(|| l.meta.usage.clone()),
                    content,
                    cache_path,
                }
            })
            .collect();

        let mut docs: Vec<_> = full
            .docs
            .iter()
            .filter(|d| d.meta.enabled)
            .take(MAX_DOCS)
            .map(|d| {
                let cache = base_dir.join("docs").join(format!("{}.md", d.meta.id));
                let cache_path = cache
                    .is_file()
                    .then(|| cache.to_string_lossy().into_owned());
                let content = bounded_excerpt(&d.content, MAX_RPC_ITEM_BYTES).unwrap_or_default();
                crate::engine::IdentityDocRef {
                    title: d.meta.title.clone(),
                    topic: (!d.meta.topic.trim().is_empty()).then(|| d.meta.topic.clone()),
                    content,
                    cache_path,
                }
            })
            .collect();

        // Give every nonempty excerpt a share before letting a long source consume the rest.
        // Small excerpts keep their full text and leave their unused share for larger ones.
        let mut excerpts: Vec<_> = files
            .iter_mut()
            .filter_map(|f| f.excerpt.as_mut())
            .chain(links.iter_mut().filter_map(|l| l.content.as_mut()))
            .chain(
                docs.iter_mut()
                    .map(|d| &mut d.content)
                    .filter(|text| !text.is_empty()),
            )
            .collect();
        excerpts.sort_by_key(|text| text.len());
        let count = excerpts.len();
        let mut remaining = remaining_budget;
        for (index, text) in excerpts.into_iter().enumerate() {
            let share = remaining / (count - index);
            if text.len() > share {
                *text = bounded_excerpt(text, share).unwrap_or_default();
            }
            remaining -= text.len();
        }

        Some(crate::engine::IdentityContext {
            id: full.def.id,
            name: full.def.name,
            address_name: full.def.address_name,
            description,
            agents_md,
            resources_dir: Some(full.resources_dir),
            files,
            links,
            docs,
        })
    }

    /// What a turn with this Identity carries, for the answer's "Drew on" row: the same bounded
    /// payload `build_rpc_context` sends, reduced to labels. `in_context` marks text the model
    /// sees on every turn; other files (PDFs, large files) count only once the turn reads `path`.
    pub fn turn_sources(&self, id: &str) -> Option<TurnSources> {
        let rpc = self.build_rpc_context(id)?;
        let full = self.get(id).ok()?;
        let mut sources = Vec::new();
        if rpc.agents_md.is_some() {
            sources.push(TurnSource {
                kind: "agents",
                label: "AGENTS.md".into(),
                path: None,
                in_context: true,
            });
        }
        for f in &rpc.files {
            sources.push(TurnSource {
                kind: "file",
                label: f.name.clone(),
                path: Some(f.path.clone()),
                in_context: f.excerpt.is_some(),
            });
        }
        for l in rpc.links.iter().filter(|l| l.content.is_some()) {
            let bare = l
                .url
                .trim_start_matches("https://")
                .trim_start_matches("http://")
                .trim_end_matches('/');
            sources.push(TurnSource {
                kind: "link",
                label: bare.to_owned(),
                path: l.cache_path.clone(),
                in_context: true,
            });
        }
        for d in rpc.docs.iter().filter(|d| !d.content.trim().is_empty()) {
            sources.push(TurnSource {
                kind: "doc",
                label: d.title.clone(),
                path: d.cache_path.clone(),
                in_context: true,
            });
        }
        Some(TurnSources {
            id: rpc.id,
            name: rpc.name,
            icon: full.def.icon,
            accent: full.def.accent,
            sources,
        })
    }
}

fn valid_resource_name(name: &str) -> bool {
    !name.contains(['/', '\\', ':']) && !matches!(name, "" | "." | "..")
}

fn find_archive_prefix(archive: &mut zip::ZipArchive<File>) -> Result<String, String> {
    if archive.by_name("identity.json").is_ok() {
        return Ok(String::new());
    }
    let mut prefix: Option<String> = None;
    for index in 0..archive.len() {
        let entry = archive
            .by_index(index)
            .map_err(|e| format!("Could not read ZIP archive: {e}"))?;
        let Ok(name) = entry.name() else {
            continue;
        };
        if let Some(folder) = name.strip_suffix("/identity.json")
            && valid_resource_name(folder)
            && folder != "__MACOSX"
        {
            if prefix.is_some() {
                return Err("Archive contains more than one Identity".into());
            }
            prefix = Some(format!("{folder}/"));
        }
    }
    prefix.ok_or_else(|| {
        "This ZIP file is not a Dial Identity archive (missing identity.json)".to_owned()
    })
}

fn read_zip_optional_bounded(
    archive: &mut zip::ZipArchive<File>,
    name: &str,
    limit: u64,
    label: &str,
) -> Result<Option<Vec<u8>>, String> {
    let entry = match archive.by_name(name) {
        Ok(entry) => entry,
        Err(zip::result::ZipError::FileNotFound) => return Ok(None),
        Err(err) => return Err(format!("Could not read {label} from archive: {err}")),
    };
    let mut buf = Vec::new();
    entry
        .take(limit + 1)
        .read_to_end(&mut buf)
        .map_err(|e| format!("Could not read {label} from archive: {e}"))?;
    if buf.len() as u64 > limit {
        return Err(format!("{label} in archive exceeds the size limit"));
    }
    Ok(Some(buf))
}

fn read_zip_bounded(
    archive: &mut zip::ZipArchive<File>,
    name: &str,
    limit: u64,
    label: &str,
) -> Result<Vec<u8>, String> {
    read_zip_optional_bounded(archive, name, limit, label)?
        .ok_or_else(|| format!("Missing {label} in Identity archive"))
}

fn write_archive(dir: &Path, def: &IdentityDef, output: &mut File) -> io::Result<()> {
    use zip::write::SimpleFileOptions;

    let mut zip = zip::ZipWriter::new(output);
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    zip.start_file("identity.json", options)?;
    serde_json::to_writer_pretty(&mut zip, def)?;
    // Only export manifest entries, never orphaned or unrelated files.
    let mut add = |folder: &str, name: &str| -> io::Result<()> {
        if !valid_resource_name(name) {
            return Err(io::Error::other("Invalid Identity resource name"));
        }
        let parent = dir.join(folder.trim_end_matches('/'));
        let source = parent.join(name);
        if !parent.symlink_metadata()?.is_dir() || !source.symlink_metadata()?.is_file() {
            return Err(io::Error::other("Expected a regular Identity resource"));
        }
        let mut input = File::open(source)?;
        zip.start_file(format!("{folder}{name}"), options)?;
        io::copy(&mut input, &mut zip)?;
        Ok(())
    };
    if dir.join("agents.md").try_exists()? {
        add("", "agents.md")?;
    }
    for file in &def.files {
        add("files/", &file.stored_name)?;
    }
    for doc in &def.docs {
        add("docs/", &format!("{}.md", doc.id))?;
    }
    for link in &def.links {
        if link.content_bytes > 0 {
            add("links/", &format!("{}.md", link.id))?;
        }
    }
    zip.finish()?;
    Ok(())
}

fn bounded_excerpt(text: &str, limit: usize) -> Option<String> {
    const MARKER: &str = "\n…[truncated; read full file]";
    let text = text.trim();
    if text.is_empty() || limit == 0 {
        return None;
    }
    if text.len() <= limit {
        return Some(text.to_owned());
    }
    let marker = if limit > MARKER.len() { MARKER } else { "" };
    let end = text.floor_char_boundary(limit - marker.len());
    (end > 0).then(|| format!("{}{marker}", text[..end].trim_end()))
}

impl Store {
    /// Each link's text exactly as the next turn would send it (after cleanup and the shared
    /// excerpt budget), so the editor can show what the model receives.
    pub fn link_excerpts(&self, id: &str) -> Result<Vec<LinkExcerpt>, String> {
        let full = self.get(id)?;
        let rpc = self.build_rpc_context(id).ok_or("Identity not found")?;
        Ok(full
            .links
            .iter()
            .zip(rpc.links)
            .map(|(link, sent)| LinkExcerpt {
                id: link.meta.id.clone(),
                text: sent.content.unwrap_or_default(),
            })
            .collect())
    }
}

/// A link's text as sent to the model (see `Store::link_excerpts`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LinkExcerpt {
    pub id: String,
    pub text: String,
}

/// One Identity resource a turn carried (see `Store::turn_sources`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnSource {
    /// `agents`, `file`, `link` or `doc`.
    pub kind: &'static str,
    pub label: String,
    pub path: Option<String>,
    pub in_context: bool,
}

/// The Identity a turn was sent with and the resources it carried.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnSources {
    pub id: String,
    pub name: String,
    pub icon: String,
    pub accent: String,
    pub sources: Vec<TurnSource>,
}
