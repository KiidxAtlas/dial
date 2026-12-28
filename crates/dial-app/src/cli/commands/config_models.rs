//! `dial config` and `dial models`: config and model commands over Dial's settings
//! store (`config::settings_store`) and model catalog (`llm::catalog`).
//!
//! Not implemented (no Dial subsystem): `config init-xdg` (Dial stores state under
//! `DIAL_HOME`, not XDG), `models refresh` (the catalog is local discovery only),
//! and the `--config` overlay flag.

use crate::cli::models_recommend;
use crate::cli::out::{self, Column, Fit, Role, Style};
use crate::config::paths::Layout;
use crate::config::settings_store::{self, Change, Scope};
use crate::config::types::Config;
use crate::llm::catalog::{self, ModelEntry};
use crate::llm::model_config::ModelSelection;
use anyhow::{Context, Result, bail, ensure};
use clap::{Args, Subcommand};
use std::path::Path;

#[derive(Args, Debug, Clone)]
pub struct ConfigArgs {
    #[command(subcommand)]
    pub action: Option<ConfigAction>,
    /// Emit JSON (`list`, `get`).
    #[arg(long, global = true)]
    pub json: bool,
}

#[derive(Subcommand, Debug, Clone)]
pub enum ConfigAction {
    /// List effective settings and where each comes from; credentials are redacted (default).
    List {
        /// Only settings that are not the built-in default.
        #[arg(long)]
        changed: bool,
    },
    /// Print one setting by dotted key.
    Get {
        /// Dotted setting key, e.g. `ui.theme`, or a table such as `ui`.
        key: String,
    },
    /// Set a setting. The value is parsed as TOML; anything that does not parse is a string.
    Set {
        /// Dotted setting key, e.g. `ui.theme`.
        key: String,
        /// Negative numbers are accepted as values (`config set key -1`).
        #[arg(allow_hyphen_values = true)]
        value: String,
        /// Write the project file instead of the global file.
        #[arg(long)]
        project: bool,
    },
    /// Remove a setting from the global file (or the project file with `--project`).
    Reset {
        /// Dotted setting key, e.g. `ui.theme`.
        key: String,
        /// Remove it from the project file instead of the global file.
        #[arg(long)]
        project: bool,
        /// Show the value that would be removed without removing it.
        #[arg(long)]
        dry_run: bool,
    },
    /// Open a settings file in $VISUAL or $EDITOR, then check it.
    Edit {
        /// Open the project file instead of the global file.
        #[arg(long)]
        project: bool,
    },
    /// Show the config files and state directories.
    Path,
    /// Generate the authoritative settings reference (Markdown, or JSON with --json).
    Reference,
}

#[derive(Args, Debug, Clone)]
pub struct ModelsArgs {
    #[command(subcommand)]
    pub action: Option<ModelsAction>,
    /// List only models whose provider or name contains this.
    pub filter: Vec<String>,
    /// Print JSON. A JSON list always includes every kind of model.
    #[arg(long, global = true)]
    pub json: bool,
    /// Include embedding, image, audio and unavailable models in the list.
    #[arg(long, global = true)]
    pub all: bool,
    /// Filter by the model's declared purpose (unknown means no type metadata was reported).
    #[arg(long, global = true, value_parser = ["chat", "embedding", "rerank", "image", "audio", "unknown"])]
    pub kind: Option<String>,
}

#[derive(Subcommand, Debug, Clone, PartialEq)]
pub enum ModelsAction {
    /// List the chat models you can use now (default).
    #[command(alias = "ls")]
    List {
        /// Show only models whose provider or name contains this.
        filter: Vec<String>,
    },
    /// Find models by provider or name.
    Find {
        /// Text to look for in the provider or name.
        #[arg(required = true)]
        pattern: Vec<String>,
    },
    /// Check which models can generate images and remember the result.
    Check {
        /// Check only models whose provider or name contains this.
        filter: Vec<String>,
    },
    /// Estimate which downloaded local models fit in memory.
    Recommend {
        /// Context length in tokens (default: configured context, else 32768).
        #[arg(long)]
        context: Option<u64>,
        /// Quantized KV-cache bits (2, 3, 4, 6 or 8); default fp16.
        #[arg(long)]
        kv_bits: Option<u8>,
        /// Memory in GiB instead of the detected amount.
        #[arg(long)]
        memory_gb: Option<f64>,
    },
    /// Show each local model's speed, memory fit, adapter and gate.
    Status,
    #[command(hide = true)]
    Refresh,
}

