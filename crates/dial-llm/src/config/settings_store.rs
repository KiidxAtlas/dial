//! Locked, owner-private settings and submitted-prompt history. TOML values outside
//! the requested paths survive updates; invalid existing files are never replaced.
use super::paths::Layout;
use anyhow::{Context, Result, ensure};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    path::{Path, PathBuf},
    sync::{
        LazyLock, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use crate::config::session_models::SessionModels;
use crate::platform::atomic::private_dir;
use crate::platform::fs as platform_fs;

const MAX_HISTORY: usize = 10_000;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Global,
    Project,
}

/// Frozen, validated model transaction. Values stay private; the UI exposes paths only.
#[derive(Clone)]
pub struct ModelConfigReview {
    scope: Scope,
    changes: Vec<Change>,
    role: Option<String>,
    original: [toml::Table; 2],
    effects: Vec<(Scope, String, bool)>,
}

impl ModelConfigReview {
    /// Actual changed keys, including canonical project resets; `true` means removal.
    pub fn effects(&self) -> &[(Scope, String, bool)] {
        &self.effects
    }
    pub fn scope(&self) -> Scope {
        self.scope
    }
    pub fn changes(&self) -> &[Change] {
        &self.changes
    }
    pub fn role(&self) -> Option<&str> {
        self.role.as_deref()
    }
}

/// Prepare through the same owner as publication, without writing settings or acquiring models.
pub fn review_model_config(
    layout: &Layout,
    scope: Scope,
    changes: &[Change],
    role: Option<&str>,
) -> Result<ModelConfigReview> {
    let files = layout.config_files();
    let _global = interactive_lock(&files[0])?;
    let _project = interactive_lock(&files[1])?;
    let original = [
        load_layer(layout, Scope::Global)?,
        load_layer(layout, Scope::Project)?,
    ];
    let resets = role
        .map(model_project_resets)
        .transpose()?
        .unwrap_or_default();
    let (layers, _, _) = prepare_config(layout, scope, changes, &resets)?;
    fn diff(
        before: &toml::Table,
        after: &toml::Table,
        prefix: &str,
        scope: Scope,
        out: &mut Vec<(Scope, String, bool)>,
    ) {
        let keys: std::collections::BTreeSet<_> = before.keys().chain(after.keys()).collect();
        for key in keys {
            let path = if prefix.is_empty() {
                key.clone()
            } else {
                format!("{prefix}.{key}")
            };
            match (before.get(key), after.get(key)) {
                (Some(a), Some(b)) if a == b => {}
                (Some(toml::Value::Table(a)), Some(toml::Value::Table(b))) => {
                    diff(a, b, &path, scope, out)
                }
                (None, Some(toml::Value::Table(b))) => {
                    diff(&toml::Table::new(), b, &path, scope, out)
                }
                (_, None) => out.push((scope, path, true)),
                _ => out.push((scope, path, false)),
            }
        }
    }
    let mut effects = Vec::new();
    for (index, layer_scope) in [Scope::Global, Scope::Project].into_iter().enumerate() {
        if !publication_layers(scope, &resets)[index] {
            continue;
        }
        diff(
            &original[index],
            &layers[index],
            "",
            layer_scope,
            &mut effects,
        );
    }
    Ok(ModelConfigReview {
        scope,
        changes: changes.to_vec(),
        role: role.map(str::to_owned),
        original,
        effects,
    })
}

/// Revalidate the frozen review under publication locks. Stale reviews never write either layer.
pub fn save_reviewed_model_config(
    layout: &Layout,
    review: &ModelConfigReview,
) -> Result<crate::config::types::Config> {
    let resets = review
        .role
        .as_deref()
        .map(model_project_resets)
        .transpose()?
        .unwrap_or_default();
    save_config_with_project_resets(
        layout,
        review.scope,
        &review.changes,
        &resets,
        Some(&review.original),
    )
}
#[derive(Clone)]
pub enum Change {
    Set {
        path: String,
        value: toml::Value,
    },
    /// Insert only when neither settings layer has a value at this path. Checked under both locks;
    /// a conflict refuses the entire batch without publishing any changes.
    Insert {
        path: String,
        value: toml::Value,
    },
    Remove {
        path: String,
    },
}

// Compatibility exports; publication mechanics and private path policy have a neutral owner.
pub use crate::platform::atomic::{validate_private_path, write_private};

