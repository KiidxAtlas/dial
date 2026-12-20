//! Types: collections the user saves things into, each one its own small web app.
//!
//! A [`TypeDef`] describes the fields and either a built-in layout or a custom `app.html`.
//! Both use the same saved [`Item`]s and JSON state.
//! The UI runs it in a sandboxed frame from the `dialtype:` scheme ([`custom_page`]), with the
//! `window.dial` runtime (`types/runtime.js`) injected; the agent designs, edits, opens, inspects
//! and exercises it through the `types_*` tools (`agent_browser`, `types::live`).
//!
//! Types live in the app's folder, or in a project's `.dial/types`: `<id>/type.json`,
//! `<id>/app.html`, `<id>/items.json`, `<id>/state.json` and `<id>/assets/`. Every write is
//! atomic and every input, from the UI or the agent, goes through [`normalize`] or
//! [`sanitize_fields`].

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use tauri::{AppHandle, Emitter};

mod commands;
pub mod history;
pub mod live;
mod protocol;
mod source;
#[cfg(test)]
mod tests;

pub use commands::*;
pub use protocol::*;

pub const VERSION: u32 = 2;
/// List invalidation (`null`), a changed id, or an agent build step with its progress.
pub const CHANGED: &str = "types-changed";
const MAX_FIELDS: usize = 32;
const MAX_ITEMS: usize = 5_000;
const MAX_LIST: usize = 200;
const MAX_SHORT: usize = 2_000;
const MAX_LONG: usize = 40_000;
/// A free-form item (a type with no fields) keeps at most this many keys.
const MAX_FREE_KEYS: usize = 64;
/// The app's HTML document.
pub const MAX_APP: usize = 1024 * 1024;
/// The app's own JSON state.
pub const MAX_STATE: usize = 512 * 1024;
const MAX_IMAGE: u64 = 25 * 1024 * 1024;
const MAX_TYPES: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FieldKind {
    #[default]
    Text,
    Longtext,
    Markdown,
    List,
    Steps,
    Image,
    Images,
    Time,
    Date,
    Datetime,
    Number,
    Url,
    Tags,
    Rating,
    Toggle,
    /// Any JSON value the app needs (coordinates, a nested structure), at most 40 KB.
    Json,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Field {
    pub key: String,
    pub label: String,
    pub kind: FieldKind,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Layout {
    Collection,
    Tracker,
    Cookbook,
}

impl Layout {
    fn name(self) -> &'static str {
        match self {
            Self::Collection => "collection",
            Self::Tracker => "tracker",
            Self::Cookbook => "cookbook",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TypeDef {
    pub version: u32,
    pub id: String,
    pub name: String,
    pub description: String,
    /// An emoji or a short glyph.
    pub icon: String,
    /// `#rgb` or `#rrggbb`, for the sidebar; empty follows the app's theme.
    pub accent: String,
    pub created: i64,
    pub updated: i64,
    /// The keys items use, each in its kind's shape. None: items keep any keys (free-form).
    pub fields: Vec<Field>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layout: Option<Layout>,
    /// The app: a whole HTML document, kept in `app.html` beside `type.json`. Read from a legacy
    /// `customHtml` member once, then moved there.
    #[serde(skip_serializing, alias = "customHtml", alias = "custom_html")]
    pub html: String,
    /// The type's own conversation per project (workspace root to session id): where its app is
    /// built and where saves to it are added. These sessions stay out of the session list.
    pub sessions: std::collections::BTreeMap<String, String>,
}

impl TypeDef {
    pub fn has_app(&self) -> bool {
        self.layout.is_some() || !self.html.trim().is_empty()
    }

    fn page(&self) -> std::borrow::Cow<'_, str> {
        match self.layout {
            Some(layout) => include_str!("types/layout.html")
                .replace("__DIAL_LAYOUT__", layout.name())
                .into(),
            None => self.html.as_str().into(),
        }
    }

    fn select_layout(&mut self) -> Result<(), String> {
        if self.layout.is_some() && !self.html.trim().is_empty() {
            return Err("Choose a built-in layout or custom html, not both".into());
        }
        if self.layout.is_some() && self.fields.is_empty() {
            return Err("A built-in layout needs at least one field".into());
        }
        if !self.has_app() && !self.fields.is_empty() {
            self.layout = Some(Layout::Collection);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Source {
    pub text: String,
    #[serde(alias = "session_id")]
    pub session_id: Option<String>,
    pub workspace: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Item {
    pub id: String,
    pub created: i64,
    pub updated: i64,
    pub fields: Map<String, Value>,
    pub done: bool,
    pub source: Option<Source>,
}

/// A change to one item; absent members stay as they are.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ItemPatch {
    /// Merged over the item's fields; a `null` member clears that field.
    pub fields: Option<Map<String, Value>>,
    pub done: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub id: String,
    pub name: String,
    pub icon: String,
    pub description: String,
    pub accent: String,
    pub count: usize,
    pub updated: i64,
    /// The agent has built its app.
    pub has_app: bool,
    /// Where the type is kept.
    pub scope: Scope,
    /// The ids of the type's own sessions (see [`TypeDef::sessions`]).
    pub sessions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Full {
    pub def: TypeDef,
    pub has_app: bool,
    /// Changes exactly when the app's HTML does: the frame reloads on it, and the agent's tools
    /// wait for the frame to show it.
    pub app_version: String,
    /// The frame must also acknowledge the latest definition, items and state.
    pub data_version: String,
    pub items: Vec<Item>,
    /// The app's own saved state (`{}` until it saves some).
    pub state: Value,
    /// The folder item images are in; an image field holds a file name in it.
    pub assets: String,
}

/// A short fingerprint of an app's HTML.
pub fn app_version(html: &str) -> String {
    Sha256::digest(html.as_bytes())
        .iter()
        .take(8)
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn clip(text: &str, max: usize) -> String {
    let text = text.trim();
    if text.len() <= max {
        return text.to_owned();
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

/// A field key: lowercase letters, digits and `_`, from a key or a label.
pub fn slug_key(text: &str) -> String {
    let mut out = String::new();
    for c in text.trim().chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('_') && !out.is_empty() {
            out.push('_');
        }
    }
    let out = out.trim_end_matches('_');
    clip(out, 40)
}

fn valid_color(text: &str) -> bool {
    let hex = text.strip_prefix('#').unwrap_or("");
    matches!(hex.len(), 3 | 6 | 8) && hex.chars().all(|c| c.is_ascii_hexdigit())
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// An asset file name this store wrote: a hash and an image extension.
pub fn valid_asset(name: &str) -> bool {
    let Some((stem, ext)) = name.rsplit_once('.') else {
        return false;
    };
    (16..=64).contains(&stem.len())
        && stem.chars().all(|c| c.is_ascii_hexdigit())
        && matches!(ext, "png" | "jpg" | "jpeg" | "gif" | "webp")
}

/// Check and tidy a type from the UI or the agent. Keeps `id` and `created`.
pub fn normalize(mut def: TypeDef, now: i64) -> Result<TypeDef, String> {
    def.version = VERSION;
    def.name = clip(&def.name, 60);
    if def.name.is_empty() {
        return Err("A type needs a name".into());
    }
    def.description = clip(&def.description, 400);
    def.icon = def.icon.trim().chars().take(4).collect();
    if def.icon.is_empty() {
        def.icon = "✦".into();
    }
    if def.created == 0 {
        def.created = now;
    }
    def.updated = now;
    def.accent = def.accent.trim().to_owned();
    if !valid_color(&def.accent) {
        def.accent.clear();
    }

    let mut fields: Vec<Field> = Vec::new();
    for mut field in std::mem::take(&mut def.fields) {
        field.label = clip(&field.label, 60);
        let key = slug_key(if field.key.trim().is_empty() {
            &field.label
        } else {
            &field.key
        });
        if key.is_empty() || fields.iter().any(|f| f.key == key) {
            continue;
        }
        if field.label.is_empty() {
            field.label = key.replace('_', " ");
        }
        field.key = key;
        fields.push(field);
        if fields.len() == MAX_FIELDS {
            break;
        }
    }
    def.fields = fields;

    def.sessions.retain(|root, id| {
        !root.is_empty() && root.len() <= 4096 && !id.is_empty() && id.len() <= 200
    });
    if def.sessions.len() > 64 {
        return Err("This type already has conversations in 64 projects".into());
    }
    if def.html.len() > MAX_APP {
        return Err(format!(
            "A type's app holds at most {} KB of HTML",
            MAX_APP / 1024
        ));
    }
    Ok(def)
}

fn as_text(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

/// A list from an array, or from lines of text with their bullets and numbers removed.
fn as_list(value: &Value) -> Vec<String> {
    let raw: Vec<String> = match value {
        Value::Array(items) => items
            .iter()
            .filter_map(|v| {
                as_text(v).or_else(|| {
                    // `{"text": ..}` or `{"name": ..}`: common shapes for a structured line.
                    v.as_object().and_then(|o| {
                        ["text", "name", "title", "label", "value"]
                            .iter()
                            .find_map(|k| o.get(*k).and_then(as_text))
                    })
                })
            })
            .collect(),
        Value::String(s) => s
            .lines()
            .map(|l| {
                let line = l.trim();
                let digits = line.trim_start_matches(|c: char| c.is_ascii_digit());
                let body = if digits.len() < line.len() {
                    digits.strip_prefix(['.', ')'])
                } else {
                    line.strip_prefix(['-', '*', '•'])
                };
                body.filter(|s| s.starts_with(char::is_whitespace))
                    .unwrap_or(line)
                    .trim()
                    .to_owned()
            })
            .collect(),
        _ => Vec::new(),
    };
    raw.iter()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect()
}

/// Keep only the type's fields, each in its kind's shape. Images must already be assets. A type
/// without fields keeps any keys, each value at most [`MAX_LONG`] bytes of JSON.
pub fn sanitize_fields(def: &TypeDef, fields: &Map<String, Value>) -> Map<String, Value> {
    let mut out = Map::new();
    if def.fields.is_empty() {
        for (key, value) in fields {
            let key = slug_key(key);
            if key.is_empty() || value.is_null() || out.contains_key(&key) {
                continue;
            }
            if serde_json::to_string(value).map_or(true, |s| s.len() > MAX_LONG) {
                continue;
            }
            out.insert(key, value.clone());
            if out.len() == MAX_FREE_KEYS {
                break;
            }
        }
        return out;
    }
    for field in &def.fields {
        let Some(value) = fields.get(&field.key).filter(|v| !v.is_null()) else {
            continue;
        };
        let clean = match field.kind {
            FieldKind::Text
            | FieldKind::Url
            | FieldKind::Time
            | FieldKind::Date
            | FieldKind::Datetime => as_text(value).map(|s| Value::String(s.trim().to_owned())),
            FieldKind::Longtext | FieldKind::Markdown => {
                as_text(value).map(|s| Value::String(s.trim().to_owned()))
            }
            FieldKind::List | FieldKind::Steps | FieldKind::Tags => {
                Some(as_list(value).into_iter().map(Value::String).collect())
            }
            FieldKind::Image => {
                let first = match value {
                    Value::Array(list) => list.first().and_then(Value::as_str),
                    other => other.as_str(),
                };
                first
                    .map(str::trim)
                    .filter(|n| valid_asset(n))
                    .map(|n| Value::String(n.to_owned()))
            }
            FieldKind::Images => Some(
                as_list(value)
                    .into_iter()
                    .filter(|n| valid_asset(n))
                    .map(Value::String)
                    .collect(),
            ),
            FieldKind::Number => value
                .as_f64()
                .or_else(|| value.as_str().and_then(|s| s.trim().parse().ok()))
                .and_then(serde_json::Number::from_f64)
                .map(Value::Number),
            FieldKind::Rating => value
                .as_f64()
                .or_else(|| value.as_str().and_then(|s| s.trim().parse().ok()))
                .map(|n| Value::from(n.round().clamp(0.0, 5.0) as u8)),
            FieldKind::Toggle => value
                .as_bool()
                .or_else(|| value.as_str().map(|s| matches!(s, "true" | "yes" | "1")))
                .map(Value::Bool),
            FieldKind::Json => serde_json::to_string(value)
                .ok()
                .filter(|s| s.len() <= MAX_LONG)
                .map(|_| value.clone()),
        };
        match clean {
            Some(Value::String(s)) if s.is_empty() => {}
            Some(Value::Array(a)) if a.is_empty() => {}
            Some(v) => {
                out.insert(field.key.clone(), v);
            }
            None => {}
        }
    }
    out
}

/// Reject an oversized or unrepresentable item before writing any of it. Image imports
/// retain their separate partial-success diagnostics and sandbox path filtering.
fn checked_fields(
    def: &TypeDef,
    fields: &Map<String, Value>,
) -> Result<Map<String, Value>, String> {
    let out = sanitize_fields(def, fields);
    let mut keys = HashSet::new();
    for (key, raw) in fields {
        if raw.is_null() {
            continue;
        }
        if def.fields.is_empty() {
            let slug = slug_key(key);
            if !out.contains_key(&slug) || !keys.insert(slug) {
                return Err(format!(
                    "Cannot keep `{key}`: use distinct keys, at most {MAX_FREE_KEYS} fields and {MAX_LONG} JSON bytes per value"
                ));
            }
            continue;
        }
        let Some(field) = def.fields.iter().find(|field| &field.key == key) else {
            return Err(format!("Unknown field `{key}`; use this Type's field keys"));
        };
        let list = matches!(
            field.kind,
            FieldKind::Steps | FieldKind::List | FieldKind::Tags | FieldKind::Images
        );
        if list {
            let lines = as_list(raw);
            if lines.len() > MAX_LIST || lines.iter().any(|line| line.len() > MAX_SHORT) {
                return Err(format!(
                    "`{key}`: at most {MAX_LIST} entries of {MAX_SHORT} bytes each"
                ));
            }
            if raw.as_array().is_some_and(|a| {
                a.len() != lines.len()
                    || a.iter().any(|v| v.as_object().is_some_and(|o| o.len() > 1))
            }) {
                return Err(format!("`{key}`: use a list of nonempty strings"));
            }
        }
        if field.kind == FieldKind::Image && raw.as_array().is_some_and(|a| a.len() > 1) {
            return Err(format!("`{key}` accepts one image"));
        }
        if matches!(field.kind, FieldKind::Images | FieldKind::Image) {
            continue;
        }
        if !out.contains_key(key)
            && !raw.as_str().is_some_and(|s| s.trim().is_empty())
            && !raw.as_array().is_some_and(Vec::is_empty)
        {
            return Err(format!(
                "Cannot keep `{key}`: check its kind and size (JSON limit {MAX_LONG} bytes)"
            ));
        }
        let limit = match field.kind {
            FieldKind::Longtext | FieldKind::Markdown | FieldKind::Json => MAX_LONG,
            _ => MAX_SHORT,
        };
        if out
            .get(key)
            .and_then(Value::as_str)
            .is_some_and(|s| s.len() > limit)
        {
            return Err(format!("`{key}` exceeds {limit} bytes; split the content"));
        }
    }
    Ok(out)
}

/// What an image file is, from its first bytes.
fn image_ext(head: &[u8]) -> Option<&'static str> {
    if head.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("png")
    } else if head.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("jpg")
    } else if head.starts_with(b"GIF87a") || head.starts_with(b"GIF89a") {
        Some("gif")
    } else if head.len() >= 12 && &head[..4] == b"RIFF" && &head[8..12] == b"WEBP" {
        Some("webp")
    } else {
        None
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    dial_core::platform::atomic::write_durable(path, bytes).map_err(|e| e.to_string())
}

fn random_suffix() -> String {
    crate::agent_browser::new_token()[..8].to_owned()
}

/// Write a type's files: `type.json`, and its app in `app.html` (removed when it has none).
fn write_def_in(dir: &Path, def: &TypeDef) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(def).map_err(|e| e.to_string())?;
    write_atomic(&dir.join("type.json"), &bytes)?;
    let app = dir.join("app.html");
    if !def.html.trim().is_empty() {
        write_atomic(&app, def.html.as_bytes())
    } else {
        match std::fs::remove_file(&app) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        }
    }
}

/// Where a type is kept: with the app (every project sees it) or in one project's folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    #[default]
    App,
    Project,
}

/// The setting for where new types are kept, and what it comes to right now.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Location {
    /// What the user chose in Settings.
    pub save_in: Scope,
    /// The open project's folder for types, when a project is open.
    pub project: Option<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Prefs {
    save_in: Scope,
}

#[derive(Debug, Default)]
struct Place {
    /// The open project's root.
    project: Option<PathBuf>,
    save_in: Scope,
}

/// Where a project keeps its types, so they travel with it.
fn project_types(root: &Path) -> PathBuf {
    root.join(".dial").join("types")
}

/// The saved types, owned by the app. Types live in the app's folder, shared by every project, or
/// in the open project's `.dial/types`; the setting only decides where new ones go. Both places
/// are always listed, so changing it never hides a type.
pub struct Store {
    root: Option<PathBuf>,
    prefs: Option<PathBuf>,
    place: Mutex<Place>,
    lock: Mutex<()>,
}

impl Store {
    pub fn new(root: Option<PathBuf>) -> Self {
        Self {
            root,
            prefs: None,
            place: Mutex::new(Place::default()),
            lock: Mutex::new(()),
        }
    }

    /// The store in the app's per-user folder, with the saved choice of where new types go.
    pub fn for_home(home: Option<&Path>) -> Self {
        Self::in_app_dir(crate::launcher::app_dir(home))
    }

    /// A store rooted at `app` (the app's folder, holding `types/` and the saved choice). Split
    /// from `for_home` so tests can pin the folder instead of reading the host's config env.
    fn in_app_dir(app: Option<PathBuf>) -> Self {
        let prefs = app.as_ref().map(|d| d.join("types-location.json"));
        let saved: Prefs = prefs
            .as_deref()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            root: app.map(|d| d.join("types")),
            prefs,
            place: Mutex::new(Place {
                project: None,
                save_in: saved.save_in,
            }),
            lock: Mutex::new(()),
        }
    }

    fn place(&self) -> MutexGuard<'_, Place> {
        self.place.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The saved scope on disk when a prefs file exists, else the in-memory setting.
    /// Re-reading keeps multiple open windows aligned when the user changes Settings → Types.
    fn saved_scope(&self) -> Scope {
        if let Some(path) = &self.prefs
            && let Ok(bytes) = std::fs::read(path)
            && let Ok(saved) = serde_json::from_slice::<Prefs>(&bytes)
        {
            self.place().save_in = saved.save_in;
            return saved.save_in;
        }
        self.place().save_in
    }

    /// The project the user has open (`None` for none): its types are listed with the app's.
    pub fn set_project(&self, project: Option<&Path>) {
        // A mutation and its recovery snapshot must resolve to the same project.
        let _guard = self.guard();
        self.place().project = project.map(Path::to_path_buf);
    }

    pub fn location(&self) -> Location {
        let save_in = self.saved_scope();
        let place = self.place();
        Location {
            save_in,
            project: place
                .project
                .as_deref()
                .map(|p| project_types(p).to_string_lossy().into_owned()),
        }
    }

    /// Choose where new types are kept, and remember it.
    pub fn set_save_in(&self, scope: Scope) -> Result<(), String> {
        if let Some(path) = &self.prefs {
            let bytes =
                serde_json::to_vec_pretty(&Prefs { save_in: scope }).map_err(|e| e.to_string())?;
            write_atomic(path, &bytes)?;
        }
        self.place().save_in = scope;
        Ok(())
    }

    /// The folders types are read from; the project's comes first and wins a clash of ids.
    fn roots(&self) -> Vec<(Scope, PathBuf)> {
        let mut out = Vec::new();
        if let Some(project) = &self.place().project {
            out.push((Scope::Project, project_types(project)));
        }
        if let Some(root) = &self.root {
            out.push((Scope::App, root.clone()));
        }
        out
    }

    /// Where a new type goes: the chosen place, or the other when that one is not available (the
    /// project's with no project open).
    fn new_root(&self) -> Result<(Scope, PathBuf), String> {
        let want = self.saved_scope();
        let roots = self.roots();
        roots
            .iter()
            .find(|(scope, _)| *scope == want)
            .or_else(|| roots.first())
            .cloned()
            .ok_or_else(|| "No folder for saved types (no home folder)".into())
    }

    /// Where type `id` is: the place it exists in, else the app's folder.
    fn locate(&self, id: &str) -> Result<(Scope, PathBuf), String> {
        if !valid_id(id) {
            return Err(format!("No type `{id}`"));
        }
        let roots = self.roots();
        roots
            .iter()
            .map(|(scope, root)| (*scope, root.join(id)))
            .find(|(_, dir)| dir.join("type.json").is_file())
            .or_else(|| roots.last().map(|(scope, root)| (*scope, root.join(id))))
            .ok_or_else(|| "No folder for saved types (no home folder)".into())
    }

    fn dir(&self, id: &str) -> Result<PathBuf, String> {
        self.locate(id).map(|(_, dir)| dir)
    }

    fn guard(&self) -> std::sync::MutexGuard<'_, ()> {
        self.lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Type `id`'s blueprint and, when `with_app`, its app's HTML.
    fn read_def_with(&self, id: &str, with_app: bool) -> Result<(TypeDef, bool), String> {
        let dir = self.dir(id)?;
        let bytes = std::fs::read(dir.join("type.json")).map_err(|_| format!("No type `{id}`"))?;
        let mut def: TypeDef =
            serde_json::from_slice(&bytes).map_err(|e| format!("Type `{id}` is damaged: {e}"))?;
        let app = dir.join("app.html");
        let has_file = std::fs::metadata(&app).is_ok_and(|m| m.is_file() && m.len() > 0);
        if with_app && has_file {
            def.html = std::fs::read_to_string(&app).map_err(|e| e.to_string())?;
        }
        let has_app = has_file || def.has_app();
        Ok((def, has_app))
    }

    fn read_def(&self, id: &str) -> Result<TypeDef, String> {
        self.read_def_with(id, true).map(|(def, _)| def)
    }

    fn write_def(&self, def: &TypeDef) -> Result<(), String> {
        write_def_in(&self.dir(&def.id)?, def)
    }

    fn read_items(&self, id: &str) -> Result<Vec<Item>, String> {
        match std::fs::read(self.dir(id)?.join("items.json")) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|e| format!("The items of `{id}` are damaged: {e}")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(e.to_string()),
        }
    }

    fn write_items(&self, id: &str, items: &[Item]) -> Result<(), String> {
        let bytes = serde_json::to_vec_pretty(items).map_err(|e| e.to_string())?;
        let path = self.dir(id)?.join("items.json");
        if std::fs::read(&path).is_ok_and(|old| old == bytes) {
            return Ok(());
        }
        self.checkpoint(id, "items")?;
        write_atomic(&path, &bytes)
    }

    fn read_state(&self, id: &str) -> Value {
        self.dir(id)
            .ok()
            .and_then(|dir| std::fs::read(dir.join("state.json")).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_else(|| Value::Object(Map::new()))
    }

    pub fn list(&self) -> Result<Vec<Summary>, String> {
        let _guard = self.guard();
        let roots = self.roots();
        if roots.is_empty() {
            return Err("No folder for saved types (no home folder)".into());
        }
        let mut seen = HashSet::new();
        let mut out: Vec<Summary> = Vec::new();
        for (scope, root) in roots {
            let Ok(entries) = std::fs::read_dir(&root) else {
                continue;
            };
            for id in entries
                .flatten()
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|id| valid_id(id))
            {
                if !seen.insert(id.clone()) {
                    continue;
                }
                let Ok((def, has_app)) = self.read_def_with(&id, false) else {
                    continue;
                };
                let count = self.read_items(&id).map(|i| i.len()).unwrap_or(0);
                out.push(Summary {
                    id: def.id,
                    name: def.name,
                    icon: def.icon,
                    description: def.description,
                    accent: def.accent,
                    count,
                    updated: def.updated,
                    has_app,
                    scope,
                    sessions: def.sessions.into_values().collect(),
                });
            }
        }
        out.sort_by_key(|s| s.name.to_lowercase());
        Ok(out)
    }

    /// Everything but the app's HTML, which the `dialtype:` scheme serves.
    pub fn get(&self, id: &str) -> Result<Full, String> {
        let _guard = self.guard();
        let (mut def, has_app) = self.read_def_with(id, true)?;
        let version = app_version(&def.page());
        def.html.clear();
        let items = self.read_items(id)?;
        let state = self.read_state(id);
        let data = serde_json::to_string(&(&def, &items, &state)).map_err(|e| e.to_string())?;
        Ok(Full {
            def,
            has_app,
            app_version: version,
            data_version: app_version(&data),
            items,
            state,
            assets: self.dir(id)?.join("assets").to_string_lossy().into_owned(),
        })
    }

    /// Type `id`'s app, its HTML document; empty when it has none yet.
    pub fn app_html(&self, id: &str) -> Result<String, String> {
        let _guard = self.guard();
        self.read_def(id).map(|def| def.page().into_owned())
    }

    /// The id of the type named `which` (its id, or its name in any case).
    pub fn find(&self, which: &str) -> Result<String, String> {
        let which = which.trim();
        let list = self.list()?;
        list.iter()
            .find(|s| s.id == which)
            .or_else(|| list.iter().find(|s| s.name.eq_ignore_ascii_case(which)))
            .map(|s| s.id.clone())
            .ok_or_else(|| {
                let names: Vec<&str> = list.iter().map(|s| s.name.as_str()).collect();
                if names.is_empty() {
                    format!("No type `{which}`; there are no types yet")
                } else {
                    format!("No type `{which}`; the types are: {}", names.join(", "))
                }
            })
    }

    pub fn create(&self, def: TypeDef) -> Result<TypeDef, String> {
        let now = crate::time::now();
        let mut def = normalize(def, now)?;
        def.select_layout()?;
        def.created = now;
        let _guard = self.guard();
        let (_, root) = self.new_root()?;
        let count = std::fs::read_dir(&root)
            .map(|entries| {
                entries
                    .flatten()
                    .filter(|e| valid_id(&e.file_name().to_string_lossy()))
                    .count()
            })
            .unwrap_or(0);
        if count >= MAX_TYPES {
            return Err(format!("At most {MAX_TYPES} types"));
        }
        let mut base: String = slug_key(&def.name).replace('_', "-");
        if base.is_empty() {
            base = "type".into();
        }
        base.truncate(40);
        def.id = format!("{}-{}", base.trim_end_matches('-'), random_suffix());
        write_def_in(&root.join(&def.id), &def)?;
        write_atomic(&root.join(&def.id).join("items.json"), b"[]")?;
        Ok(def)
    }

    /// Replace members of type `id` (`name`, `description`, `icon`, `accent`, `fields`, `html`,
    /// `sessions`); its items and state stay.
    pub fn update(&self, id: &str, patch: &Value) -> Result<TypeDef, String> {
        let _guard = self.guard();
        let current = self.read_def(id)?;
        // The gallery only initializes a blank Type. Recheck under the write lock: a
        // background save may have populated it while the template dialog was open.
        if patch.get("requireBlank") == Some(&Value::Bool(true))
            && (current.has_app() || !current.fields.is_empty() || !self.read_items(id)?.is_empty())
        {
            return Err("This Type is no longer empty. Open a new Type for the template.".into());
        }
        let mut merged = serde_json::to_value(&current).map_err(|e| e.to_string())?;
        let (Value::Object(base), Value::Object(patch)) = (&mut merged, patch) else {
            return Err("A change to a type is an object".into());
        };
        let mut html = None;
        for (key, value) in patch {
            match key.as_str() {
                "id" | "created" | "updated" | "version" => {}
                "html" | "customHtml" | "custom_html" => {
                    html = Some(value.as_str().ok_or("`html` is a string")?.to_owned());
                }
                other => {
                    base.insert(other.to_owned(), value.clone());
                }
            }
        }
        let mut def: TypeDef =
            serde_json::from_value(merged).map_err(|e| format!("Not a type: {e}"))?;
        def.id = current.id;
        def.created = current.created;
        if html.is_some() && !patch.contains_key("layout") {
            def.layout = None;
        }
        def.html = html.unwrap_or(current.html);
        let mut def = normalize(def, crate::time::now())?;
        if patch.contains_key("fields") || patch.contains_key("layout") {
            def.select_layout()?;
        }
        self.checkpoint(id, "design")?;
        self.write_def(&def)?;
        Ok(def)
    }

    fn claim_session(&self, id: &str, root: String, session: String) -> Result<(), String> {
        let _guard = self.guard();
        let mut def = self.read_def(id)?;
        if def.sessions.get(&root).is_some_and(|old| old != &session) {
            return Err("This type already has a conversation here; reopen it".into());
        }
        def.sessions.insert(root, session);
        self.write_def(&normalize(def, crate::time::now())?)
    }

    pub fn delete(&self, id: &str) -> Result<(), String> {
        let _guard = self.guard();
        let dir = self.dir(id)?;
        if !dir.join("type.json").is_file() {
            return Err(format!("No type `{id}`"));
        }
        self.clear_history(id)?;
        if let Some(root) = self.originals_root(&dir) {
            match std::fs::remove_dir_all(root) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.to_string()),
                _ => {}
            }
        }
        std::fs::remove_dir_all(dir).map_err(|e| e.to_string())
    }

    /// Replace the app's own saved state.
    pub fn set_state(&self, id: &str, state: &Value) -> Result<(), String> {
        self.save_state(id, state, None)
    }

    // Bound controls change one key under the same lock as whole-state writes.
    fn save_state(&self, id: &str, state: &Value, key: Option<&str>) -> Result<(), String> {
        let _guard = self.guard();
        self.read_def_with(id, false)?;
        let mut current;
        let state = if let Some(key) = key {
            current = self.read_state(id);
            let object = current
                .as_object_mut()
                .ok_or("Bound controls require an object for Type state")?;
            object.insert(key.to_owned(), state.clone());
            &current
        } else {
            state
        };
        let bytes = serde_json::to_vec(state).map_err(|e| e.to_string())?;
        if bytes.len() > MAX_STATE {
            return Err(format!(
                "A type's state holds at most {} KB",
                MAX_STATE / 1024
            ));
        }
        let path = self.dir(id)?.join("state.json");
        if std::fs::read(&path).is_ok_and(|old| old == bytes) {
            return Ok(());
        }
        self.checkpoint(id, "state")?;
        write_atomic(&path, &bytes)
    }

    /// Copy the image at `path` into type `id`'s assets; returns its file name there.
    pub fn import_image(&self, id: &str, path: &Path) -> Result<String, String> {
        let meta =
            std::fs::metadata(path).map_err(|_| format!("No image at {}", path.display()))?;
        if !meta.is_file() || meta.len() > MAX_IMAGE {
            return Err(format!("{} is not an image under 25 MB", path.display()));
        }
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        self.store_image(id, &bytes)
            .map_err(|_| format!("{} is not a PNG, JPEG, GIF or WebP image", path.display()))
    }

    fn store_image(&self, id: &str, bytes: &[u8]) -> Result<String, String> {
        let ext = image_ext(bytes).ok_or("Not an image")?;
        let hash: String = Sha256::digest(bytes)
            .iter()
            .take(16)
            .map(|b| format!("{b:02x}"))
            .collect();
        let name = format!("{hash}.{ext}");
        let target = self.dir(id)?.join("assets").join(&name);
        if !target.is_file() {
            write_atomic(&target, bytes)?;
        }
        Ok(name)
    }

    /// Replace absolute image paths in image fields with imported assets.
    fn import_field_images(&self, def: &TypeDef, fields: &mut Map<String, Value>) -> Vec<String> {
        let mut problems = Vec::new();
        for field in &def.fields {
            if !matches!(field.kind, FieldKind::Image | FieldKind::Images) {
                continue;
            }
            let Some(value) = fields.get_mut(&field.key) else {
                continue;
            };
            let mut convert = |v: &mut Value| {
                let Some(text) = v.as_str() else { return };
                if valid_asset(text) {
                    return;
                }
                let path = if text
                    .get(..7)
                    .is_some_and(|p| p.eq_ignore_ascii_case("file://"))
                {
                    tauri::Url::parse(text)
                        .ok()
                        .and_then(|url| url.to_file_path().ok())
                } else {
                    Some(PathBuf::from(text))
                };
                if let Some(path) = path.filter(|p| p.is_absolute()) {
                    match self.import_image(&def.id, &path) {
                        Ok(name) => *v = Value::String(name),
                        Err(e) => problems.push(e),
                    }
                } else {
                    problems.push(format!(
                        "`{text}` is not an absolute path to a local image; web images must be downloaded first"
                    ));
                }
            };
            match value {
                Value::Array(items) => items.iter_mut().for_each(&mut convert),
                other => convert(other),
            }
        }
        problems
    }

    /// Resolve `path` only if it is an existing asset image file inside one of this store's
    /// `<root>/<valid-id>/assets/<valid-asset>` folders (never following symlinks outside).
    pub fn resolve_asset(&self, path: &Path) -> Result<PathBuf, String> {
        let real = path
            .canonicalize()
            .map_err(|_| "That type image is no longer available".to_owned())?;
        if !real.is_file() {
            return Err("That type image is not a file".into());
        }
        for (_, root) in self.roots() {
            let Ok(root_real) = root.canonicalize() else {
                continue;
            };
            let Ok(rel) = real.strip_prefix(&root_real) else {
                continue;
            };
            let parts: Vec<&str> = rel
                .components()
                .filter_map(|c| c.as_os_str().to_str())
                .collect();
            if parts.len() == 3
                && valid_id(parts[0])
                && parts[1] == "assets"
                && valid_asset(parts[2])
            {
                return Ok(real);
            }
        }
        Err("That path is not a saved type image".into())
    }

    /// Save a new item; image fields may hold absolute paths, which are imported.
    /// Returns the item and anything that could not be kept.
    pub fn add_item(
        &self,
        id: &str,
        fields: Map<String, Value>,
        source: Option<Source>,
    ) -> Result<(Item, Vec<String>), String> {
        self.add_item_with(id, fields, source, true)
    }

    /// Save a new item; when `allow_import` is false (the type's own sandboxed app), local image
    /// paths are never read from disk and only existing asset names are kept.
    pub fn add_item_with(
        &self,
        id: &str,
        mut fields: Map<String, Value>,
        source: Option<Source>,
        allow_import: bool,
    ) -> Result<(Item, Vec<String>), String> {
        let _guard = self.guard();
        if source.as_ref().is_some_and(|s| s.text.len() > MAX_LONG) {
            return Err(format!(
                "Item source exceeds {MAX_LONG} bytes; nothing saved"
            ));
        }
        let (def, _) = self.read_def_with(id, false)?;
        let problems = if allow_import {
            self.import_field_images(&def, &mut fields)
        } else {
            Vec::new()
        };
        let mut items = self.read_items(id)?;
        if items.len() >= MAX_ITEMS {
            return Err(format!("A type holds at most {MAX_ITEMS} items"));
        }
        let fields = checked_fields(&def, &fields)?;
        if fields.is_empty() {
            if def.fields.is_empty() {
                return Err("Nothing to save: `fields` is empty".into());
            }
            return Err(format!(
                "Nothing to save: give at least one of the fields {}",
                def.fields
                    .iter()
                    .map(|f| format!("`{}` ({:?})", f.key, f.kind).to_lowercase())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        let now = crate::time::now();
        let item = Item {
            id: format!("{now:x}-{}", &random_suffix()[..6]),
            created: now,
            updated: now,
            fields,
            source,
            ..Item::default()
        };
        items.push(item.clone());
        self.write_items(id, &items)?;
        Ok((item, problems))
    }

    pub fn update_item(&self, id: &str, item_id: &str, patch: ItemPatch) -> Result<Item, String> {
        self.update_item_with(id, item_id, patch, true)
    }

    pub fn update_item_with(
        &self,
        id: &str,
        item_id: &str,
        patch: ItemPatch,
        allow_import: bool,
    ) -> Result<Item, String> {
        let _guard = self.guard();
        let (def, _) = self.read_def_with(id, false)?;
        let mut items = self.read_items(id)?;
        let item = items
            .iter_mut()
            .find(|i| i.id == item_id)
            .ok_or_else(|| format!("No item `{item_id}`"))?;
        if let Some(mut more) = patch.fields {
            if allow_import {
                let problems = self.import_field_images(&def, &mut more);
                if !problems.is_empty() {
                    return Err(problems.join("; "));
                }
            }
            let mut merged = item.fields.clone();
            for (key, value) in more {
                if value.is_null() {
                    merged.remove(&key);
                } else {
                    merged.insert(key, value);
                }
            }
            item.fields = checked_fields(&def, &merged)?;
        }
        if let Some(done) = patch.done {
            item.done = done;
        }
        item.updated = crate::time::now();
        let item = item.clone();
        self.write_items(id, &items)?;
        Ok(item)
    }

    pub fn remove_item(&self, id: &str, item_id: &str) -> Result<(), String> {
        let _guard = self.guard();
        let mut items = self.read_items(id)?;
        let before = items.len();
        items.retain(|i| i.id != item_id);
        if items.len() == before {
            return Err(format!("No item `{item_id}`"));
        }
        self.write_items(id, &items)
    }

    /// Put item `item_id` at position `to` (clamped).
    pub fn move_item(&self, id: &str, item_id: &str, to: usize) -> Result<(), String> {
        let _guard = self.guard();
        let mut items = self.read_items(id)?;
        let from = items
            .iter()
            .position(|i| i.id == item_id)
            .ok_or_else(|| format!("No item `{item_id}`"))?;
        let item = items.remove(from);
        items.insert(to.min(items.len()), item);
        self.write_items(id, &items)
    }
}

fn changed(app: &AppHandle, id: Option<&str>) {
    let _ = app.emit(CHANGED, id);
}

/// An agent build step on type `id`, for the UI's progress while a type gets its first app:
/// `fields` (their labels), `app` (its size in KB), `saved` (items saved) or `checked`.
pub fn progress(app: &AppHandle, id: &str, choices: Value) {
    let _ = app.emit(CHANGED, serde_json::json!({"id": id, "choices": choices}));
}

/// The build steps a type change commits: only members the patch actually set.
fn build_step(def: &TypeDef, patch: &Value) -> Value {
    let mut choices = Map::new();
    if patch.get("fields").is_some() {
        choices.insert(
            "fields".into(),
            Value::from(
                def.fields
                    .iter()
                    .map(|f| f.label.clone())
                    .collect::<Vec<_>>(),
            ),
        );
    }
    let custom = ["html", "customHtml", "custom_html"]
        .iter()
        .any(|key| patch.get(*key).is_some());
    let builtin =
        def.layout.is_some() && (patch.get("layout").is_some() || patch.get("fields").is_some());
    if def.has_app() && (custom || builtin) {
        choices.insert("app".into(), Value::from(def.page().len().div_ceil(1024)));
    }
    Value::Object(choices)
}

/// The project the user opened: its types join the list, and new ones go there when chosen.
pub fn follow_project(app: &AppHandle, store: &Store, project: &Path) {
    store.set_project(Some(project));
    changed(app, None);
}

// The agent's side: the `types_*` MCP tools.

/// On-demand reference for custom apps (`types_guide`).
pub const APP_GUIDE: &str = include_str!("types/guide.md");

fn args_object(args: &Value) -> Result<&Map<String, Value>, String> {
    args.as_object()
        .ok_or_else(|| "Arguments must be an object".into())
}

fn arg_str<'a>(args: &'a Map<String, Value>, key: &str) -> Result<&'a str, String> {
    args.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| format!("`{key}` is required"))
}

fn kind_name(kind: FieldKind) -> String {
    serde_json::to_value(kind)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn describe_with(def: &TypeDef, has_app: bool, count: usize) -> String {
    let fields: Vec<String> = def
        .fields
        .iter()
        .map(|f| format!("{} ({})", f.key, kind_name(f.kind)))
        .collect();
    let fields = if fields.is_empty() {
        "free-form (any keys)".to_owned()
    } else {
        fields.join(", ")
    };
    let app = if has_app {
        if let Some(layout) = def.layout {
            format!("built-in {}", layout.name())
        } else if def.html.is_empty() {
            "has its app".to_owned()
        } else {
            format!("app {} KB", def.html.len().div_ceil(1024))
        }
    } else {
        "NO APP YET".to_owned()
    };
    format!(
        "{} {} [id {}] — {app}; {count} item(s). Fields: {fields}.",
        def.icon, def.name, def.id
    )
}

fn describe(def: &TypeDef, count: usize) -> String {
    describe_with(def, def.has_app(), count)
}

/// Marks the Type's own briefing in a prompt, so the UI can leave it out of the transcript.
pub const CONTEXT_OPEN: &str = "<type-context>";
const CONTEXT_CLOSE: &str = "</type-context>";

/// What the agent is told about the Type a conversation belongs to.
fn context(def: &TypeDef, count: usize, scope: Scope) -> String {
    let purpose = if def.description.trim().is_empty() {
        "not described yet; infer it from the name, the items and the user".to_owned()
    } else {
        def.description.trim().to_owned()
    };
    let kept = match scope {
        Scope::App => "in the app, shared by every project",
        Scope::Project => "in this project's .dial/types folder",
    };
    let task = if def.layout.is_some() {
        "For saves use types_add_item once; report skipped data. Dial handles forms, search, \
         editing and persistence. To customize, use types_update with layout, accent or the full \
         fields list (keep existing keys). Don't write HTML unless custom behavior is requested."
    } else if def.has_app() {
        "For saves, use types_add_item once (batch with items). The app refreshes itself. \
         Report skipped data; don't redesign the app. For requested app changes, \
         use types_source then types_edit, or types_update for a rewrite."
    } else {
        "There's no app yet. Plan around the next action: identify repeatable entities, what \
         changes and how to measure progress. For plans/research use separate records for tasks, \
         leads, evidence and dated measurements, not one document. Prefer title, kind, status, \
         related (tags of titles), url, date, value (number), unit and notes (markdown) as useful. \
         Use types_update with changes.fields (e.g. [{\"key\":\"title\"}]) \
         and optional changes.layout: collection (default), tracker or cookbook. Dial supplies \
         the UI, forms and storage. Save supplied items with types_add_item. Only for bespoke \
         apps use changes.html instead (window.dial bindings like <template dial-items> and \
         dial-state; see types_guide)."
    };
    format!(
        "{CONTEXT_OPEN}\n\
         Current Type: {} Purpose: {purpose}.\n\
         {task}\n\
         For requested app or website behavior beyond the layout, use types_guide and custom HTML/JS. \
         Wire each button to its real effect, persist changes, show failures. Use dial.ask only for \
         user-reviewed agent work, not local logic. Verify outcomes, not just clicks. \
         Check saved records against input with types_items; report omissions. After every batch \
         of writes (including saves), inspect fresh types_screenshot pixels and console for this ID. \
         For redesigns also capture before and check narrow. Test changed controls with types_run. \
         Fix and recheck or report what remains unverified. Never use Computer Use for Types. Kept {kept}; use only \
         types_* tools for Type files. Leave project files alone unless the user names one. \
         Reply in a sentence or two.\n\
         {CONTEXT_CLOSE}",
        describe(def, count)
    )
}

/// The scope a prompt written in Type `id` carries to an engine. `modern` is whether the engine takes
/// `type_context`. `None` sends nothing: an engine that predates the field, for a prompt in no Type.
pub fn type_scope(
    store: &Store,
    id: Option<&str>,
    modern: bool,
) -> Option<crate::engine::TypeScope> {
    let Some((id, briefing)) = id.and_then(|id| framing(store, id)) else {
        return modern.then_some(crate::engine::TypeScope::Plain);
    };
    let context = crate::engine::TypeContext { id, briefing };
    Some(if modern {
        crate::engine::TypeScope::Typed(context)
    } else {
        crate::engine::TypeScope::Framed(context)
    })
}

/// The text an engine without `type_context` reads: the Type's `[[type:ID]]` line, its briefing, then the user's text.
pub fn legacy_prompt(context: &crate::engine::TypeContext, text: &str) -> String {
    format!("[[type:{}]]\n{}\n{text}", context.id, context.briefing)
}

/// The Type's id and its briefing, when the Type is saved.
fn framing(store: &Store, id: &str) -> Option<(String, String)> {
    let def = {
        let _guard = store.guard();
        store.read_def(id).ok()?
    };
    let count = store.get(id).ok()?.items.len();
    let scope = store.locate(id).map(|(scope, _)| scope).unwrap_or_default();
    Some((id.to_owned(), context(&def, count, scope)))
}

/// The app's HTML from `html` or from the file at `htmlFile` (an absolute path), if given.
fn html_arg(args: &Map<String, Value>) -> Result<Option<String>, String> {
    if let Some(path) = args.get("htmlFile").and_then(Value::as_str) {
        let path = Path::new(path.trim());
        if !path.is_absolute() {
            return Err("`htmlFile` must be an absolute path".into());
        }
        let meta = std::fs::metadata(path).map_err(|_| format!("No file at {}", path.display()))?;
        if !meta.is_file() || meta.len() as usize > MAX_APP {
            return Err(format!(
                "{} is not a file under {} KB",
                path.display(),
                MAX_APP / 1024
            ));
        }
        return std::fs::read_to_string(path)
            .map(Some)
            .map_err(|e| e.to_string());
    }
    Ok(args.get("html").and_then(Value::as_str).map(str::to_owned))
}

/// Apply exact find/replace `edits` to `html`, all or none.
pub fn apply_edits(html: &str, edits: &[Value]) -> Result<String, String> {
    if edits.is_empty() {
        return Err("`edits` is empty".into());
    }
    let mut out = html.to_owned();
    for (n, edit) in edits.iter().enumerate() {
        let n = n + 1;
        let find = edit
            .get("find")
            .and_then(Value::as_str)
            .filter(|f| !f.is_empty())
            .ok_or_else(|| format!("Edit {n} needs a non-empty `find`"))?;
        let replace = edit
            .get("replace")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("Edit {n} needs `replace`"))?;
        let all = edit.get("all").and_then(Value::as_bool).unwrap_or(false);
        let found = out.matches(find).count();
        if found == 0 {
            return Err(format!(
                "Edit {n}: `find` does not occur in the app (nothing was changed). Read it with types_source and copy the text exactly."
            ));
        }
        if found > 1 && !all {
            return Err(format!(
                "Edit {n}: `find` occurs {found} times (nothing was changed); add surrounding text to make it unique, or set `all`."
            ));
        }
        out = out.replace(find, replace);
    }
    Ok(out)
}

fn item_list(args: &Map<String, Value>) -> Result<Vec<Map<String, Value>>, String> {
    match (args.get("items"), args.get("fields")) {
        (Some(Value::Array(list)), None) if (1..=200).contains(&list.len()) => list
            .iter()
            .enumerate()
            .map(|(i, value)| {
                value
                    .as_object()
                    .cloned()
                    .ok_or_else(|| format!("Item {} must be an object", i + 1))
            })
            .collect(),
        (None, Some(Value::Object(fields))) => Ok(vec![fields.clone()]),
        (Some(_), _) => Err("Use either `items` (1–200 objects) or `fields`, not both".into()),
        _ => Err("`fields` (an object) or `items` (a list of them) is required".into()),
    }
}

fn items_page(full: &Full, args: &Map<String, Value>) -> Result<String, String> {
    let position = |key: &str| match args.get(key) {
        None => Ok(0),
        Some(n) => n
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .ok_or_else(|| format!("Invalid {key}")),
    };
    let offset = position("offset")?;
    let mut byte = position("byteOffset")?;
    if offset > full.items.len() || (offset == full.items.len() && byte != 0) {
        return Err("Item offset out of range".into());
    }
    let mut out = describe_with(&full.def, full.has_app, full.items.len());
    let mut remaining = 28_000usize;
    for (i, item) in full.items.iter().enumerate().skip(offset) {
        let row = format!(
            "\n- [{}]{} {}",
            item.id,
            if item.done { " (done)" } else { "" },
            serde_json::to_string(&item.fields).map_err(|e| e.to_string())?
        );
        let suffix = row.get(byte..).ok_or("Invalid item byteOffset")?;
        if i - offset == 200 || suffix.len() > remaining {
            if i == offset {
                let end = suffix.floor_char_boundary(remaining);
                out.push_str(&suffix[..end]);
                byte += end;
            }
            out.push_str(&format!(
                "\n[Continue types_items with offset={i}, byteOffset={byte}.]"
            ));
            break;
        }
        out.push_str(suffix);
        remaining -= suffix.len();
        byte = 0;
    }
    Ok(out)
}

/// Run one `types_*` tool for the agent (`types_screenshot` is `agent_browser`'s).
pub fn agent_call(
    app: &AppHandle,
    store: &Store,
    tool: &str,
    args: &Value,
) -> Result<String, String> {
    let args = args_object(args)?;
    match tool {
        "types_guide" => Ok(APP_GUIDE.to_owned()),
        "types_list" => {
            let list = store.list()?;
            if list.is_empty() {
                return Ok("The user has no types yet.".into());
            }
            let mut lines = Vec::new();
            for s in list {
                let def = store.get(&s.id)?.def;
                lines.push(describe_with(&def, s.has_app, s.count));
            }
            Ok(lines.join("\n"))
        }
        "types_create" => {
            let source = match args.get("blueprint") {
                Some(Value::Object(blueprint)) => blueprint,
                _ => args,
            };
            let mut members = source.clone();
            for key in ["htmlFile", "blueprint", "sessions", "type"] {
                members.remove(key);
            }
            let mut def: TypeDef = serde_json::from_value(Value::Object(members))
                .map_err(|e| format!("Not a type: {e}"))?;
            if let Some(html) = html_arg(source)? {
                def.html = html;
            }
            def.sessions.clear();
            let def = store.create(def)?;
            changed(app, Some(&def.id));
            Ok(format!(
                "[Dial Type ID: {}]\nCreated {}. It shows under Types in the sidebar; types_open shows it to the user.",
                def.id,
                describe(&def, 0)
            ))
        }
        "types_update" => {
            let id = store.find(arg_str(args, "type")?)?;
            let mut patch = match args.get("changes") {
                Some(Value::Object(changes)) => changes.clone(),
                None => Map::new(),
                Some(_) => return Err("`changes` is an object of type members".into()),
            };
            // The UI owns which sessions belong to the type.
            patch.remove("sessions");
            if let Some(html) = html_arg(args)? {
                patch.insert("html".into(), Value::String(html));
            }
            if patch.is_empty() {
                return Err("Nothing to change: give `changes` or `htmlFile`".into());
            }
            let patch = Value::Object(patch);
            let def = store.update(&id, &patch)?;
            progress(app, &id, build_step(&def, &patch));
            let count = store.get(&id)?.items.len();
            Ok(format!(
                "[Dial Type ID: {id}]\nUpdated {}",
                describe(&def, count)
            ))
        }
        "types_edit" => {
            let id = store.find(arg_str(args, "type")?)?;
            let edits = args
                .get("edits")
                .and_then(Value::as_array)
                .ok_or("`edits` (a list of {find, replace}) is required")?;
            let current = store.app_html(&id)?;
            if current.trim().is_empty() {
                return Err("This type has no app yet; write one with types_update".into());
            }
            let html = apply_edits(&current, edits)?;
            let patch = serde_json::json!({"html": html});
            let def = store.update(&id, &patch)?;
            progress(app, &id, build_step(&def, &patch));
            Ok(format!(
                "[Dial Type ID: {id}]\nApplied {} edit(s); the app is {} KB. Look at it with types_screenshot.",
                edits.len(),
                def.html.len().div_ceil(1024)
            ))
        }
        "types_source" => {
            let id = store.find(arg_str(args, "type")?)?;
            let html = store.app_html(&id)?;
            if html.trim().is_empty() {
                return Ok("This type has no app yet.".into());
            }
            let lines: Vec<&str> = html.lines().collect();
            let line = |key: &str| args.get(key).and_then(Value::as_u64).map(|n| n as usize);
            let start = line("startLine").unwrap_or(1).max(1);
            let end = line("endLine").unwrap_or(lines.len()).min(lines.len());
            if start > end {
                return Err(format!("The app has {} lines", lines.len()));
            }
            let mut text = String::new();
            let mut last = start - 1;
            for l in &lines[start - 1..end] {
                if text.len() + l.len() > 60_000 {
                    break;
                }
                text.push_str(l);
                text.push('\n');
                last += 1;
            }
            let more = if last < end {
                format!(
                    "\n[Stopped at line {last}; read on with startLine {}.]",
                    last + 1
                )
            } else {
                String::new()
            };
            Ok(format!(
                "app.html, lines {start}–{last} of {}:\n{text}{more}",
                lines.len()
            ))
        }
        "types_open" => {
            let id = store.find(arg_str(args, "type")?)?;
            live::open(app, &id)
        }
        "types_run" => {
            let id = store.find(arg_str(args, "type")?)?;
            let action = arg_str(args, "action")?;
            let selector = arg_str(args, "selector")?;
            let mut operation = serde_json::json!({ "action": action, "selector": selector });
            match action {
                "click" | "inspect" => {}
                "fill" => {
                    operation["value"] = serde_json::json!(
                        args.get("value")
                            .and_then(Value::as_str)
                            .ok_or("fill requires a string value")?
                    )
                }
                _ => return Err("Expected inspect, click or fill".into()),
            }
            live::run(app, &id, &operation)
        }
        "types_add_item" => {
            let id = store.find(arg_str(args, "type")?)?;
            let items = item_list(args)?;
            let source = args
                .get("source")
                .map(|value| value.as_str().ok_or("`source` must be text"))
                .transpose()?
                .map(|text| Source {
                    text: text.to_owned(),
                    ..Source::default()
                });
            let mut saved = 0;
            let mut notes = Vec::new();
            let mut receipts = Vec::new();
            let total = items.len();
            for (i, fields) in items.into_iter().enumerate() {
                let row = i + 1;
                match store.add_item(&id, fields, source.clone()) {
                    Ok((item, problems)) => {
                        receipts.push(format!("{row}: {} ({} fields)", item.id, item.fields.len()));
                        saved += 1;
                        notes.extend(problems.into_iter().map(|e| format!("{row}: {e}")));
                    }
                    Err(e) => notes.push(format!("{row}: {e}")),
                }
            }
            let mut out = format!("Saved {saved}/{total} item(s). {}", receipts.join(", "));
            if saved > 0 {
                changed(app, Some(&id));
                match store.get(&id) {
                    Ok(full) => progress(app, &id, serde_json::json!({"saved": full.items.len()})),
                    Err(e) => out.push_str(&format!("\nCould not reload after saving: {e}")),
                }
            }
            if !notes.is_empty() {
                out.push_str("\nNot kept: ");
                out.push_str(&notes.join("; "));
            }
            if saved == 0 {
                return Err(out);
            }
            Ok(format!("[Dial Type ID: {id}]\n{out}"))
        }
        "types_items" => {
            let id = store.find(arg_str(args, "type")?)?;
            let full = store.get(&id)?;
            items_page(&full, args)
        }
        "types_update_item" => {
            let id = store.find(arg_str(args, "type")?)?;
            let item_id = arg_str(args, "item")?;
            let patch = ItemPatch {
                fields: args.get("fields").and_then(Value::as_object).cloned(),
                done: args.get("done").and_then(Value::as_bool),
            };
            store.update_item(&id, item_id, patch)?;
            changed(app, Some(&id));
            Ok(format!("[Dial Type ID: {id}]\nUpdated item {item_id}."))
        }
        "types_remove_item" => {
            let id = store.find(arg_str(args, "type")?)?;
            let item_id = arg_str(args, "item")?;
            store.remove_item(&id, item_id)?;
            changed(app, Some(&id));
            Ok(format!("[Dial Type ID: {id}]\nRemoved item {item_id}."))
        }
        "types_state" => {
            let id = store.find(arg_str(args, "type")?)?;
            if let Some(state) = args.get("state") {
                store.set_state(&id, state)?;
                changed(app, Some(&id));
                return Ok(format!("[Dial Type ID: {id}]\nReplaced the app's state."));
            }
            Ok(clip(
                &serde_json::to_string_pretty(&store.get(&id)?.state).unwrap_or_default(),
                30_000,
            ))
        }
        other => Err(format!("Unknown tool `{other}`")),
    }
}

/// The `types_*` tools, in the MCP tool-list shape.
pub fn tools() -> Vec<Value> {
    use serde_json::json;
    let tool = |name: &str, title: &str, read_only: bool, description: &str, schema: Value| {
        json!({
            "name": name,
            "title": title,
            "description": description,
            "inputSchema": schema,
            "annotations": {"title": title, "readOnlyHint": read_only, "openWorldHint": false}
        })
    };
    let which = || json!({"type": "string", "description": "The type's name or id"});
    let fields = json!({"type": "array", "description": "The keys items use: [{key, label, kind}]. Kinds: text, longtext, markdown, list, steps, image, images, time, date, datetime, number, url, tags, rating, toggle, json. Omit for free-form items.", "items": {"type": "object"}});
    let layout = json!({"type":"string", "enum":["collection", "tracker", "cookbook"], "description":"Built-in app from fields. Collection by default; tracker adds completion, cookbook shows recipe steps. Omit for custom HTML."});
    let html = json!({"type": "string", "description": "The whole app: one HTML document"});
    let html_file = json!({"type": "string", "description": "Instead of html: absolute path of an .html file you wrote"});
    vec![
        tool(
            "types_guide",
            "How to build a Type's app",
            true,
            "Optional reference for window.dial, sandbox limits, libraries and visual checks.",
            json!({"type": "object", "properties": {}}),
        ),
        tool(
            "types_list",
            "List the user's Types",
            true,
            "Find a Type when the target isn't known, or check for duplicates before creating one.",
            json!({"type": "object", "properties": {}}),
        ),
        tool(
            "types_create",
            "Create a Type",
            false,
            "Give a name and fields. Dial builds the app with forms, search and editing. Optional \
             layout, icon and accent. Use html instead of layout only for bespoke experiences.",
            json!({"type": "object", "properties": {
                "name": {"type": "string"}, "description": {"type": "string"}, "icon": {"type": "string"},
                "accent": {"type": "string"}, "fields": fields.clone(), "layout": layout.clone(), "html": html.clone(), "htmlFile": html_file.clone()
            }, "required": ["name"]}),
        ),
        tool(
            "types_update",
            "Change a Type or replace its app",
            false,
            "Pass changes.fields to build a Type without code. Optional layout, name, description, \
             icon or accent. Fields replace the entire schema; preserve keys. Custom html replaces \
             a built-in view; field edits alone keep existing HTML. Items and state stay.",
            json!({"type": "object", "properties": {
                "type": which(),
                "changes": {"type": "object", "properties": {"name": {"type": "string"}, "description": {"type": "string"}, "icon": {"type": "string"}, "accent": {"type": "string"}, "fields": fields, "layout": layout, "html": html}},
                "htmlFile": html_file
            }, "required": ["type"]}),
        ),
        tool(
            "types_edit",
            "Edit a Type's app",
            false,
            "Edit a Type's app in place with exact find/replace pairs, applied in order, all or \
             none. Each `find` must occur exactly once unless `all` is true. Read the app first with \
             types_source; take types_screenshot afterwards.",
            json!({"type": "object", "properties": {
                "type": which(),
                "edits": {"type": "array", "items": {"type": "object", "properties": {
                    "find": {"type": "string"}, "replace": {"type": "string"}, "all": {"type": "boolean"}
                }, "required": ["find", "replace"]}}
            }, "required": ["type", "edits"]}),
        ),
        tool(
            "types_source",
            "Read a Type's app",
            true,
            "Read a Type's app (its HTML), optionally only lines startLine to endLine.",
            json!({"type": "object", "properties": {
                "type": which(), "startLine": {"type": "integer"}, "endLine": {"type": "integer"}
            }, "required": ["type"]}),
        ),
        tool(
            "types_open",
            "Show a Type",
            false,
            "Open a Type's app in Dial Desktop, in place of the conversation, and wait until it has \
             loaded, so types_screenshot and types_run can see it. The user's conversations are \
             inside a Type already when they talk to it; use this for one created from elsewhere.",
            json!({"type": "object", "properties": {"type": which()}, "required": ["type"]}),
        ),
        tool(
            "types_screenshot",
            "Look at a Type's app",
            false,
            "Inspect a PNG of this Type and its console after every batch of changes, including item saves. \
             Omit viewport for the visible app or an isolated preview when not visible. Request an isolated \
             desktop or narrow viewport to check responsive layouts. Report capture failures; don't use Computer Use.",
            json!({"type": "object", "properties": {"type": which(), "viewport": {"enum": ["desktop", "narrow"]}}, "required": ["type"]}),
        ),
        tool(
            "types_run",
            "Try a Type's app",
            false,
            "Inspect an element (tag, text and bounds), click it, or fill an input/textarea in the open Type. Use a CSS selector. Fill requires a string value. Returns the result and console output.",
            json!({"type": "object", "additionalProperties": false, "properties": {"type": which(), "action": {"enum": ["inspect", "click", "fill"]}, "selector": {"type": "string"}, "value": {"type": "string"}}, "required": ["type", "action", "selector"]}),
        ),
        tool(
            "types_add_item",
            "Save to a Type",
            false,
            "Save one item (`fields`) or several (`items`) to a Type, by field key: lists as arrays of \
             strings, steps in order, images as absolute local paths (an attachment's path, or a \
             generated or downloaded image), which become asset names. Optional `source` is item \
             text (40000 bytes), not private. Batch up to 200. Check receipts for omissions.",
            json!({"type": "object", "properties": {
                "type": which(),
                "fields": {"type": "object"},
                "items": {"type": "array", "items": {"type": "object"}},
                "source": {"type": "string"}
            }, "required": ["type"]}),
        ),
        tool(
            "types_items",
            "Read a Type's items",
            true,
            "Read saved items with ids. Follow continuations using the supplied zero-based offset and byteOffset.",
            json!({"type": "object", "properties": {"type": which(), "offset": {"type":"integer", "minimum":0}, "byteOffset": {"type":"integer", "minimum":0}}, "required": ["type"]}),
        ),
        tool(
            "types_update_item",
            "Change a saved item",
            false,
            "Change fields of a saved item (by id from types_items; a null field clears it) or mark it done.",
            json!({"type": "object", "properties": {
                "type": which(),
                "item": {"type": "string"},
                "fields": {"type": "object"},
                "done": {"type": "boolean"}
            }, "required": ["type", "item"]}),
        ),
        tool(
            "types_remove_item",
            "Remove a saved item",
            false,
            "Remove a saved item (by id from types_items).",
            json!({"type": "object", "properties": {"type": which(), "item": {"type": "string"}}, "required": ["type", "item"]}),
        ),
        tool(
            "types_state",
            "Read or replace a Type app's state",
            false,
            "Read the JSON state a Type's app keeps for itself (dial.state: settings, progress, \
             caches), or replace it with `state`.",
            json!({"type": "object", "properties": {"type": which(), "state": {}}, "required": ["type"]}),
        ),
    ]
}