/// Credential-bearing keys. `*_env` names an environment variable, not a secret.
pub fn is_secret_key(key: &str) -> bool {
    let key = key.to_ascii_lowercase().replace('-', "_");
    if key.ends_with("_env") {
        return false;
    }
    key.split('.').any(|part| {
        [
            "api_key",
            "apikey",
            "secret",
            "password",
            "credential",
            "authorization",
        ]
        .iter()
        .any(|needle| part.contains(needle))
            || part == "token"
            || part.ends_with("_token")
            || matches!(part, "cookie" | "cookies")
    })
}

/// Flattens nested tables to dotted keys. Arrays and scalars are leaves.
pub fn flatten(table: &toml::Table) -> Vec<(String, toml::Value)> {
    fn walk(prefix: &str, table: &toml::Table, out: &mut Vec<(String, toml::Value)>) {
        for (key, value) in table {
            let path = if prefix.is_empty() {
                key.clone()
            } else {
                format!("{prefix}.{key}")
            };
            match value {
                toml::Value::Table(inner) => walk(&path, inner, out),
                other => out.push((path, other.clone())),
            }
        }
    }
    let mut out = Vec::new();
    walk("", table, &mut out);
    out
}

/// Resolves a dotted key through nested tables.
pub fn lookup<'a>(table: &'a toml::Table, key: &str) -> Option<&'a toml::Value> {
    crate::config::schema::get(table, key)
}

/// Parses a `config set` value as a TOML scalar or inline value. Text that is not valid TOML is a
/// string. A value with extra top-level assignments (for example `1` followed by `other = 2` on the
/// next line) is an error rather than being silently truncated to its first line.
pub fn parse_value_checked(raw: &str) -> Result<toml::Value> {
    match toml::from_str::<toml::Table>(&format!("value = {raw}")) {
        Ok(mut table) => {
            let value = table.remove("value");
            if table.is_empty() {
                Ok(value.unwrap_or_else(|| toml::Value::String(raw.to_owned())))
            } else {
                let mut extra: Vec<&str> = table.keys().map(String::as_str).collect();
                extra.sort_unstable();
                bail!(
                    "the value holds more than one TOML assignment (extra: {}); set one value per command",
                    extra.join(", ")
                )
            }
        }
        Err(_) => Ok(toml::Value::String(raw.to_owned())),
    }
}

/// Lenient form of [`parse_value_checked`] for callers that cannot report an error: text with extra
/// assignments is kept whole as a string, never truncated.
pub fn parse_value(raw: &str) -> toml::Value {
    parse_value_checked(raw).unwrap_or_else(|_| toml::Value::String(raw.to_owned()))
}

/// Applies the same in-memory migrations `Config::load` applies to one layer (nothing is written),
/// so legacy keys such as retired model roles are displayed in their current form.
#[cfg(test)]
fn migrate_for_display(mut table: toml::Table) -> toml::Table {
    crate::config::migrate_memory_tool_table(&mut table);
    crate::config::migrate_edit_configuration(&mut table);
    crate::config::migrate_model_role_table(&mut table);
    crate::config::migrate_removed_settings(&mut table);
    table
}

fn merged(layout: &Layout, overlay: &toml::Table) -> Result<toml::Table> {
    // Use the runtime resolver: migrations, defaults and append/deduplicate hooks all match.
    Ok(toml::Table::try_from(settings_store::load_config(
        layout, overlay,
    )?)?)
}

fn scope(project: bool) -> Scope {
    if project {
        Scope::Project
    } else {
        Scope::Global
    }
}