fn open_lock(path: &Path) -> Result<File> {
    let anchor = super::paths::record_lock_anchor(path);
    let path = anchor.as_path();
    private_dir(path.parent().context("storage path has no parent")?)?;
    let lock_path = crate::platform::lock::companion_lock_path(path);
    crate::platform::lock::open_lock(&lock_path)
}

pub fn locked(path: &Path) -> Result<File> {
    let lock = open_lock(path)?;
    lock.lock()?;
    Ok(lock)
}

// Command submission and settings adoption run on the UI thread. Allow brief competing
// atomic saves, but never wait indefinitely for another process to release a record.
fn interactive_lock(path: &Path) -> Result<File> {
    locked_for(path, None, Duration::from_millis(250))
}

/// A long-running owner must refuse an occupied record rather than overwrite another run.
pub fn try_locked(path: &Path) -> Result<File> {
    let lock = open_lock(path)?;
    lock.try_lock()
        .map_err(std::io::Error::from)
        .context("private record is owned by another active operation")?;
    Ok(lock)
}

/// Wait without relinquishing an acquired owner or reading unprotected auth state.
pub(crate) fn locked_cancellable(path: &Path, cancel: &AtomicBool) -> Result<File> {
    locked_for(path, Some(cancel), Duration::from_secs(30))
}

/// Like `locked_cancellable`, with a caller-chosen deadline for UI-thread callers that must not stall.
pub(crate) fn locked_for(
    path: &Path,
    cancel: Option<&AtomicBool>,
    timeout: Duration,
) -> Result<File> {
    let lock = open_lock(path)?;
    let deadline = Instant::now() + timeout;
    loop {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err(crate::llm::Interrupted.into());
        }
        match lock.try_lock().map_err(std::io::Error::from) {
            Ok(()) => return Ok(lock),
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                ensure!(
                    Instant::now() < deadline,
                    "storage record is busy; retry the command after the other operation finishes"
                );
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(error) => return Err(error.into()),
        }
    }
}

fn patch(
    table: &mut toml::map::Map<String, toml::Value>,
    parts: &[&str],
    value: Option<&toml::Value>,
) -> Result<()> {
    let key = parts[0];
    if parts.len() == 1 {
        if let Some(value) = value {
            table.insert(key.into(), value.clone());
        } else {
            table.remove(key);
        }
        return Ok(());
    }
    if !table.contains_key(key) {
        if value.is_none() {
            return Ok(());
        }
        table.insert(key.into(), toml::Value::Table(Default::default()));
    }
    let child = table
        .get_mut(key)
        .and_then(toml::Value::as_table_mut)
        .context("settings path crosses a non-table value")?;
    patch(child, &parts[1..], value)
}

fn changed_document(path: &Path, changes: &[Change]) -> Result<toml::Table> {
    let doc = match crate::platform::atomic::read_private(path)? {
        Some(bytes) => std::str::from_utf8(&bytes)
            .context("settings are not UTF-8")?
            .parse::<toml::Table>()
            .context("existing settings TOML is invalid; no changes saved")?,
        None => toml::Table::new(),
    };
    apply_changes(doc, changes)
}