/// Redact recursively, including `config get` of a whole table or an array of inline tables.
fn redacted_value(key: &str, value: &toml::Value) -> toml::Value {
    if is_secret_key(key) {
        return "<redacted>".into();
    }
    match value {
        toml::Value::Table(table) => {
            let secret_header = table
                .get("name")
                .and_then(toml::Value::as_str)
                .is_some_and(is_secret_key);
            toml::Value::Table(
                table
                    .iter()
                    .map(|(name, value)| {
                        let value = if secret_header && name == "value" {
                            "<redacted>".into()
                        } else {
                            redacted_value(&format!("{key}.{name}"), value)
                        };
                        (name.clone(), value)
                    })
                    .collect(),
            )
        }
        toml::Value::Array(values) => {
            toml::Value::Array(values.iter().map(|v| redacted_value(key, v)).collect())
        }
        other => other.clone(),
    }
}

fn display_value(key: &str, value: &toml::Value) -> String {
    let shown = redacted_value(key, value);
    if shown.as_str() == Some("<redacted>") {
        "<redacted>".into()
    } else {
        shown.to_string()
    }
}

/// Checks that need more than the value's type: the theme a theme setting names must load, and a
/// status-line list may name only known segments. Only writes are checked; loading stays lenient.
pub(crate) fn check_written_value(user_dir: &Path, key: &str, value: &toml::Value) -> Result<()> {
    crate::config::schema::check_status_segments(key, value).map_err(anyhow::Error::msg)?;
    if let ("ui.theme" | "ui.theme_dark" | "ui.theme_light", Some(name)) = (key, value.as_str()) {
        crate::ui::theme::ThemeManager::check_name(user_dir, name, key == "ui.theme")
            .map_err(|error| anyhow::anyhow!("{key}: {error}"))?;
    }
    Ok(())
}

pub fn run_config_with_overlay(
    cwd: &Path,
    args: &ConfigArgs,
    overlay: Option<toml::Table>,
) -> Result<i32> {
    let overlay = overlay.unwrap_or_default();
    if matches!(args.action, Some(ConfigAction::Reference)) {
        if args.json {
            let mut reference = crate::config::settings::reference();
            if let Some(object) = reference.as_object_mut() {
                object.insert(
                    "resources".into(),
                    serde_json::json!(crate::tools::integrations::resources::DESCRIPTORS),
                );
                object.insert(
                    "native_tools".into(),
                    crate::tools::schemas(
                        crate::config::tools::BUILTIN,
                        crate::config::types::EditMode::default(),
                    )
                    .expect("built-in schemas are valid")
                    .into(),
                );
            }
            crate::cli::out::json(&reference)?;
        } else {
            print!("{}", crate::config::settings::reference_markdown());
        }
        return Ok(0);
    }
    let layout = Layout::discover(cwd)?;
    match args
        .action
        .clone()
        .unwrap_or(ConfigAction::List { changed: false })
    {
        ConfigAction::List { changed } => {
            let mut rows = sourced_settings(&layout, &overlay)?;
            rows.retain(|row| !changed || !matches!(row.source, "default" | "derived"));
            let style = Style::stdout();
            if args.json {
                let settings: Vec<_> = rows
                    .iter()
                    .map(|row| {
                        let shown = redacted_value(&row.key, &row.value);
                        Ok(serde_json::json!({
                            "key": row.key, "value": serde_json::to_value(&shown)?,
                            "redacted": shown != row.value, "source": row.source,
                        }))
                    })
                    .collect::<Result<_>>()?;
                out::json(&serde_json::json!({ "settings": settings }))?;
            } else if style.width.is_none() {
                // Piped output keeps one `key = value` per line.
                for row in &rows {
                    println!("{} = {}", row.key, display_value(&row.key, &row.value));
                }
            } else if rows.is_empty() {
                println!("Every setting is the built-in default.");
            } else {
                out::page(&settings_table(&style, &rows));
                if !changed {
                    out::hint("\nOnly what you changed: `dial config list --changed`");
                }
            }
        }
        ConfigAction::Get { key } => {
            let table = merged(&layout, &overlay)?;
            let value = lookup(&table, &key).ok_or_else(|| unknown_setting(&key, &table))?;
            if args.json {
                let shown = serde_json::to_value(redacted_value(&key, value))?;
                crate::cli::out::json(&serde_json::json!({ "key": key, "value": shown }))?;
            } else if let toml::Value::Table(table) = value {
                // A whole table prints one `key = value` line per setting, like `config` does.
                for (name, value) in flatten(table) {
                    let name = format!("{key}.{name}");
                    println!("{name} = {}", display_value(&name, &value));
                }
            } else {
                println!("{}", display_value(&key, value));
            }
        }
        ConfigAction::Set {
            key,
            value,
            project,
        } => {
            let scope = scope(project);
            set_setting(&layout, &overlay, &key, parse_value_checked(&value)?, scope)?;
            println!("set {key} in {}", scope_name(scope));
        }
        ConfigAction::Reset {
            key,
            project,
            dry_run,
        } => {
            let scope = scope(project);
            let layer = settings_store::load_layer(&layout, scope)?;
            if dry_run && let Some(value) = lookup(&layer, &key) {
                println!("Would remove {key} = {value} from {}", scope_name(scope));
                return Ok(0);
            }
            if !reset_setting(&layout, &key, scope)? {
                println!(
                    "{key} is not set in {}; nothing to reset",
                    scope_name(scope)
                );
                return Ok(0);
            }
            println!("reset {key} in {}", scope_name(scope));
        }
        ConfigAction::Edit { project } => {
            let [global, local] = layout.config_files();
            let path = if project { local } else { global };
            let Some(editor) = crate::editor::configured() else {
                bail!(
                    "set $VISUAL or $EDITOR to choose an editor; the file is {}",
                    path.display()
                );
            };
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let status = crate::editor::open(&editor, &path)
                .with_context(|| format!("could not start {editor}"))?;
            ensure!(status.success(), "{editor} exited with {status}");
            Config::load(&layout, None).with_context(|| {
                format!(
                    "{} was saved but Dial cannot use it; run `dial config edit{}` to fix it",
                    path.display(),
                    if project { " --project" } else { "" }
                )
            })?;
            println!("Settings are valid: {}", path.display());
        }
        ConfigAction::Path => {
            let [global, project] = layout.config_files();
            println!("global config: {}", global.display());
            println!("project config: {}", project.display());
            println!("user dir: {}", layout.user_dir.display());
            println!("state dir: {}", layout.state_dir.display());
        }
        ConfigAction::Reference => unreachable!("reference does not load operator configuration"),
    }
    Ok(0)
}

struct SourcedSetting {
    key: String,
    value: toml::Value,
    /// `default`, `global`, `project`, `command line`, or `derived` from other settings.
    source: &'static str,
}

fn sourced_settings(layout: &Layout, overlay: &toml::Table) -> Result<Vec<SourcedSetting>> {
    let global = settings_store::load_layer(layout, Scope::Global)?;
    let project = settings_store::load_layer(layout, Scope::Project)?;
    let defaults = toml::Table::try_from(Config::default())?;
    Ok(flatten(&merged(layout, overlay)?)
        .into_iter()
        .map(|(key, value)| {
            let source = if lookup(overlay, &key).is_some() {
                "command line"
            } else if lookup(&project, &key).is_some() {
                "project"
            } else if lookup(&global, &key).is_some() {
                "global"
            } else if lookup(&defaults, &key) == Some(&value) {
                "default"
            } else {
                "derived"
            };
            SourcedSetting { key, value, source }
        })
        .collect())
}