fn apply_changes(mut doc: toml::Table, changes: &[Change]) -> Result<toml::Table> {
    for change in changes {
        let (path, value) = match change {
            Change::Set { path, value } | Change::Insert { path, value } => (path, Some(value)),
            Change::Remove { path } => (path, None),
        };
        let parts: Vec<_> = path.split('.').collect();
        ensure!(
            parts.iter().all(|p| !p.is_empty()
                && p.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')),
            "settings path must contain dotted bare table keys"
        );
        if matches!(change, Change::Insert { .. }) {
            let mut existing = doc.get(parts[0]);
            for part in &parts[1..] {
                existing = existing.and_then(|value| value.get(*part));
            }
            ensure!(
                existing.is_none(),
                "settings path `{path}` is already configured; no changes saved"
            );
        }
        // `edit_mode` moved to `[edit] mode`: write the canonical key and drop the legacy one so
        // validation does not reject the write and no duplicate remains.
        if path == "edit_mode" {
            patch(&mut doc, &["edit_mode"], None)?;
            patch(&mut doc, &["edit", "mode"], value)?;
        } else {
            patch(&mut doc, &parts, value)?;
        }
    }
    Ok(doc)
}

// Used by every publication path; previews check the same precondition without reserving it.
fn check_other_layer_inserts(layout: &Layout, scope: Scope, changes: &[Change]) -> Result<()> {
    let inserts: Vec<_> = changes
        .iter()
        .filter(|change| matches!(change, Change::Insert { .. }))
        .cloned()
        .collect();
    if !inserts.is_empty() {
        let other = &layout.config_files()[usize::from(scope == Scope::Global)];
        changed_document(other, &inserts)?;
    }
    Ok(())
}

pub fn save(layout: &Layout, scope: Scope, changes: &[Change]) -> Result<()> {
    layout.ensure_project_outside_storage()?;
    let files = layout.config_files();
    let selected = usize::from(scope == Scope::Project);
    let inserts = changes
        .iter()
        .any(|change| matches!(change, Change::Insert { .. }));
    let _lock = interactive_lock(&files[if inserts { 0 } else { selected }])?;
    let _project_lock = inserts.then(|| interactive_lock(&files[1])).transpose()?;
    check_other_layer_inserts(layout, scope, changes)?;
    let doc = changed_document(&files[selected], changes)?;
    write_private(&files[selected], toml::to_string_pretty(&doc)?.as_bytes())
}

/// Save the interactive first-run approval only when neither settings layer nor launch flags
/// chose a policy. The insert rechecks both saved layers under lock before publishing.
pub fn save_initial_interactive_approval(
    layout: &Layout,
    config: &mut crate::config::types::Config,
) -> Result<bool> {
    if config.setting_sources.get("approval") != Some(&"default") {
        return Ok(false);
    }
    save(
        layout,
        Scope::Global,
        &[Change::Insert {
            path: "approval".into(),
            value: "write".into(),
        }],
    )?;
    config.approval = crate::config::types::Approval::Write;
    config.setting_sources.insert("approval".into(), "global");
    Ok(true)
}

/// Atomically replace global shortcut overrides while preserving other configuration values.
pub fn save_keys(user_dir: &Path, keys: toml::Table) -> Result<()> {
    let path = user_dir.join("config.toml");
    let _lock = interactive_lock(&path)?;
    let doc = changed_document(
        &path,
        &[Change::Set {
            path: "keys".into(),
            value: toml::Value::Table(keys),
        }],
    )?;
    write_private(&path, toml::to_string_pretty(&doc)?.as_bytes())
}

/// Re-read, apply changes (including insert preconditions), validate, then atomically save.
pub fn save_config(
    layout: &Layout,
    scope: Scope,
    changes: &[Change],
) -> Result<crate::config::types::Config> {
    save_config_with_project_resets(layout, scope, changes, &[], None)
}

/// Reset a provider in the selected scope; Global also clears this project's override.
/// Keep an empty disabled record so built-ins and environment keys cannot reconnect it.
pub fn reset_provider(
    layout: &Layout,
    scope: Scope,
    id: &str,
) -> Result<crate::config::types::Config> {
    ensure!(
        !id.is_empty()
            && id.len() <= 64
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
        "invalid provider id"
    );
    let path = format!("providers.{id}");
    let mut reset = toml::Table::try_from(crate::llm::model_config::ProviderSpec {
        enabled: false,
        ..Default::default()
    })?;
    // Explicit empty overrides mask credential/transport fields inherited from Global.
    reset.insert("api_key_env".into(), "".into());
    reset.insert("api_key_envs".into(), toml::Value::Array(vec![]));
    reset.insert("headers".into(), toml::Value::Array(vec![]));
    reset.insert(
        "protocol".into(),
        crate::llm::model_config::ApiProtocol::builtin(id)
            .as_str()
            .into(),
    );
    save_config_with_project_resets(
        layout,
        scope,
        &[Change::Set {
            path: path.clone(),
            value: reset.into(),
        }],
        &[Change::Remove { path }],
        None,
    )
}

/// Explicit Global model choices clear only this project's override for the chosen role.
pub fn save_model_config(
    layout: &Layout,
    scope: Scope,
    changes: &[Change],
    role: &str,
) -> Result<crate::config::types::Config> {
    let resets = model_project_resets(role)?;
    save_config_with_project_resets(layout, scope, changes, &resets, None)
}

/// Validate the same future layers as `save_model_config`, without publishing or migrating files.
/// Save re-reads under its locks; a preview is not a reservation against concurrent edits.
pub fn preview_model_config(
    layout: &Layout,
    scope: Scope,
    changes: &[Change],
    role: &str,
) -> Result<crate::config::types::Config> {
    let resets = model_project_resets(role)?;
    let (_, config, _) = prepare_config(layout, scope, changes, &resets)?;
    Ok(config)
}

/// Preview a multi-setting setup without changing either layer or clearing project overrides.
pub fn preview_config(
    layout: &Layout,
    scope: Scope,
    changes: &[Change],
    overlay: &toml::Table,
) -> Result<crate::config::types::Config> {
    let (layers, _, _) = prepare_config(layout, scope, changes, &[])?;
    crate::config::types::Config::from_layers(layout, &layers[0], &layers[1], overlay)
}

/// Validate setup invariants in both persisted and session configuration before publishing.
/// Hold both layer locks so a project override cannot race the checked global save.
pub fn save_config_checked(
    layout: &Layout,
    scope: Scope,
    changes: &[Change],
    overlay: &toml::Table,
    check: impl Fn(&crate::config::types::Config) -> Result<()>,
) -> Result<()> {
    layout.ensure_project_outside_storage()?;
    let files = layout.config_files();
    let _global = interactive_lock(&files[0])?;
    let _project = interactive_lock(&files[1])?;
    let (layers, config, global) = prepare_config(layout, scope, changes, &[])?;
    check(&config)?;
    if let Some(global) = global {
        check(&global)?;
    }
    check(&crate::config::types::Config::from_layers(
        layout, &layers[0], &layers[1], overlay,
    )?)?;
    let selected = usize::from(scope == Scope::Project);
    write_private(
        &files[selected],
        toml::to_string_pretty(&layers[selected])?.as_bytes(),
    )
}

/// Inspect a coherent disk snapshot against writers using the settings store.
pub fn with_locked_layers<T>(
    layout: &Layout,
    read: impl FnOnce(&[toml::Table; 2]) -> Result<T>,
) -> Result<T> {
    layout.ensure_project_outside_storage()?;
    let files = layout.config_files();
    let _global = interactive_lock(&files[0])?;
    let _project = interactive_lock(&files[1])?;
    read(&[
        load_layer(layout, Scope::Global)?,
        load_layer(layout, Scope::Project)?,
    ])
}

/// Build the same single-layer candidate as publication. The caller must hold both layer locks
/// via `with_locked_layers` so cross-scope inserts are checked against the same snapshot.
pub fn candidate_config_layers(
    layout: &Layout,
    scope: Scope,
    before: &[toml::Table; 2],
    changes: &[Change],
) -> Result<[toml::Table; 2]> {
    check_other_layer_inserts(layout, scope, changes)?;
    let selected = usize::from(scope == Scope::Project);
    let mut after = before.clone();
    after[selected] = apply_changes(after[selected].clone(), changes)?;
    Ok(after)
}

/// Plan and check a single-layer publication against the exact before/after snapshots under both
/// layer locks. The caller validates the raw candidate and its resolved settings. No migrations
/// or other implicit changes are written, and neither a refusal nor an unchanged layer is saved.
pub fn update_config_checked<T>(
    layout: &Layout,
    scope: Scope,
    plan: impl FnOnce(&[toml::Table; 2]) -> Result<Vec<Change>>,
    check: impl FnOnce(&[toml::Table; 2], &[toml::Table; 2]) -> Result<T>,
) -> Result<T> {
    with_locked_layers(layout, |before| {
        let selected = usize::from(scope == Scope::Project);
        let after = candidate_config_layers(layout, scope, before, &plan(before)?)?;
        let result = check(before, &after)?;
        if before[selected] != after[selected] {
            write_private(
                &layout.config_files()[selected],
                toml::to_string_pretty(&after[selected])?.as_bytes(),
            )?;
        }
        Ok(result)
    })
}

/// Read-modify-write one project array (for example `verification.commands`) under both layer
/// locks, so a concurrent save cannot interleave. `update` sees the stored array and the
/// effective configuration it would replace (both layers, user entries included); an error from
/// `update` publishes nothing. The new project layer is validated with the same migrations and
/// effective-config checks as every save before it is written.
pub fn update_project_array(
    layout: &Layout,
    path: &str,
    update: impl FnOnce(&mut Vec<toml::Value>, &crate::config::types::Config) -> Result<()>,
) -> Result<crate::config::types::Config> {
    layout.ensure_project_outside_storage()?;
    let files = layout.config_files();
    let _global = interactive_lock(&files[0])?;
    let _project = interactive_lock(&files[1])?;
    let (layers, current, _) = prepare_config(layout, Scope::Project, &[], &[])?;
    let mut items = array_at(&layers[1], path)?;
    update(&mut items, &current)?;
    let (layers, config, _) = prepare_config(
        layout,
        Scope::Project,
        &[Change::Set {
            path: path.into(),
            value: toml::Value::Array(items),
        }],
        &[],
    )?;
    write_private(&files[1], toml::to_string_pretty(&layers[1])?.as_bytes())?;
    Ok(config)
}

/// The array stored at dotted `path`; absent is empty, any other value is refused.
fn array_at(table: &toml::Table, path: &str) -> Result<Vec<toml::Value>> {
    let mut parts = path.split('.');
    let mut found = parts.next().and_then(|first| table.get(first));
    for part in parts {
        found = found.and_then(|value| value.get(part));
    }
    match found {
        None => Ok(Vec::new()),
        Some(toml::Value::Array(items)) => Ok(items.clone()),
        Some(_) => anyhow::bail!("settings path `{path}` is not an array; no changes saved"),
    }
}

fn model_project_resets(role: &str) -> Result<Vec<Change>> {
    ensure!(
        crate::llm::model_config::ROLES
            .iter()
            .any(|(name, _)| *name == role),
        "unknown model role {role:?}"
    );
    let paths = if role == "main" {
        vec![
            "model".to_owned(),
            "provider".to_owned(),
            "endpoint".to_owned(),
            "model_profile".to_owned(),
            "context_window".to_owned(),
        ]
    } else {
        vec![format!("model_roles.{role}")]
    };
    Ok(paths
        .into_iter()
        .map(|path| Change::Remove { path })
        .collect())
}

/// The layers actually published by the canonical save transaction, not merely prepared/validated.
fn publication_layers(scope: Scope, project_resets: &[Change]) -> [bool; 2] {
    match scope {
        Scope::Global => [true, !project_resets.is_empty()],
        Scope::Project => [false, true],
    }
}

fn save_config_with_project_resets(
    layout: &Layout,
    scope: Scope,
    changes: &[Change],
    project_resets: &[Change],
    expected: Option<&[toml::Table; 2]>,
) -> Result<crate::config::types::Config> {
    layout.ensure_project_outside_storage()?;
    let files = layout.config_files();
    let selected = if scope == Scope::Global { 0 } else { 1 };
    // Conditional inserts inspect both layers, always locking global before project.
    let inserts = changes
        .iter()
        .any(|change| matches!(change, Change::Insert { .. }));
    let reset_project = publication_layers(scope, project_resets) == [true, true];
    let both = inserts || reset_project || expected.is_some();
    let _lock = interactive_lock(&files[if both { 0 } else { selected }])?;
    let _project_lock = both.then(|| interactive_lock(&files[1])).transpose()?;
    if let Some(expected) = expected {
        ensure!(
            load_layer(layout, Scope::Global)? == expected[0]
                && load_layer(layout, Scope::Project)? == expected[1],
            "Model settings changed since review; select the model again. No settings saved."
        );
    }
    let (layers, config, _) = prepare_config(layout, scope, changes, project_resets)?;
    let selected_bytes = toml::to_string_pretty(&layers[selected])?;
    if reset_project {
        let project_bytes = toml::to_string_pretty(&layers[1])?;
        publish_model_layers(
            &files,
            [selected_bytes.as_bytes(), project_bytes.as_bytes()],
            write_private,
        )?;
    } else {
        write_private(&files[selected], selected_bytes.as_bytes())?;
    }
    Ok(config)
}

/// A repair (notably an orphan embedding override) can depend on the absence of a
/// setting in the other layer. If either source changed, defer until the next load
/// rather than applying a stale repair to settings we never validated.
pub(super) fn publish_migrations(
    layout: &Layout,
    originals: &[Option<Vec<u8>>; 2],
    layers: &[toml::Table; 2],
    changed: [bool; 2],
) -> Result<bool> {
    let files = layout.config_files();
    let _global = interactive_lock(&files[0])?;
    let _project = interactive_lock(&files[1])?;
    for (path, original) in files.iter().zip(originals) {
        if crate::platform::atomic::read_private(path)?.as_ref() != original.as_ref() {
            return Ok(false);
        }
    }
    for (index, path) in files.iter().enumerate() {
        if changed[index] {
            write_private(path, toml::to_string_pretty(&layers[index])?.as_bytes())?;
            eprintln!(
                "Migrated configuration {} to the current settings format.",
                path.display()
            );
        }
    }
    Ok(true)
}

/// Both locks remain held while publication and any compensating writes are reconciled.
fn publish_model_layers(
    files: &[PathBuf; 2],
    bytes: [&[u8]; 2],
    mut write: impl FnMut(&Path, &[u8]) -> Result<()>,
) -> Result<()> {
    let originals = [
        crate::platform::atomic::read_private(&files[0])?,
        crate::platform::atomic::read_private(&files[1])?,
    ];
    for index in 0..2 {
        if let Err(error) = write(&files[index], bytes[index]) {
            // A private write may fail after rename. Compensate BOTH layers, including
            // the failed publication, and never let one rollback failure skip the other.
            let mut failures = Vec::new();
            for layer in (0..=index).rev() {
                let restored = match &originals[layer] {
                    Some(original) => write(&files[layer], original),
                    None => remove_model_layer(&files[layer]),
                };
                if let Err(rollback) = restored {
                    failures.push(format!("{}: {rollback:#}", files[layer].display()));
                }
            }
            if !failures.is_empty() {
                return Err(error.context(format!(
                    "model settings publication failed; rollback durability uncertain ({}); settings may have changed; reload both layers before retrying",
                    failures.join("; ")
                )));
            }
            return Err(error.context(
                "model settings publication failed; both original settings layers restored",
            ));
        }
    }
    Ok(())
}

fn remove_model_layer(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    // An absent original is restored only once removal is durable too.
    #[cfg(unix)]
    platform_fs::sync_file(&File::open(
        path.parent().context("settings path has no parent")?,
    )?)?;
    Ok(())
}

/// A catalog install adds a standalone server; it need not repair older global MCP fragments
/// that load only because the project supplies their transport. For the standalone validation
/// view only, treat those existing fragments as dormant. The merged config still validates as
/// written, and no other fields or entries are exempt from validation.
fn standalone_mcp_install_view(global: &toml::Table, project: &toml::Table) -> toml::Table {
    let mut standalone = global.clone();
    if let (Some(global), Some(project)) = (
        standalone
            .get_mut("mcp")
            .and_then(toml::Value::as_table_mut),
        project.get("mcp").and_then(toml::Value::as_table),
    ) {
        for (name, entry) in global {
            let (Some(entry), Some(project_entry)) = (entry.as_table_mut(), project.get(name))
            else {
                continue;
            };
            let missing = |key| entry.get(key).is_none_or(|v| v.as_str() == Some(""));
            if missing("program")
                && !entry.contains_key("url")
                && entry
                    .get("enabled")
                    .is_none_or(|v| v.as_bool() == Some(true))
                && ["program", "url"].into_iter().any(|key| {
                    project_entry
                        .get(key)
                        .and_then(toml::Value::as_str)
                        .is_some_and(|s| !s.is_empty())
                })
            {
                entry.insert("enabled".into(), false.into());
            }
        }
    }
    standalone
}

type PreparedConfig = (
    [toml::Table; 2],
    crate::config::types::Config,
    Option<crate::config::types::Config>,
);

fn prepare_config(
    layout: &Layout,
    scope: Scope,
    changes: &[Change],
    project_resets: &[Change],
) -> Result<PreparedConfig> {
    layout.ensure_project_outside_storage()?;
    let selected = if scope == Scope::Global { 0 } else { 1 };
    check_other_layer_inserts(layout, scope, changes)?;
    let mut layers: [toml::Table; 2] = Default::default();
    for (index, path) in layout.config_files().iter().enumerate() {
        let edits = if index == selected { changes } else { &[] };
        let mut layer = changed_document(path, edits)?;
        crate::config::migrate_memory_tool_table(&mut layer);
        crate::config::migrate_edit_configuration(&mut layer);
        crate::config::migrate_model_role_table(&mut layer);
        crate::config::migrate_removed_settings(&mut layer);
        crate::config::migrate_merged_integrations(&mut layer);
        if scope == Scope::Global && index == 1 {
            // Clear canonical roles after migrating legacy assignments too.
            for reset in project_resets {
                if let Change::Remove { path } = reset {
                    patch(&mut layer, &path.split('.').collect::<Vec<_>>(), None)?;
                }
            }
        }
        layers[index] = layer;
    }
    let global = if scope == Scope::Global {
        // A project override must not hide an invalid default for other projects. For pure
        // MCP inserts, cross-layer insert preconditions guarantee the new names are absent
        // from the project, so the standalone view only adjusts pre-existing entries.
        let mcp_install = !changes.is_empty()
            && changes.iter().all(|change| {
                matches!(change, Change::Insert { path, .. }
                if path.strip_prefix("mcp.").is_some_and(|name| !name.contains('.')))
            });
        let view = mcp_install.then(|| standalone_mcp_install_view(&layers[0], &layers[1]));
        Some(crate::config::types::Config::from_layers(
            layout,
            view.as_ref().unwrap_or(&layers[0]),
            &toml::Table::new(),
            &toml::Table::new(),
        )?)
    } else {
        None
    };
    let config = crate::config::types::Config::from_layers(
        layout,
        &layers[0],
        &layers[1],
        &toml::Table::new(),
    )?;
    Ok((layers, config, global))
}

/// One config layer as stored on disk (empty when the file does not exist). Used to show whether a
/// value comes from the global file, the project file, or the built-in default.
pub fn load_layer(layout: &Layout, scope: Scope) -> Result<toml::Table> {
    let path = &layout.config_files()[if scope == Scope::Global { 0 } else { 1 }];
    match crate::platform::atomic::read_private(path)? {
        Some(bytes) => Ok(std::str::from_utf8(&bytes)
            .context("settings are not UTF-8")?
            .parse::<toml::Table>()
            .context("settings TOML is invalid")?),
        None => Ok(toml::Table::new()),
    }
}

/// Resolve disk layers plus CLI overrides without migrating or rewriting disk configuration.
pub fn load_config(layout: &Layout, overlay: &toml::Table) -> Result<crate::config::types::Config> {
    load_session_config(layout, overlay, None)
}

/// [`load_config`] with a running session's own model choices kept over the files' model keys.
pub fn load_session_config(
    layout: &Layout,
    overlay: &toml::Table,
    models: Option<&SessionModels>,
) -> Result<crate::config::types::Config> {
    let layers = [
        load_layer(layout, Scope::Global)?,
        load_layer(layout, Scope::Project)?,
    ];
    resolve_layers(layout, &layers, overlay, models)
}

/// The raw merged settings table (both files plus CLI overrides) that loading starts from.
pub fn load_merged(layout: &Layout, overlay: &toml::Table) -> Result<toml::Table> {
    Ok(crate::config::merged_layers(
        &load_layer(layout, Scope::Global)?,
        &load_layer(layout, Scope::Project)?,
        overlay,
    ))
}

fn resolve_layers(
    layout: &Layout,
    layers: &[toml::Table; 2],
    overlay: &toml::Table,
    models: Option<&SessionModels>,
) -> Result<crate::config::types::Config> {
    crate::config::types::Config::from_session_layers(
        layout, &layers[0], &layers[1], overlay, models,
    )
}

/// Last validated external layers. Failed reads/parses retain that layer; a failed complete
/// validation retains the last good effective configuration, never writes defaults to disk.
pub struct SettingsReload {
    layers: Option<[toml::Table; 2]>,
    settings: crate::config::settings::Settings,
}

impl SettingsReload {
    pub fn new(
        layout: &Layout,
        overlay: &toml::Table,
        config: &crate::config::types::Config,
    ) -> Self {
        let layers = (|| -> Result<_> {
            let layers = [
                load_layer(layout, Scope::Global)?,
                load_layer(layout, Scope::Project)?,
            ];
            resolve_layers(layout, &layers, overlay, None)?;
            Ok(layers)
        })()
        .ok();
        Self {
            layers,
            settings: crate::config::settings::Settings::new(config.clone())
                .expect("SettingsReload starts from validated configuration"),
        }
    }
    pub fn config(&self) -> &crate::config::types::Config {
        self.settings.snapshot().config()
    }

    pub fn snapshot(&self) -> &crate::config::settings::Snapshot {
        self.settings.snapshot()
    }
    pub fn subscribe(&mut self) -> crate::config::settings::Subscription {
        self.settings.subscribe()
    }

    /// Re-read both files. `models` keeps a running session's own model choices over the files'.
    pub fn reload(
        &mut self,
        layout: &Layout,
        overlay: &toml::Table,
        models: Option<&SessionModels>,
    ) -> (crate::config::types::Config, Vec<String>) {
        let files = layout.config_files();
        let mut diagnostics = Vec::new();
        let mut candidate = self.layers.clone().unwrap_or_default();
        let mut readable = [false; 2];
        for (index, scope) in [Scope::Global, Scope::Project].into_iter().enumerate() {
            match load_layer(layout, scope) {
                Ok(layer) => {
                    candidate[index] = layer;
                    readable[index] = true;
                }
                Err(error) => diagnostics.push(format!(
                    "{}: {error:#}; keeping last good settings",
                    files[index].display()
                )),
            }
        }
        // If startup raced an invalid edit, there is no trustworthy layer baseline yet.
        if self.layers.is_none() && !readable.iter().all(|value| *value) {
            return (self.settings.snapshot().config().clone(), diagnostics);
        }
        match resolve_layers(layout, &candidate, overlay, models) {
            Ok(config) => {
                self.layers = Some(candidate);
                if let Err(error) = self.settings.publish(config) {
                    diagnostics.push(format!(
                        "Settings publication failed: {error:#}; keeping last good settings"
                    ));
                }
            }
            Err(error) => {
                diagnostics.push(format!(
                    "Merged settings from {} and {}: {error:#}; invalid changes were not applied",
                    files[0].display(),
                    files[1].display()
                ));
                // Every accepted independent replacement validates all layers plus CLI.
                if let Some(mut good) = self.layers.clone() {
                    for index in 0..2 {
                        if !readable[index] || candidate[index] == good[index] {
                            continue;
                        }
                        let mut trial = good.clone();
                        trial[index] = candidate[index].clone();
                        if let Ok(config) = resolve_layers(layout, &trial, overlay, models) {
                            good = trial;
                            if let Err(error) = self.settings.publish(config) {
                                diagnostics.push(format!("Settings publication failed: {error:#}; keeping last good settings"));
                            }
                        }
                    }
                    self.layers = Some(good);
                }
            }
        }
        (self.settings.snapshot().config().clone(), diagnostics)
    }
}

// Remember exactly what this process loaded/saved, so another session's appended
// submissions are preserved without mistaking its records for our new submissions.
static HISTORY_BASELINES: LazyLock<Mutex<BTreeMap<PathBuf, Vec<String>>>> =
    LazyLock::new(|| Mutex::new(BTreeMap::new()));
fn history_path(layout: &Layout) -> Result<PathBuf> {
    layout.ensure_project_outside_storage()?;
    Ok(layout.state_dir.join("prompt-history.json"))
}
fn history_read(path: &Path) -> Result<Vec<String>> {
    match crate::platform::atomic::read_private(path)? {
        None => Ok(Vec::new()),
        Some(bytes) => serde_json::from_slice(&bytes)
            .map_err(|_| anyhow::anyhow!("submitted prompt history is invalid JSON")),
    }
}
fn bound(history: &mut Vec<String>, limit: usize) {
    history.retain(|s| !s.trim().is_empty());
    history.dedup();
    // 0 means "unlimited" in config, but the file is still capped: an unbounded file would
    // exceed MAX_FILE_BYTES, after which reads fail and history silently stops persisting.
    let cap = if limit == 0 {
        MAX_HISTORY
    } else {
        limit.min(MAX_HISTORY)
    };
    let excess = history.len().saturating_sub(cap);
    history.drain(..excess);
    // JSON escaping can make a prompt six times larger than its UTF-8 text. Charge the
    // actual serialized string, its comma, and the enclosing array before publication.
    let mut bytes = 2usize;
    let mut start = history.len();
    for (index, prompt) in history.iter().enumerate().rev() {
        let encoded = serde_json::to_vec(prompt).expect("serializing a string cannot fail");
        let cost = encoded.len() + usize::from(start < history.len());
        if bytes.saturating_add(cost) > crate::platform::atomic::PRIVATE_LIMIT {
            break;
        }
        bytes += cost;
        start = index;
    }
    history.drain(..start);
}
pub fn load_history(layout: &Layout, limit: usize) -> Result<Vec<String>> {
    let path = history_path(layout)?;
    let mut baselines = HISTORY_BASELINES
        .lock()
        .map_err(|_| anyhow::anyhow!("history lock is poisoned"))?;
    let _lock = interactive_lock(&path)?;
    let mut history = history_read(&path)?;
    bound(&mut history, limit);
    baselines.insert(path, history.clone());
    Ok(history)
}
pub fn save_history(layout: &Layout, history: &[String], limit: usize) -> Result<()> {
    let path = history_path(layout)?;
    let mut baselines = HISTORY_BASELINES
        .lock()
        .map_err(|_| anyhow::anyhow!("history lock is poisoned"))?;
    let _lock = interactive_lock(&path)?;
    let mut disk = history_read(&path)?;
    let baseline = baselines.get(&path).map(Vec::as_slice).unwrap_or(&disk);
    // Editors may have trimmed the oldest entries. Match their retained prefix
    // against a suffix of the baseline, then append only new submissions.
    let overlap = (0..=baseline.len().min(history.len()))
        .rev()
        .find(|&n| baseline[baseline.len() - n..] == history[..n])
        .unwrap_or(0);
    disk.extend(history[overlap..].iter().cloned());
    bound(&mut disk, limit);
    write_private(&path, &serde_json::to_vec(&disk)?)?;
    baselines.insert(path, history.to_vec());
    Ok(())
}

#[cfg(test)]
mod tests;