/// One section per top-level table, with the few top-level keys first.
fn settings_table(style: &Style, rows: &[SourcedSetting]) -> String {
    const COLUMNS: [Column; 3] = [
        Column::new("SETTING")
            .role(Role::Accent)
            .fit(Fit::Middle(20)),
        Column::new("VALUE").fit(Fit::Start(12)),
        Column::new("SOURCE").role(Role::Muted).drop_at(1),
    ];
    let mut sections: std::collections::BTreeMap<&str, Vec<[String; 3]>> = Default::default();
    for row in rows {
        let section = row.key.split_once('.').map_or("", |(section, _)| section);
        sections.entry(section).or_default().push([
            row.key.clone(),
            crate::ui::text::one_line(&display_value(&row.key, &row.value)),
            row.source.to_owned(),
        ]);
    }
    sections
        .values()
        .map(|rows| out::table(style, &COLUMNS, rows))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Every effective setting as `{key, value, redacted}` with credentials redacted. Shared by
/// `dial config list --json` and the RPC `get_settings` method.
pub(crate) fn setting_entries(
    layout: &Layout,
    overlay: &toml::Table,
) -> Result<Vec<serde_json::Value>> {
    flatten(&merged(layout, overlay)?)
        .iter()
        .map(|(key, value)| {
            let shown = redacted_value(key, value);
            Ok(serde_json::json!({
                "key": key,
                "value": serde_json::to_value(&shown)?,
                "redacted": shown != *value,
            }))
        })
        .collect()
}

/// One effective setting (a scalar or a whole table), redacted like `dial config get --json`.
pub(crate) fn setting_value(
    layout: &Layout,
    overlay: &toml::Table,
    key: &str,
) -> Result<serde_json::Value> {
    let table = merged(layout, overlay)?;
    let value = lookup(&table, key).ok_or_else(|| unknown_setting(key, &table))?;
    Ok(serde_json::to_value(redacted_value(key, value))?)
}

/// Validates and saves one setting exactly as `dial config set` does: schema coercion and range
/// checks, write-only checks (themes, status segments), then a validated layer publication.
pub(crate) fn set_setting(
    layout: &Layout,
    overlay: &toml::Table,
    key: &str,
    value: toml::Value,
    scope: Scope,
) -> Result<()> {
    save_settings(layout, overlay, [(key.to_owned(), value)], scope)
}

/// Validate all values through the single-setting path, then publish the layer once.
pub(crate) fn save_settings(
    layout: &Layout,
    overlay: &toml::Table,
    entries: impl IntoIterator<Item = (String, toml::Value)>,
    scope: Scope,
) -> Result<()> {
    let current = merged(layout, overlay)?;
    let changes = checked_changes(layout, &current, entries)?;
    settings_store::save_config(layout, scope, &changes).map_err(|error| {
        if let [Change::Set { path, .. }] = changes.as_slice() {
            unknown_key_error(error, path, &current)
        } else {
            error
        }
    })?;
    Ok(())
}

/// Check entries against the caller's settings snapshot without publishing.
pub(crate) fn checked_changes(
    layout: &Layout,
    current: &toml::Table,
    entries: impl IntoIterator<Item = (String, toml::Value)>,
) -> Result<Vec<Change>> {
    entries
        .into_iter()
        .map(|(key, value)| {
            let value = crate::config::schema::coerce_value(current, &key, value);
            crate::config::schema::check_value_for(current, &key, &value)
                .map_err(anyhow::Error::msg)?;
            check_written_value(&layout.user_dir, &key, &value)?;
            Ok(Change::Set { path: key, value })
        })
        .collect()
}

/// Removes one setting from a layer as `dial config reset` does. Returns `false` (and writes
/// nothing) when the layer does not set it.
pub(crate) fn reset_setting(layout: &Layout, key: &str, scope: Scope) -> Result<bool> {
    if lookup(&settings_store::load_layer(layout, scope)?, key).is_none() {
        return Ok(false);
    }
    settings_store::save_config(
        layout,
        scope,
        &[Change::Remove {
            path: key.to_owned(),
        }],
    )?;
    Ok(true)
}

/// Replaces the configuration loader's "unknown field" error (which lists every field of the
/// table) with a short message naming the key and the closest known setting.
fn unknown_key_error(error: anyhow::Error, key: &str, current: &toml::Table) -> anyhow::Error {
    // Only an unknown field named by this key: an unrelated defect elsewhere keeps its own error.
    let text = format!("{error:#}");
    if !key
        .split('.')
        .any(|part| text.contains(&format!("unknown field `{part}`")))
    {
        return error;
    }
    unknown_setting(key, current)
}

/// The one wording for a key Dial does not know, for `config get`, `set` and their RPC methods.
fn unknown_setting(key: &str, current: &toml::Table) -> anyhow::Error {
    let known: Vec<String> = crate::config::schema::registry()
        .iter()
        .map(|def| def.path.to_owned())
        .chain(flatten(current).into_iter().map(|(name, _)| name))
        .collect();
    match closest_key(key, &known) {
        Some(near) => anyhow::anyhow!(
            "unknown setting {key:?}; did you mean {near:?}? `dial config` lists every setting"
        ),
        None => anyhow::anyhow!("unknown setting {key:?}; `dial config` lists every setting"),
    }
}

/// The known key nearest to `key`: an exact case-insensitive match, a key ending in `.key`, or
/// the smallest edit distance within a quarter of the key's length (at least 2).
fn closest_key<'a>(key: &str, known: &'a [String]) -> Option<&'a str> {
    let lower = key.to_ascii_lowercase();
    if let Some(exact) = known.iter().find(|name| name.to_ascii_lowercase() == lower) {
        return Some(exact);
    }
    let suffix = format!(".{lower}");
    if let Some(tail) = known
        .iter()
        .find(|name| name.to_ascii_lowercase().ends_with(&suffix))
    {
        return Some(tail);
    }
    let limit = (lower.chars().count() / 4).max(2);
    dial_core::suggest::closest(key, known.iter().map(String::as_str), limit)
}

fn scope_name(scope: Scope) -> &'static str {
    match scope {
        Scope::Global => "global config",
        Scope::Project => "project config",
    }
}

fn selections(config: &Config) -> Vec<ModelSelection> {
    std::iter::once(config.selection())
        .chain(config.model_favorites.iter().cloned())
        .chain(config.model_roles.values().cloned())
        .collect()
}

/// Case-insensitive substring match on provider, model id, or label.
pub fn matches(entry: &ModelEntry, needle: &str) -> bool {
    let needle = needle.to_ascii_lowercase();
    [
        entry.selection.provider.as_str(),
        entry.selection.model.as_str(),
        entry.label.as_str(),
    ]
    .iter()
    .any(|field| field.to_ascii_lowercase().contains(&needle))
}

fn tri(value: Option<bool>) -> String {
    match value {
        Some(true) => "yes".into(),
        Some(false) => "no".into(),
        None => "-".into(),
    }
}

/// The name to show for a model: a downloaded local model's path becomes its short label
/// (`mlx-community/Qwen2.5-7B-Instruct-4bit`), which `--model` resolves back to the same weights.
/// `--json` keeps the full path.
fn shown_model(entry: &ModelEntry) -> String {
    let model = &entry.selection.model;
    if Path::new(model).is_absolute() && !entry.label.trim().is_empty() {
        entry.label.clone()
    } else {
        model.clone()
    }
}

/// Models with no declared kind are kept: most providers report none.
fn usable_for_chat(entry: &ModelEntry) -> bool {
    entry.available && matches!(entry.metadata.kind.label(), "chat" | "unknown")
}

/// The nearest model name, compared without its publisher prefix.
fn closest_model<'a>(needle: &str, entries: &'a [ModelEntry]) -> Option<&'a str> {
    let names = entries.iter().map(|entry| {
        let model = entry.selection.model.as_str();
        model.rsplit('/').next().unwrap_or(model)
    });
    let limit = (needle.chars().count() / 4).max(1);
    dial_core::suggest::closest(needle, names, limit)
}

/// What the settings use this model for: `current`, its roles, `favorite`.
fn uses(entry: &ModelEntry, config: &Config) -> String {
    let same = |other: &ModelSelection| {
        other.provider == entry.selection.provider && other.model == entry.selection.model
    };
    let mut uses = Vec::new();
    if same(&config.selection()) {
        uses.push("current");
    }
    uses.extend(
        config
            .model_roles
            .iter()
            .filter(|(_, selection)| same(selection))
            .map(|(role, _)| role.as_str()),
    );
    if config.model_favorites.iter().any(same) {
        uses.push("favorite");
    }
    uses.join(", ")
}

/// One row per model.
fn format_table(style: &Style, entries: &[ModelEntry], config: &Config) -> String {
    const COLUMNS: [Column; 9] = [
        Column::new("PROVIDER").role(Role::Accent),
        Column::new("MODEL").fit(Fit::Middle(20)),
        Column::new("USE").role(Role::Good).fit(Fit::Start(7)),
        Column::new("KIND").drop_at(4),
        Column::new("AVAILABLE").drop_at(5),
        Column::new("VISION").drop_at(2),
        Column::new("TOOLS").drop_at(3),
        Column::new("REASONING").drop_at(1),
        Column::new("MAX_OUT").right().drop_at(6),
    ];
    let rows: Vec<[String; 9]> = entries
        .iter()
        .map(|e| {
            [
                e.selection.provider.clone(),
                shown_model(e),
                uses(e, config),
                e.metadata.kind.label().to_owned(),
                tri(Some(e.available)),
                tri(e.metadata.vision),
                tri(e.metadata.tools),
                tri(e.metadata.reasoning),
                e.metadata
                    .max_output_tokens
                    .map_or_else(|| "-".into(), |n| n.to_string()),
            ]
        })
        .collect();
    out::table(style, &COLUMNS, &rows)
}

/// `dial models status`: speed, memory and learning state of the downloaded local models.
fn run_status(cwd: &Path, json: bool, overlay: Option<toml::Table>) -> Result<i32> {
    use crate::stats::local_models::{Settings, collect, render_text};
    let layout = Layout::discover(cwd)?;
    let config = Config::load(&layout, overlay)?;
    let settings = Settings::from_config(&config);
    let dashboard = collect(&layout, &settings, crate::stats::now_ms());
    if json {
        out::json(&dashboard)?;
    } else {
        let text = out::wrap(&render_text(&dashboard), Style::stdout().width);
        out::page(&format!("{}\n", text.trim_end()));
    }
    Ok(0)
}

/// Runs `dial models check`: discovers models across configured/signed-in providers, updates the
/// persistent image-capability cache, and prints capable & candidate image models.
fn run_check(
    cwd: &Path,
    needle: Option<&str>,
    json_out: bool,
    overlay: Option<toml::Table>,
) -> Result<i32> {
    let layout = Layout::discover(cwd)?;
    let config = Config::load(&layout, overlay)?;
    crate::tools::net::image_gen::clear_refusals(&layout.user_dir);
    let discovery = catalog::discover(&layout, &config.providers, &selections(&config));
    let providers_checked = discovery
        .providers
        .iter()
        .filter(|p| !matches!(p.state.as_str(), "not-set-up" | "auth-required"))
        .count();
    let mut rows = Vec::new();
    let mut capable = 0usize;
    let mut candidates = 0usize;
    for entry in &discovery.models {
        if !entry.available
            || !entry.accepts_image_role()
            || needle.is_some_and(|n| !matches(entry, n))
        {
            continue;
        }
        let cached = catalog::image_capabilities::lookup(&layout.user_dir, &entry.selection);
        let (status, source, checked_at) = match cached {
            Some(rec) => (
                rec.status.as_str(),
                rec.source.as_str(),
                (rec.checked_at > 0).then_some(rec.checked_at),
            ),
            None if entry.supports_images() => ("capable", "metadata", None),
            None => ("candidate", "candidate", None),
        };
        if status == "capable" {
            capable += 1;
        } else {
            candidates += 1;
        }
        rows.push(serde_json::json!({
            "provider": entry.selection.provider,
            "provider_label": entry.display_provider(),
            "model_id": entry.selection.model,
            "label": shown_model(entry),
            "status": status,
            "source": source,
            "image_api": entry.metadata.image_generation,
            "checked_at": checked_at,
        }));
    }
    let checked_at = catalog::image_capabilities::last_updated_at(&layout.user_dir);
    if json_out {
        crate::cli::out::json(&serde_json::json!({
            "checked_at": checked_at,
            "providers_checked": providers_checked,
            "capable": capable,
            "candidates": candidates,
            "models": rows,
        }))?;
    } else if rows.is_empty() {
        println!(
            "no capable image models found across {} checked providers",
            providers_checked
        );
    } else {
        const COLUMNS: [Column; 5] = [
            Column::new("PROVIDER").role(Role::Accent),
            Column::new("MODEL").fit(Fit::Middle(20)),
            Column::new("STATUS"),
            Column::new("SOURCE").drop_at(1),
            Column::new("API").drop_at(2),
        ];
        let table_rows: Vec<[String; 5]> = rows
            .iter()
            .map(|r| {
                [
                    r["provider"].as_str().unwrap_or("-").to_owned(),
                    r["label"].as_str().unwrap_or("-").to_owned(),
                    r["status"].as_str().unwrap_or("-").to_owned(),
                    r["source"].as_str().unwrap_or("-").to_owned(),
                    r["image_api"].as_str().unwrap_or("-").to_owned(),
                ]
            })
            .collect();
        out::page(&out::table(&Style::stdout(), &COLUMNS, &table_rows));
        out::prose(&format!(
            "Checked {providers_checked} providers: {capable} capable, {candidates} candidate image models cached."
        ));
    }
    Ok(0)
}
/// Runs `dial models`. `overlay` is the CLI config overlay (e.g. from `--model`).
pub fn run_models(cwd: &Path, args: &ModelsArgs, overlay: Option<toml::Table>) -> Result<i32> {
    let words = |words: &[String]| {
        let joined = words.join(" ").trim().to_owned();
        (!joined.is_empty()).then_some(joined)
    };
    ensure!(
        args.action.is_none() || args.filter.is_empty(),
        "put the filter after the command, for example `dial models find qwen`"
    );
    let needle = match &args.action {
        Some(ModelsAction::Refresh) => {
            bail!(
                "there is nothing to refresh: `dial models` discovers models each time it runs; run it again for the current list"
            )
        }
        Some(ModelsAction::Check { filter }) => {
            return run_check(cwd, words(filter).as_deref(), args.json, overlay);
        }
        Some(ModelsAction::Status) => {
            return run_status(cwd, args.json, overlay);
        }
        Some(ModelsAction::Recommend {
            context,
            kv_bits,
            memory_gb,
        }) => {
            let options = models_recommend::RecommendOptions {
                context: *context,
                kv_bits: *kv_bits,
                memory_gb: *memory_gb,
                json: args.json,
            };
            return models_recommend::run(cwd, &options, overlay);
        }
        Some(ModelsAction::List { filter }) => words(filter),
        Some(ModelsAction::Find { pattern }) => words(pattern),
        None => words(&args.filter),
    };
    let layout = Layout::discover(cwd)?;
    let config = Config::load(&layout, overlay)?;
    let discovery = catalog::discover(&layout, &config.providers, &selections(&config));
    let kind = args.kind.as_deref();
    let (entries, others): (Vec<ModelEntry>, Vec<ModelEntry>) =
        discovery.models.into_iter().partition(|entry| {
            needle.as_deref().is_none_or(|n| matches(entry, n))
                && kind.is_none_or(|kind| entry.metadata.kind.label() == kind)
        });
    if args.json {
        out::json(&serde_json::json!({ "models": entries }))?;
        return Ok(0);
    }
    if entries.is_empty() {
        println!("No models match.");
        let close = needle.as_deref().and_then(|n| closest_model(n, &others));
        out::hint(&match close {
            Some(name) => format!("Did you mean `dial models find {name}`?"),
            None => "`dial models --all` lists everything; `dial auth` shows sign-ins.".to_owned(),
        });
        return Ok(0);
    }
    let total = entries.len();
    let mut shown: Vec<ModelEntry> = entries;
    if !args.all && kind.is_none() && shown.iter().any(usable_for_chat) {
        shown.retain(usable_for_chat);
    }
    out::page(&format_table(&Style::stdout(), &shown, &config));
    if shown.len() < total {
        out::hint(&format!(
            "\n{} not shown (other kinds or unavailable); add --all.",
            crate::ui::text::counted(total - shown.len(), "model")
        ));
    }
    Ok(0)
}

#[cfg(test)]
mod tests;
