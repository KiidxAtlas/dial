//! Configuration loading, layering and validation; the shared data types live in [`types`].

mod model_sections;
pub use model_sections::{
    adaptive, embeddings, image, preparation, selection, session_models, thinking, vision, voice,
    weights,
};
mod runtime_sections;
pub use runtime_sections::{
    cache, checkpoint, compaction, hooks, isolation, memory_backend, reliability, secrets,
    snapcompact, telemetry, tools, working_modes,
};
mod workflow_sections;
pub use workflow_sections::{
    agent_defs, ask, collab, coordination, message_routing, share, solve, stats, steering,
    subagents, task,
};
pub mod laya;
pub mod omni;
pub mod paths;
pub mod replay;
pub mod schema;
pub mod settings;
pub mod settings_store;
pub mod types;
mod validate;

use crate::config::paths::Layout;
use anyhow::{Context, Result, ensure};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};
pub use types::{Config, Harness};

/// Provider request tiers accepted by `service_tier` and `--service-tier`. `none` omits the field.
pub const SERVICE_TIERS: &[&str] = &[
    "none",
    "auto",
    "default",
    "flex",
    "scale",
    "priority",
    "ultrafast",
];

/// Deep-merge `over` into `base`; tables merge key by key, everything else is replaced.
pub fn merge(base: &mut toml::Table, over: toml::Table) {
    for (key, value) in over {
        match (base.get_mut(&key), value) {
            (Some(toml::Value::Table(a)), toml::Value::Table(b)) => merge(a, b),
            (_, value) => {
                base.insert(key, value);
            }
        }
    }
}

/// Like `merge`, but the top-level `hooks` array appends to the hooks already configured (identical
/// hooks are kept once), so a launch overlay such as `--hook` adds hooks instead of dropping the
/// project's. Changing the provider discards the inherited endpoint before merging the new route.
pub fn merge_overlay(base: &mut toml::Table, mut over: toml::Table) {
    if let Some(provider) = over.get("provider").and_then(toml::Value::as_str) {
        let inherited = base
            .get("provider")
            .and_then(toml::Value::as_str)
            .or_else(|| {
                // Match selection(): an endpoint can name a configured provider implicitly.
                let url = base.get("endpoint")?.get("base_url")?.as_str()?;
                base.get("providers")?
                    .as_table()?
                    .iter()
                    .find(|(_, spec)| {
                        spec.get("base_url")
                            .and_then(toml::Value::as_str)
                            .is_some_and(|base| {
                                base.trim_end_matches('/') == url.trim_end_matches('/')
                            })
                    })
                    .map(|(id, _)| id.as_str())
            })
            .unwrap_or_else(|| {
                if base.contains_key("endpoint") {
                    "endpoint"
                } else {
                    "mlx"
                }
            });
        if provider != inherited {
            base.remove("endpoint");
        }
    }
    // A typed service and a chat role cannot inherit each other's endpoint or credentials.
    if let Some(provider) = over
        .get("model_roles")
        .and_then(|roles| roles.get("decision"))
        .and_then(|role| role.get("provider"))
        .and_then(toml::Value::as_str)
        && let Some(roles) = base
            .get_mut("model_roles")
            .and_then(toml::Value::as_table_mut)
        && let Some(previous) = roles
            .get("decision")
            .and_then(|role| role.get("provider"))
            .and_then(toml::Value::as_str)
        && (previous == omni::PROVIDER) != (provider == omni::PROVIDER)
    {
        roles.remove("decision");
    }
    let hooks = over.remove("hooks");
    merge(base, over);
    match hooks {
        Some(toml::Value::Array(added)) => match base.get_mut("hooks") {
            Some(toml::Value::Array(existing)) => {
                for hook in added {
                    if !existing.contains(&hook) {
                        existing.push(hook);
                    }
                }
            }
            _ => {
                base.insert("hooks".into(), toml::Value::Array(added));
            }
        },
        Some(value) => {
            // Preserve malformed values so typed configuration validation rejects them.
            base.insert("hooks".into(), value);
        }
        None => {}
    }
}

/// Global settings, then project settings, then the command-line overlay, before loading.
pub fn merged_layers(
    global: &toml::Table,
    project: &toml::Table,
    overlay: &toml::Table,
) -> toml::Table {
    let mut table = global.clone();
    merge_overlay(&mut table, project.clone());
    merge_overlay(&mut table, overlay.clone());
    table
}

fn legacy_chatgpt_api_url(url: &str) -> bool {
    matches!(
        url,
        "https://api.openai.com/v1" | "https://api.openai.com/v1/"
    )
}

/// Rewrite only removed memory selectors, preserving every unrelated TOML value.
/// Preview/validation callers may use this without writing configuration files.
pub fn migrate_memory_tool_table(table: &mut toml::Table) -> bool {
    fn migrate(value: Option<&mut toml::Value>) -> bool {
        let Some(values) = value.and_then(toml::Value::as_array_mut) else {
            return false;
        };
        if !values
            .iter()
            .any(|value| value.as_str().is_some_and(types::retired_tool_name))
            || !values.iter().all(|value| value.as_str().is_some())
        {
            return false;
        }
        let mut names: Vec<String> = std::mem::take(values)
            .into_iter()
            .map(|value| match value {
                toml::Value::String(name) => name,
                _ => unreachable!("string array checked above"),
            })
            .collect();
        types::migrate_memory_tool_names(&mut names);
        *values = names.into_iter().map(toml::Value::String).collect();
        true
    }
    let mut changed = migrate(
        table
            .get_mut("harness")
            .and_then(toml::Value::as_table_mut)
            .and_then(|harness| harness.get_mut("tools")),
    );
    if let Some(profiles) = table
        .get_mut("model_profiles")
        .and_then(toml::Value::as_table_mut)
    {
        for (_, value) in profiles.iter_mut() {
            let Some(profile) = value.as_table_mut() else {
                continue;
            };
            changed |= migrate(profile.get_mut("tools"));
        }
    }
    changed
}

/// Integrations retired by a merge ([`tools::integrations::MERGED_INTEGRATIONS`]): `kernel` became
/// `eval` and the evidence family became `evidence` actions. Rename each saved entry to its
/// successor, dropping it when the successor is already listed, so old settings still load. Only
/// retired entries are touched; other duplicates stay for validation to report. Returns whether
/// anything changed.
pub fn migrate_merged_integrations(table: &mut toml::Table) -> bool {
    use tools::integrations::{MERGED_INTEGRATIONS, canonical_integration};
    let Some(values) = table
        .get_mut("integrations")
        .and_then(toml::Value::as_array_mut)
    else {
        return false;
    };
    let retired = |value: &toml::Value| {
        value
            .as_str()
            .is_some_and(|name| MERGED_INTEGRATIONS.iter().any(|(old, _)| *old == name))
    };
    if !values.iter().any(retired) {
        return false;
    }
    let mut listed: Vec<String> = values
        .iter()
        .filter(|value| !retired(value))
        .filter_map(|value| value.as_str().map(str::to_owned))
        .collect();
    let mut migrated = Vec::with_capacity(values.len());
    for value in values.drain(..) {
        if !retired(&value) {
            migrated.push(value);
            continue;
        }
        let successor = canonical_integration(value.as_str().unwrap_or_default()).to_owned();
        if !listed.contains(&successor) {
            migrated.push(toml::Value::String(successor.clone()));
            listed.push(successor);
        }
    }
    *values = migrated;
    true
}

pub fn migrate_edit_configuration(table: &mut toml::Table) -> bool {
    let Some(mode) = table.remove("edit_mode") else {
        return false;
    };
    let edit = table
        .entry("edit")
        .or_insert_with(|| toml::Value::Table(Default::default()));
    if let Some(edit) = edit.as_table_mut() {
        edit.entry("mode").or_insert(mode);
    }
    true
}

/// Drops settings whose features were removed so saved configuration from older releases still loads
/// under `deny_unknown_fields`: the sidecar memory backend's settings and its `memory_edit` tool, memory
/// role fields that named the embedding role (an embedding model cannot extract or consolidate),
/// skill install scripts, the browser relay, the automatic reliability check, the runtime
/// extension plugins (`[extensions]`), the reasoning guard (`[reasoning_guard]` plus
/// `assistance.local.reasoning_share`/`time_budget`), the retired `[laya]` table and preset keys,
/// `verification.explicit_checks_only` (now the only behavior), the unused `[mcp_settings]` table, unused DAP `launch_defaults`/`attach_defaults`, and unused
/// `bash_interceptor.patterns[].allowSubcommands`. The retired `mnemopi` backend is translated to `semantic`,
/// its successor, rather than dropped. Settings for the removed Google Antigravity and Google
/// Gemini CLI providers are dropped too (see [`drop_removed_providers`]). Unrelated values are
/// preserved. Returns whether anything changed.
pub fn migrate_removed_settings(table: &mut toml::Table) -> bool {
    fn table_mut<'a>(table: &'a mut toml::Table, key: &str) -> Option<&'a mut toml::Table> {
        table.get_mut(key).and_then(toml::Value::as_table_mut)
    }
    /// Removes `memory_edit` tool names from string arrays.
    fn drop_removed_items(table: &mut toml::Table) -> bool {
        let mut changed = false;
        for (_, value) in table.iter_mut() {
            match value {
                toml::Value::Table(child) => changed |= drop_removed_items(child),
                toml::Value::Array(items) => {
                    let before = items.len();
                    items.retain(|item| !matches!(item.as_str(), Some("memory_edit")));
                    changed |= items.len() != before;
                }
                _ => {}
            }
        }
        changed
    }
    let mut changed = drop_removed_items(table);
    changed |= drop_removed_providers(table);
    changed |= table.remove("extensions").is_some();
    changed |= table.remove("mcp_settings").is_some();
    changed |= table.remove("laya").is_some();
    if let Some(verification) = table_mut(table, "verification") {
        changed |= verification.remove("explicit_checks_only").is_some();
    }
    if let Some(dap) = table_mut(table, "dap") {
        for (_, adapter) in dap.iter_mut() {
            if let Some(adapter) = adapter.as_table_mut() {
                changed |= adapter.remove("launch_defaults").is_some();
                changed |= adapter.remove("attach_defaults").is_some();
            }
        }
    }
    if let Some(patterns) = table_mut(table, "bash_interceptor")
        .and_then(|bi| bi.get_mut("patterns"))
        .and_then(toml::Value::as_array_mut)
    {
        for rule in patterns.iter_mut() {
            if let Some(rule) = rule.as_table_mut() {
                changed |= rule.remove("allowSubcommands").is_some();
                changed |= rule.remove("allow_subcommands").is_some();
            }
        }
    }
    if let Some(presets) = table_mut(table, "model_presets") {
        for (_, preset) in presets.iter_mut() {
            if let Some(preset) = preset.as_table_mut() {
                changed |= preset.remove("laya_checkpoint").is_some();
                if let Some(setup) = table_mut(preset, "setup") {
                    changed |= setup.remove("laya.enabled").is_some();
                }
            }
        }
    }
    if let Some(memory) = table_mut(table, "memory") {
        changed |= memory.remove("mnemopi").is_some();
        if memory.get("backend").and_then(toml::Value::as_str) == Some("mnemopi") {
            memory.insert(
                "backend".to_owned(),
                toml::Value::String("semantic".to_owned()),
            );
            changed = true;
        }
        // A memory role field naming the removed role falls back to its default ("memory").
        for name in ["local", "sharpshooter"] {
            let Some(backend) = table_mut(memory, name) else {
                continue;
            };
            for field in ["extraction_role", "consolidation_role", "model_role"] {
                if backend.get(field).and_then(toml::Value::as_str) == Some("embedding") {
                    backend.remove(field);
                    changed = true;
                }
            }
        }
    }
    if let Some(reliability) = table_mut(table, "reliability") {
        changed |= reliability.remove("auto_check").is_some();
    }
    if let Some(edit) = table_mut(table, "edit") {
        // Recovered only the removed `sloppy` grammar.
        changed |= edit.remove("recover_inline_edits").is_some();
    }
    // The reasoning guard and the local settings that only fed it were removed.
    changed |= table.remove("reasoning_guard").is_some();
    if let Some(local) =
        table_mut(table, "assistance").and_then(|assistance| table_mut(assistance, "local"))
    {
        changed |= local.remove("reasoning_share").is_some();
        changed |= local.remove("time_budget").is_some();
    }
    if let Some(harness) = table_mut(table, "harness") {
        changed |= harness.remove("allow_skill_install_scripts").is_some();
    }
    if let Some(browser) = table_mut(table, "browser") {
        changed |= browser.remove("tern").is_some();
    }
    // `ui.worker_shards` (bool, default on) became `ui.pinned_workers`: on maps to the default
    // `collapsed` block and off to `off`. An explicit `pinned_workers` value wins.
    if let Some(ui) = table_mut(table, "ui")
        && let Some(value) = ui.remove("worker_shards")
    {
        if value.as_bool() == Some(false) && !ui.contains_key("pinned_workers") {
            ui.insert(
                "pinned_workers".to_owned(),
                toml::Value::String("off".to_owned()),
            );
        }
        changed = true;
    }
    changed
}

/// Provider ids removed from Dial: Google Antigravity (direct) and Google Gemini CLI. The separate
/// Antigravity CLI provider (`antigravity-cli`) is unaffected.
const REMOVED_PROVIDERS: &[&str] = &["google-antigravity", "google-gemini-cli"];
/// Wire protocols those providers used, which no longer deserialize.
const REMOVED_PROTOCOLS: &[&str] = &["antigravity", "cloud-code-assist"];
/// The reasoning API only Antigravity account listings produced.
const REMOVED_REASONING: &str = "antigravity-model-variant";

/// Drops every saved table that names a removed provider, uses a removed protocol or the removed
/// reasoning API: `[providers.<id>]`, model profiles, model roles, favorites, preset entries and
/// the endpoint. A `model_profile` that named a dropped profile is cleared so validation still
/// passes. A top-level `provider`/`model` selection is left as written; using it reports the
/// provider as unknown.
fn drop_removed_providers(table: &mut toml::Table) -> bool {
    fn names_removed(table: &toml::Table) -> bool {
        let text = |key: &str| table.get(key).and_then(toml::Value::as_str);
        text("provider").is_some_and(|id| REMOVED_PROVIDERS.contains(&id))
            || text("protocol").is_some_and(|p| REMOVED_PROTOCOLS.contains(&p))
            || table
                .get("capabilities")
                .and_then(|c| c.get("reasoning"))
                .and_then(toml::Value::as_str)
                == Some(REMOVED_REASONING)
    }
    fn prune(table: &mut toml::Table, profiles: &[String]) -> bool {
        let before = table.len();
        table.retain(|key, value| match value {
            toml::Value::Table(child) => !names_removed(child),
            toml::Value::String(name) => {
                !(key == "model_profile" && profiles.iter().any(|p| p == name))
            }
            _ => true,
        });
        let mut changed = table.len() != before;
        for (_, value) in table.iter_mut() {
            match value {
                toml::Value::Table(child) => changed |= prune(child, profiles),
                toml::Value::Array(items) => {
                    let before = items.len();
                    items.retain(|item| item.as_table().is_none_or(|t| !names_removed(t)));
                    changed |= items.len() != before;
                    for item in items.iter_mut() {
                        if let toml::Value::Table(child) = item {
                            changed |= prune(child, profiles);
                        }
                    }
                }
                _ => {}
            }
        }
        changed
    }
    let mut changed = false;
    if let Some(providers) = table
        .get_mut("providers")
        .and_then(toml::Value::as_table_mut)
    {
        for id in REMOVED_PROVIDERS {
            changed |= providers.remove(*id).is_some();
        }
    }
    let profiles: Vec<String> = table
        .get("model_profiles")
        .and_then(toml::Value::as_table)
        .map(|profiles| {
            profiles
                .iter()
                .filter(|(_, p)| p.as_table().is_some_and(names_removed))
                .map(|(name, _)| name.clone())
                .collect()
        })
        .unwrap_or_default();
    changed | prune(table, &profiles)
}

/// The pre-role Settings picker wrote `embedding_model` alone. Return only the orphan
/// key: a saved base URL may contain credentials and must not appear in notices.
fn lone_embedding_override(layers: &[toml::Table; 2]) -> Option<&'static str> {
    let present = |key: &str| {
        layers.iter().any(|layer| {
            layer
                .get("memory")
                .and_then(|memory| memory.get("semantic"))
                .and_then(|semantic| semantic.get(key))
                .and_then(toml::Value::as_str)
                .is_some_and(|value| !value.trim().is_empty())
        })
    };
    match (present("embedding_base_url"), present("embedding_model")) {
        (false, true) => Some("embedding_model"),
        (true, false) => Some("embedding_base_url"),
        _ => None,
    }
}

/// Removes `memory.semantic.<key>`; returns whether it was present.
fn drop_semantic_key(table: &mut toml::Table, key: &str) -> bool {
    table
        .get_mut("memory")
        .and_then(toml::Value::as_table_mut)
        .and_then(|memory| memory.get_mut("semantic"))
        .and_then(toml::Value::as_table_mut)
        .is_some_and(|semantic| semantic.remove(key).is_some())
}

/// Current helper roles filled by a legacy `default`; typed decisions remain opt-in.
const DEFAULT_FILLS: &[&str] = &["task", "small", "coach", "tester", "memory"];

/// The current role a legacy role name maps to, if it is one.
fn legacy_role_target(name: &str) -> Option<&'static str> {
    crate::llm::model_config::LEGACY_ROLE_MIGRATIONS
        .iter()
        .find(|(legacy, _)| *legacy == name)
        .map(|(_, role)| *role)
}

/// Rewrites `@legacy` role references in string arrays (model lists, fallback chains).
fn rewrite_legacy_role_refs(table: &mut toml::Table) -> bool {
    let mut changed = false;
    for (_, value) in table.iter_mut() {
        match value {
            toml::Value::Table(child) => changed |= rewrite_legacy_role_refs(child),
            toml::Value::Array(items) => {
                for item in items.iter_mut() {
                    let Some(text) = item.as_str().and_then(|text| text.strip_prefix('@')) else {
                        continue;
                    };
                    let (role, suffix) = text
                        .split_once(':')
                        .map_or((text, None), |(role, suffix)| (role, Some(suffix)));
                    if let Some(target) = legacy_role_target(role).filter(|target| *target != role)
                    {
                        *item = toml::Value::String(match suffix {
                            Some(suffix) => format!("@{target}:{suffix}"),
                            None => format!("@{target}"),
                        });
                        changed = true;
                    }
                }
            }
            _ => {}
        }
    }
    changed
}

/// Renames legacy role names stored in memory backend role fields to their current role.
fn rewrite_memory_role_fields(table: &mut toml::Table) -> bool {
    const FIELDS: &[[&str; 3]] = &[
        ["memory", "local", "extraction_role"],
        ["memory", "local", "consolidation_role"],
        ["memory", "sharpshooter", "model_role"],
    ];
    let mut changed = false;
    for [root, backend, field] in FIELDS {
        let Some(value) = table
            .get_mut(*root)
            .and_then(toml::Value::as_table_mut)
            .and_then(|memory| memory.get_mut(*backend))
            .and_then(toml::Value::as_table_mut)
            .and_then(|backend| backend.get_mut(*field))
        else {
            continue;
        };
        let target = value
            .as_str()
            .and_then(legacy_role_target)
            .filter(|target| value.as_str() != Some(*target));
        if let Some(target) = target {
            *value = toml::Value::String(target.to_owned());
            changed = true;
        }
    }
    changed
}

/// Migrate retired roles without losing feature selections. Explicit destination settings win.
/// Retired Laya decisions become fresh Omni routes, not checkpoint or endpoint overrides.
/// This runs on each source layer before merging, preserving project/global precedence.
pub fn migrate_model_role_table(table: &mut toml::Table) -> bool {
    let before = table.clone();
    rewrite_legacy_role_refs(table);
    rewrite_memory_role_fields(table);
    for path in [["retry", "fallback_chains"], ["compaction", "promotion"]] {
        if let Some(section) = table
            .get_mut(path[0])
            .and_then(toml::Value::as_table_mut)
            .and_then(|parent| parent.get_mut(path[1]))
            .and_then(toml::Value::as_table_mut)
        {
            let keys = if path[0] == "compaction" {
                section
                    .get_mut("targets")
                    .and_then(toml::Value::as_table_mut)
            } else {
                Some(section)
            };
            if let Some(keys) = keys {
                for (old, new) in crate::llm::model_config::LEGACY_ROLE_MIGRATIONS {
                    if old != new
                        && let Some(value) = keys.remove(*old)
                    {
                        keys.entry((*new).to_owned()).or_insert(value);
                    }
                }
            }
        }
    }
    if let Some(escalation) = table
        .get_mut("escalation")
        .and_then(toml::Value::as_table_mut)
    {
        escalation.remove("role");
    }
    if let Some(mut roles) = table
        .get("model_roles")
        .and_then(toml::Value::as_table)
        .cloned()
    {
        // Before role consolidation a checkpoint and a separate typed judge could coexist.
        // Drop the retired checkpoint so the typed judge migrates cleanly into `decision`.
        if roles.contains_key("judge")
            && let Some(value) = roles.get("decision")
            && value.get("provider").and_then(toml::Value::as_str) == Some(laya::PROVIDER)
            && let Some(checkpoint) = value.get("model").and_then(toml::Value::as_str)
            && checkpoint != laya::JUDGE_MODEL
        {
            roles.remove("decision");
        }
        for feature in ["grounding", "image_embedding"] {
            if let Some(selection) = roles.get(feature).cloned() {
                let vision = table
                    .entry("vision".to_owned())
                    .or_insert_with(|| toml::Value::Table(toml::Table::new()));
                if let Some(vision) = vision.as_table_mut() {
                    vision.entry(feature.to_owned()).or_insert(selection);
                    roles.remove(feature);
                }
            }
        }
        let mut migrated = toml::Table::new();
        for (legacy, target) in crate::llm::model_config::LEGACY_ROLE_MIGRATIONS {
            if legacy != target
                && let Some(value) = roles.remove(*legacy)
            {
                migrated.entry((*target).to_owned()).or_insert(value);
            }
        }
        roles.remove("vision");
        if let Some(default) = roles.remove("default") {
            for role in DEFAULT_FILLS {
                migrated
                    .entry((*role).to_owned())
                    .or_insert_with(|| default.clone());
            }
        }
        for (role, value) in migrated {
            roles.entry(role).or_insert(value);
        }
        if let Some(role) = roles.get_mut("decision")
            && role.get("provider").and_then(toml::Value::as_str) == Some(laya::PROVIDER)
        {
            *role = toml::Value::Table(toml::Table::from_iter([
                ("provider".into(), omni::PROVIDER.into()),
                ("model".into(), omni::MODEL.into()),
            ]));
        }
        table.insert("model_roles".to_owned(), toml::Value::Table(roles));
    }
    // Saved presets used the same role map. Reuse the root migration so switching an old
    // preset cannot resurrect removed roles or silently discard its feature models.
    if let Some(presets) = table
        .get_mut("model_presets")
        .and_then(toml::Value::as_table_mut)
    {
        for preset in presets
            .iter_mut()
            .filter_map(|(_, preset)| preset.as_table_mut())
        {
            let mut selections = toml::Table::new();
            if let Some(roles) = preset.remove("roles") {
                selections.insert("model_roles".into(), roles);
            }
            if let Some(vision) = preset.remove("vision") {
                selections.insert("vision".into(), vision);
            }
            preset.remove("laya_checkpoint");
            migrate_model_role_table(&mut selections);
            if let Some(roles) = selections.remove("model_roles") {
                preset.insert("roles".into(), roles);
            }
            if let Some(vision) = selections.remove("vision") {
                preset.insert("vision".into(), vision);
            }
        }
    }
    *table != before
}

/// How [`Config::require_model`]'s error starts. The CLI recognises it to offer setup.
pub const NO_MODEL: &str = "no model is set up";

impl Config {
    /// Values for the settings UI and queries, including process-only edit-mode pins.
    pub fn settings_values(&self) -> Result<toml::Table> {
        let mut values = toml::Table::try_from(self)?;
        if let Some(mode) = self.edit_mode_override {
            schema::set(&mut values, "edit.mode", toml::Value::try_from(mode)?);
        }
        Ok(values)
    }

    /// Coding has no implicit learning lifecycle, even with preferences saved by older releases.
    /// The one opt-in is "Teach this model" ([`Self::teaching`]): verified turns of a local model
    /// are recorded and the latest admitted version serves. Background cycles stay off either way.
    /// This is a runtime view only; persisted learning configuration remains available to `dial improve`.
    pub fn for_coding(mut self) -> Self {
        if self.teaching() {
            self.improve.enabled = true;
            self.improve.learn_from_sessions = true;
        } else {
            self.improve.enabled = false;
            self.improve.learn_from_sessions = false;
            self.training.enabled = false;
        }
        self.improve.background = false;
        self.assistance.teacher_enabled = false;
        self.codebase.synthesize_architecture = false;
        self.memory.autolearn = false;
        self.memory.autolearn_auto_continue = false;
        self
    }

    /// Layered configuration: `<user>/config.toml`, then `<state>/config.toml` (per project), then
    /// `overlay` (command-line flags). Both files live in private storage, excluded from agent
    /// tools, so the agent cannot edit its own sandbox, approval or gate settings.
    pub fn load(layout: &Layout, overlay: Option<toml::Table>) -> Result<Self> {
        layout.ensure_project_outside_storage()?;
        let mut layers: [toml::Table; 2] = Default::default();
        let mut originals = [None, None];
        let mut migrations = [false; 2];
        for (index, path) in layout.config_files().into_iter().enumerate() {
            let Some(bytes) = crate::platform::atomic::read_private(&path)
                .with_context(|| format!("cannot read configuration {}", path.display()))?
            else {
                continue;
            };
            let text = std::str::from_utf8(&bytes)
                .with_context(|| format!("configuration is not UTF-8: {}", path.display()))?;
            let mut part: toml::Table = toml::from_str(text)
                .with_context(|| format!("invalid configuration {}", path.display()))?;
            originals[index] = Some(bytes);
            migrations[index] = migrate_memory_tool_table(&mut part)
                | migrate_edit_configuration(&mut part)
                | migrate_model_role_table(&mut part)
                | migrate_removed_settings(&mut part)
                | migrate_merged_integrations(&mut part);
            layers[index] = part;
        }
        // A half embedding override never worked and no longer validates; drop it with a notice so
        // saved settings from the old Settings picker still load.
        let half_override = lone_embedding_override(&layers);
        if let Some(key) = half_override {
            for (layer, changed) in layers.iter_mut().zip(&mut migrations) {
                *changed |= drop_semantic_key(layer, key);
            }
        }
        let config =
            Self::from_layers(layout, &layers[0], &layers[1], &overlay.unwrap_or_default())?;
        if migrations.contains(&true)
            && settings_store::publish_migrations(layout, &originals, &layers, migrations)?
            && let Some(key) = half_override
        {
            eprintln!(
                "memory.semantic.{key} was set without its partner ({}), so it was never used; removed it. Assign the embedding role (/roles) or run /setup embeddings.",
                if key == "embedding_model" {
                    "embedding_base_url"
                } else {
                    "embedding_model"
                }
            );
        }
        Ok(config)
    }

    /// Resolve an already-merged table; used to validate both edits and removals before saving.
    #[cfg(any(test, feature = "test-support"))]
    pub fn from_table(layout: &Layout, table: toml::Table) -> Result<Self> {
        let global = crate::config::settings_store::load_layer(
            layout,
            crate::config::settings_store::Scope::Global,
        )?;
        Self::from_table_with_policy(layout, table, &global)
    }

    pub fn from_layers(
        layout: &Layout,
        global: &toml::Table,
        project: &toml::Table,
        overlay: &toml::Table,
    ) -> Result<Self> {
        Self::from_session_layers(layout, global, project, overlay, None)
    }

    /// [`Self::from_layers`] with a running session's own model choices replacing the merged
    /// model keys, so another process's model change never retargets this session.
    pub fn from_session_layers(
        layout: &Layout,
        global: &toml::Table,
        project: &toml::Table,
        overlay: &toml::Table,
        models: Option<&session_models::SessionModels>,
    ) -> Result<Self> {
        ensure!(
            !project.contains_key("chatgpt_accounts") && !overlay.contains_key("chatgpt_accounts"),
            "chatgpt_accounts is a private global operator policy"
        );
        let mut table = merged_layers(global, project, overlay);
        if let Some(models) = models {
            models.apply(&mut table);
        }
        let mut config = Self::from_table_with_policy(layout, table, global)?;
        for def in schema::registry() {
            let source = if config.setting_sources.get(def.path) == Some(&"env")
                && !(def.path == "edit.mode" && schema::get(overlay, def.path).is_some())
            {
                "env"
            } else if schema::get(overlay, def.path).is_some() {
                "CLI flag"
            } else if schema::get(project, def.path).is_some() {
                "project"
            } else if schema::get(global, def.path).is_some() {
                "global"
            } else {
                "default"
            };
            config.setting_sources.insert(def.path.to_owned(), source);
        }
        if let Some(mode) = overlay
            .get("edit")
            .and_then(toml::Value::as_table)
            .and_then(|edit| edit.get("mode"))
        {
            config.edit_mode_override =
                Some(mode.clone().try_into().context("invalid --edit-mode")?);
        }
        Ok(config)
    }

    fn from_table_with_policy(
        layout: &Layout,
        mut table: toml::Table,
        global: &toml::Table,
    ) -> Result<Self> {
        ensure!(
            !table.contains_key("edit_mode"),
            "edit_mode moved to [edit] mode; load saved configuration to migrate it"
        );
        ensure!(
            table.get("chatgpt_accounts").is_none()
                || table.get("chatgpt_accounts") == global.get("chatgpt_accounts"),
            "chatgpt_accounts is a private global operator policy"
        );
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Policy {
            allowed: BTreeSet<String>,
        }
        let allowed = global
            .get("chatgpt_accounts")
            .map(|v| {
                v.clone()
                    .try_into::<Policy>()
                    .context("invalid global chatgpt_accounts policy")
            })
            .transpose()?
            .map(|p| p.allowed);
        if let Some(ids) = &allowed {
            ensure!(
                ids.iter().all(|id| !id.trim().is_empty()
                    && id.len() <= 256
                    && id.bytes().all(|b| b.is_ascii_graphic())),
                "chatgpt_accounts.allowed requires safe nonempty account IDs"
            );
        }
        let mut pins = allowed.clone().unwrap_or_default();
        if allowed.is_none() {
            if global.get("provider").and_then(toml::Value::as_str) == Some("chatgpt")
                && let Some(id) = global
                    .get("endpoint")
                    .and_then(|v| v.get("account_id"))
                    .and_then(toml::Value::as_str)
            {
                pins.insert(id.to_owned());
            }
            for key in ["model_roles", "model_favorites", "vision"] {
                let values: Vec<&toml::Value> = match global.get(key) {
                    Some(toml::Value::Table(rows)) => rows.values().collect(),
                    Some(toml::Value::Array(rows)) => rows.iter().collect(),
                    _ => Vec::new(),
                };
                for row in values {
                    if row.get("provider").and_then(toml::Value::as_str) == Some("chatgpt")
                        && let Some(id) = row.get("account_id").and_then(toml::Value::as_str)
                    {
                        pins.insert(id.to_owned());
                    }
                }
            }
        }
        table.remove("chatgpt_accounts");
        let harness_temperature_pinned = table
            .get("harness")
            .and_then(toml::Value::as_table)
            .is_some_and(|harness| harness.contains_key("temperature"));
        let edit_mode_explicit = table
            .get("edit")
            .and_then(toml::Value::as_table)
            .is_some_and(|edit| edit.contains_key("mode"));
        let local_edit_mode_explicit = table
            .get("assistance")
            .and_then(toml::Value::as_table)
            .and_then(|assistance| assistance.get("local"))
            .and_then(toml::Value::as_table)
            .is_some_and(|local| local.contains_key("edit_mode"));
        layout.ensure_project_outside_storage()?;
        let mut config: Config = toml::Value::Table(table)
            .try_into()
            .context("invalid configuration")?;
        config.harness_temperature_pinned = harness_temperature_pinned;
        config.edit_mode_explicit = edit_mode_explicit;
        config.local_edit_mode_explicit = local_edit_mode_explicit;
        if let Some(mode) = std::env::var_os("DIAL_EDIT_VARIANT") {
            let mode = mode
                .into_string()
                .map_err(|_| anyhow::anyhow!("DIAL_EDIT_VARIANT must be UTF-8"))?;
            if mode != "auto" {
                config.edit_mode_override = Some(
                    toml::Value::String(mode)
                        .try_into()
                        .context("invalid DIAL_EDIT_VARIANT")?,
                );
                config.setting_sources.insert("edit.mode".into(), "env");
            }
        }
        if let Ok(value) = std::env::var("DIAL_EDIT_FUZZY") {
            match value.as_str() {
                "1" | "true" | "0" | "false" => {
                    config.edit.fuzzy_match = matches!(value.as_str(), "1" | "true");
                    config
                        .setting_sources
                        .insert("edit.fuzzy_match".into(), "env");
                }
                _ => {}
            }
        }
        if let Some(value) = std::env::var_os("DIAL_EDIT_FUZZY_THRESHOLD") {
            let value = value
                .into_string()
                .map_err(|_| anyhow::anyhow!("DIAL_EDIT_FUZZY_THRESHOLD must be UTF-8"))?;
            config.edit.fuzzy_threshold =
                value.parse().context("invalid DIAL_EDIT_FUZZY_THRESHOLD")?;
            config
                .setting_sources
                .insert("edit.fuzzy_threshold".into(), "env");
        }
        config.chatgpt_allowed_accounts = allowed;
        config.chatgpt_pinned_accounts = pins;
        if let Some(endpoint) = &mut config.endpoint {
            endpoint.account_id = endpoint.account_id.take().filter(|id| !id.is_empty());
        }
        for selection in config
            .model_roles
            .values_mut()
            .chain(config.model_favorites.iter_mut())
        {
            selection.account_id = selection.account_id.take().filter(|id| !id.is_empty());
        }
        ensure!(
            config
                .endpoint
                .as_ref()
                .is_none_or(|e| e.account_id.is_none())
                || config.provider.as_deref() == Some("chatgpt"),
            "account_id is supported only for ChatGPT; Anthropic has one account"
        );
        config.model_profile = config
            .model_profile
            .take()
            .filter(|name| !name.trim().is_empty());
        types::migrate_memory_tools(&mut config.harness);
        tools::selectors::resolve_operator_allowlist(&mut config.harness.tools);
        for profile in config.model_profiles.values_mut() {
            if let Some(tools) = &mut profile.tools {
                types::migrate_memory_tool_names(tools);
                tools::selectors::resolve_operator_allowlist(tools);
            }
        }
        let ollama_default_url = || {
            crate::llm::catalog::local_server_endpoint("ollama")
                .unwrap_or_else(|| crate::llm::ollama::BASE_URL.into())
        };
        // Resolve provider defaults before copying endpoints into main and role selections.
        // Validating or copying the empty record first bypasses the Ollama fallback.
        if let Some(provider) = config.providers.get_mut("ollama")
            && provider.uses_default_ollama_url("ollama")
        {
            provider.base_url = ollama_default_url();
        }
        if matches!(
            config.provider.as_deref(),
            Some("mlx" | crate::llm::apple::PROVIDER)
        ) {
            config.endpoint = None;
        } else if config.provider.as_deref() == Some(crate::llm::chatgpt::PROVIDER)
            && config.endpoint.is_none()
        {
            config.endpoint = Some(types::EndpointConfig {
                headers: None,
                base_url: crate::llm::chatgpt::BASE_URL.into(),
                api_key_env: None,
                allow_insecure: false,
                protocol: None,
                account_id: None,
            });
        } else if config.endpoint.is_none()
            && let Some(spec) = config
                .provider
                .as_ref()
                .and_then(|id| config.providers.get(id))
        {
            config.endpoint = Some(types::EndpointConfig {
                headers: None,
                base_url: spec.base_url.clone(),
                api_key_env: spec.api_key_env.clone().or_else(|| {
                    config
                        .provider
                        .as_deref()
                        .and_then(crate::llm::catalog::provider_endpoint)
                        .and_then(|(_, env, _)| env.map(str::to_owned))
                }),
                allow_insecure: spec.allow_insecure,
                protocol: spec.protocol,
                account_id: None,
            });
        }
        if config.endpoint.is_none()
            && let Some(provider) = config.provider.as_deref()
            && let Some((url, env, protocol)) = crate::llm::catalog::provider_endpoint(provider)
        {
            config.endpoint = Some(types::EndpointConfig {
                headers: None,
                base_url: url.into(),
                api_key_env: env.map(str::to_owned),
                allow_insecure: false,
                protocol: Some(protocol),
                account_id: None,
            });
        }
        if config.endpoint.is_none() && config.provider.as_deref() == Some("ollama") {
            config.endpoint = Some(types::EndpointConfig {
                headers: None,
                base_url: ollama_default_url(),
                api_key_env: None,
                allow_insecure: false,
                protocol: Some(crate::llm::model_config::ApiProtocol::Ollama),
                account_id: None,
            });
        }
        if let Some(endpoint) = &mut config.endpoint
            && endpoint.protocol.is_none()
        {
            endpoint.protocol = config
                .provider
                .as_ref()
                .and_then(|id| config.providers.get(id))
                .and_then(|p| p.protocol);
        }
        if let Some(endpoint) = &mut config.endpoint {
            endpoint.api_key_env = endpoint
                .api_key_env
                .take()
                .filter(|name| !name.trim().is_empty());
        }
        if config.provider.as_deref() == Some(crate::llm::chatgpt::PROVIDER)
            && let Some(endpoint) = config.endpoint.as_mut()
            && legacy_chatgpt_api_url(&endpoint.base_url)
            && endpoint.api_key_env.is_none()
        {
            endpoint.base_url = crate::llm::chatgpt::BASE_URL.into();
        }
        config
            .model_roles
            .retain(|_, selection| selection.provider != "inherit");
        for feature in [
            &mut config.vision.grounding,
            &mut config.vision.image_embedding,
        ] {
            if feature
                .as_ref()
                .is_some_and(|selection| selection.provider == "inherit")
            {
                *feature = None;
            }
        }
        for selection in config.model_roles.values_mut().chain(
            [
                &mut config.vision.grounding,
                &mut config.vision.image_embedding,
            ]
            .into_iter()
            .filter_map(Option::as_mut),
        ) {
            if selection.provider == omni::PROVIDER {
                // No provider aliases, API keys, or fallback chat endpoints for this service.
                continue;
            }
            if selection.provider == "mlx" || selection.provider == crate::llm::apple::PROVIDER {
                selection.base_url = None;
                selection.api_key_env = None;
                selection.allow_insecure = false;
            } else if selection.provider == crate::llm::chatgpt::PROVIDER
                && selection.base_url.is_none()
            {
                selection.base_url = Some(crate::llm::chatgpt::BASE_URL.into());
            }
            if let Some(spec) = config.providers.get(&selection.provider) {
                if selection.base_url.is_none() {
                    selection.base_url = Some(spec.base_url.clone());
                    selection.api_key_env = selection
                        .api_key_env
                        .clone()
                        .or_else(|| spec.api_key_env.clone());
                    selection.allow_insecure = spec.allow_insecure;
                }
                selection.protocol = selection.protocol.or(spec.protocol);
            }
            if selection.base_url.is_none() {
                if let Some((url, env, protocol)) =
                    crate::llm::catalog::provider_endpoint(&selection.provider)
                {
                    selection.base_url = Some(url.to_owned());
                    selection.api_key_env = selection
                        .api_key_env
                        .clone()
                        .or_else(|| env.map(str::to_owned));
                    selection.protocol = selection.protocol.or(Some(protocol));
                } else if selection.provider == "ollama" {
                    selection.base_url = Some(ollama_default_url());
                    selection.protocol = selection
                        .protocol
                        .or(Some(crate::llm::model_config::ApiProtocol::Ollama));
                }
            }
            selection.api_key_env = selection
                .api_key_env
                .take()
                .filter(|name| !name.trim().is_empty());
            if selection.provider == crate::llm::chatgpt::PROVIDER
                && selection.api_key_env.is_none()
                && selection
                    .base_url
                    .as_deref()
                    .is_some_and(legacy_chatgpt_api_url)
            {
                selection.base_url = Some(crate::llm::chatgpt::BASE_URL.into());
            }
        }
        for (id, provider) in &mut config.providers {
            provider.api_key_env = provider
                .api_key_env
                .take()
                .filter(|name| !name.trim().is_empty());
            if id == crate::llm::chatgpt::PROVIDER
                && provider.api_key_env.is_none()
                && legacy_chatgpt_api_url(&provider.base_url)
            {
                provider.base_url = crate::llm::chatgpt::BASE_URL.into();
            }
        }
        config.project_root = layout.project_root.clone();
        config.user_dir = layout.user_dir.clone();
        config.context_window = config.resolve_context_window();
        let python = crate::config::paths::python_dir(&layout.user_dir);
        if config.python.as_os_str().is_empty() {
            config.python = python.join(".venv/bin/python");
        }
        if config.worker.as_os_str().is_empty() {
            config.worker = python.join("dial_worker.py");
        }
        if config.use_case.trim().is_empty() {
            config.use_case = layout
                .project_root
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "project".into());
        }
        if config.endpoint.is_none() && !config.model.is_empty() {
            let candidate = Path::new(&config.model);
            // A file keeps its own name: Hugging Face snapshot GGUFs link to extensionless blobs,
            // and the filename selects the format, projector and split-shard siblings.
            if candidate.is_file() {
                config.model = std::path::absolute(candidate)?
                    .to_string_lossy()
                    .into_owned();
            } else if candidate.exists() {
                config.model = fs::canonicalize(candidate)?.to_string_lossy().into_owned();
            }
        }
        // A named profile is a selector scoped to one exact provider/model. When settings layers or a
        // CLI/model-picker change leave that selector pointing at another model, ignore the stale
        // selector and use the normal harness; keep the profile definition for when its model is chosen again.
        if config.model_profile.as_ref().is_some_and(|name| {
            !config.model_profiles.get(name).is_some_and(|profile| {
                profile.provider == config.selection().provider
                    && profile.model == config.selection().model
            })
        }) {
            config.model_profile = None;
        }
        config.state_dir = config.learning_dir(layout);
        let grounded = config.state_dir.join("grounded");
        if config.training.train_data.as_os_str().is_empty() {
            config.training.train_data = grounded.join("train.jsonl");
        }
        if config.training.valid_data.as_os_str().is_empty() {
            config.training.valid_data = grounded.join("valid.jsonl");
        }
        let resolve = |p: &mut PathBuf| {
            if p.is_relative() {
                *p = layout.state_dir.join(&*p);
            }
        };
        resolve(&mut config.training.train_data);
        resolve(&mut config.training.valid_data);
        if let Some(gate) = &mut config.gate {
            for suite in &mut gate.suites {
                resolve(&mut suite.path);
            }
        }
        for tool in config.tools.values_mut() {
            // A bare command name (`mylint`) is a PATH lookup, not a file under the state directory.
            if tool.program.components().count() > 1 {
                resolve(&mut tool.program);
            }
        }
        config.validate()?;
        Ok(config)
    }

    pub fn require_model(&self) -> Result<()> {
        ensure!(
            !self.model.trim().is_empty(),
            "{NO_MODEL}. Run `dial` to choose one, `dial login` to sign in to a provider, or `dial setup -m <model>` to download a local one"
        );
        Ok(())
    }

    /// Model shown for the coach role (self-improvement feedback and escalation); the session model when unassigned.
    pub fn coach_model(&self) -> &str {
        self.model_roles
            .get("coach")
            .map(|m| m.model.as_str())
            .unwrap_or(&self.model)
    }

    /// Provider/model/use-case-specific histories isolate adapters when the user switches models.
    pub fn learning_dir(&self, layout: &Layout) -> PathBuf {
        let mut identity = serde_json::json!([
            self.model,
            self.endpoint
                .as_ref()
                .map(|e| e.base_url.trim_end_matches('/')),
            self.use_case
        ]);
        let builtin = crate::llm::model_config::ApiProtocol::builtin(
            self.provider.as_deref().unwrap_or("endpoint"),
        );
        if let Some(endpoint) = &self.endpoint {
            let protocol = endpoint.protocol.unwrap_or(builtin);
            if protocol != builtin
                || matches!(
                    protocol,
                    crate::llm::model_config::ApiProtocol::Gemini
                        | crate::llm::model_config::ApiProtocol::Ollama
                )
            {
                identity
                    .as_array_mut()
                    .unwrap()
                    .push(serde_json::json!(protocol));
            }
        }
        let digest = dial_core::sha256_hex(identity.to_string().as_bytes());
        layout.state_dir.join("models").join(&digest[..16])
    }

    pub fn selection(&self) -> crate::llm::model_config::ModelSelection {
        let provider = self.provider.clone().unwrap_or_else(|| {
            self.endpoint
                .as_ref()
                .map(|endpoint| {
                    self.providers
                        .iter()
                        .find(|(id, p)| {
                            spec_serves(id, p, &endpoint.base_url, &crate::llm::azure::env_var)
                        })
                        .map(|(id, _)| id.clone())
                        .unwrap_or_else(|| "endpoint".into())
                })
                .unwrap_or_else(|| "mlx".into())
        });
        crate::llm::model_config::ModelSelection {
            provider,
            model: self.model.clone(),
            base_url: self.endpoint.as_ref().map(|e| e.base_url.clone()),
            api_key_env: self.endpoint.as_ref().and_then(|e| e.api_key_env.clone()),
            allow_insecure: self.endpoint.as_ref().is_some_and(|e| e.allow_insecure),
            protocol: self.endpoint.as_ref().and_then(|e| e.protocol),
            headers: self.endpoint.as_ref().and_then(|e| e.headers.clone()),
            account_id: self.endpoint.as_ref().and_then(|e| e.account_id.clone()),
            context_window: Some(self.context_window),
            thinking: None,
        }
    }

    /// The request tier sent for this config. An explicit `service_tier` wins; otherwise `fast_mode`
    /// selects `priority`, then `slow_mode` selects `flex`; `none` sends no tier.
    pub fn effective_service_tier(&self) -> &str {
        if self.service_tier != "none" {
            &self.service_tier
        } else if self.fast_mode {
            "priority"
        } else if self.slow_mode {
            "flex"
        } else {
            "none"
        }
    }

    pub fn same_model_identity(&self, other: &Self) -> bool {
        self.model == other.model
            && self.provider == other.provider
            && self.endpoint == other.endpoint
            && self.context_window == other.context_window
            && self.request_headers() == other.request_headers()
    }

    pub fn selection_base_url<'a>(
        &'a self,
        selection: &'a crate::llm::model_config::ModelSelection,
    ) -> Option<std::borrow::Cow<'a, str>> {
        selection
            .base_url
            .as_deref()
            .map(std::borrow::Cow::Borrowed)
            .or_else(|| self.provider_base_url(&selection.provider))
    }

    fn provider_base_url(&self, provider: &str) -> Option<std::borrow::Cow<'_, str>> {
        use std::borrow::Cow;
        self.providers
            .get(provider)
            .filter(|p| !p.uses_default_ollama_url(provider))
            .map(|p| spec_base_url(provider, p, &crate::llm::azure::env_var))
            .or_else(|| match provider {
                "chatgpt" => Some(Cow::Borrowed(crate::llm::chatgpt::BASE_URL)),
                // A bare Azure selection takes its endpoint from the Azure OpenAI SDK variables.
                "azure" => crate::llm::azure::fallback_base_url(
                    crate::llm::model_config::ApiProtocol::builtin(provider),
                    "",
                    &crate::llm::azure::env_var,
                )
                .and_then(Result::ok)
                .map(Cow::Owned),
                _ => crate::llm::catalog::local_server_endpoint(provider).map(Cow::Owned),
            })
            .or_else(|| {
                // Templated bundled endpoints take their account from config. Unset values stay as
                // placeholders; provider::endpoint_url refuses the request and names the setting.
                crate::llm::catalog::provider_endpoint(provider).map(|entry| {
                    Cow::Owned(crate::llm::catalog::fill_endpoint_template(
                        provider,
                        entry.0,
                        crate::llm::catalog::EndpointSettings {
                            snowflake_account: self.snowflake_account.as_deref(),
                            cloudflare_account_id: self.cloudflare_account_id.as_deref(),
                            cloudflare_gateway_id: self.cloudflare_gateway_id.as_deref(),
                        },
                    ))
                })
            })
    }

    pub fn request_headers(&self) -> &[crate::llm::model_config::RequestHeader] {
        let Some(endpoint) = &self.endpoint else {
            return &[];
        };
        endpoint
            .headers
            .as_deref()
            .or_else(|| {
                let serves = |id: &str, spec: &crate::llm::model_config::ProviderSpec| {
                    spec_serves(id, spec, &endpoint.base_url, &crate::llm::azure::env_var)
                };
                let (id, spec) = self
                    .provider
                    .as_ref()
                    .and_then(|id| self.providers.get_key_value(id))
                    .or_else(|| self.providers.iter().find(|(id, spec)| serves(id, spec)))?;
                serves(id, spec)
                    .then_some(spec.headers.as_deref())
                    .flatten()
            })
            .unwrap_or_default()
    }

    pub fn selection_endpoint(
        &self,
        selection: &crate::llm::model_config::ModelSelection,
    ) -> Option<types::EndpointConfig> {
        let spec = self.providers.get(&selection.provider);
        self.selection_base_url(selection)
            .map(|url| types::EndpointConfig {
                headers: selection.headers.clone().or_else(|| {
                    spec.filter(|p| {
                        selection.base_url.is_none()
                            || spec_serves(
                                &selection.provider,
                                p,
                                &url,
                                &crate::llm::azure::env_var,
                            )
                    })
                    .and_then(|p| p.headers.clone())
                }),
                base_url: url.to_string(),
                api_key_env: selection
                    .api_key_env
                    .clone()
                    .or_else(|| {
                        spec.filter(|p| {
                            selection.base_url.is_none()
                                || spec_serves(
                                    &selection.provider,
                                    p,
                                    &url,
                                    &crate::llm::azure::env_var,
                                )
                        })
                        .and_then(|p| p.api_key_env.clone())
                    })
                    .or_else(|| {
                        crate::llm::catalog::provider_endpoint(&selection.provider)
                            .and_then(|(_, env, _)| env.map(str::to_owned))
                    }),
                allow_insecure: selection.allow_insecure
                    || (selection.base_url.is_none() && spec.is_some_and(|p| p.allow_insecure)),
                protocol: selection
                    .protocol
                    .or_else(|| spec.and_then(|p| p.protocol))
                    .or_else(|| {
                        crate::llm::catalog::provider_endpoint(&selection.provider)
                            .map(|entry| entry.2)
                    })
                    .or_else(|| {
                        Some(crate::llm::model_config::ApiProtocol::builtin(
                            &selection.provider,
                        ))
                    }),
                account_id: selection.account_id.clone().filter(|id| !id.is_empty()),
            })
    }

    pub fn with_selection(&self, selection: &crate::llm::model_config::ModelSelection) -> Self {
        let mut config = self.clone();
        config.model = selection.model.clone();
        config.model_profile = self.model_profile.clone().filter(|name| {
            self.model_profiles
                .get(name)
                .is_some_and(|p| p.provider == selection.provider && p.model == selection.model)
        });
        config.provider = Some(selection.provider.clone());
        config.endpoint = self.selection_endpoint(selection);
        // Role selections may carry an explicit cap; the main model's cap never leaks to them.
        config.context_limit = selection
            .context_window
            .map(types::ContextWindow::Tokens)
            .unwrap_or_default();
        config.context_window = config.resolve_context_window();
        config
    }

    /// A picker can return the active subscription as an exact catalog route even
    /// when the operator never pinned an account. Verify that identity locally,
    /// without granting project settings or stale catalog rows the same authority.
    pub fn with_runtime_selection(
        &self,
        selection: &crate::llm::model_config::ModelSelection,
    ) -> Result<Self> {
        let transient = self.transient_chatgpt_account(selection)?;
        let mut next = self.with_selection(selection);
        if let Some(id) = transient {
            next.chatgpt_pinned_accounts.insert(id.to_owned());
        }
        Ok(next)
    }

    /// Project settings cannot authorize a catalog account. Follow the sign-in instead,
    /// unless a helper would inherit a different account from the main model.
    pub fn prepare_picker_save(
        &self,
        selection: &mut crate::llm::model_config::ModelSelection,
        role: &str,
        scope: settings_store::Scope,
    ) -> Result<()> {
        if let Some(id) = self.transient_chatgpt_account(selection)?
            && scope == settings_store::Scope::Project
        {
            ensure!(
                role == "main"
                    || self.provider.as_deref() != Some("chatgpt")
                    || self
                        .endpoint
                        .as_ref()
                        .and_then(|e| e.account_id.as_deref())
                        .is_none_or(|main| main == id),
                "This project role would inherit a different ChatGPT account; select the matching main account or configure the role globally"
            );
            selection.account_id = None;
        }
        Ok(())
    }

    fn transient_chatgpt_account<'a>(
        &self,
        selection: &'a crate::llm::model_config::ModelSelection,
    ) -> Result<Option<&'a str>> {
        if selection.provider == crate::llm::chatgpt::PROVIDER
            && let Some(id) = &selection.account_id
        {
            ensure!(
                self.chatgpt_allowed_accounts
                    .as_ref()
                    .is_none_or(|ids| ids.contains(id)),
                "ChatGPT account is restricted by private global policy"
            );
            if !self.chatgpt_pinned_accounts.contains(id) {
                let dir = paths::subscription_auth_dir(&self.user_dir)?;
                ensure!(
                    crate::llm::chatgpt::resolve_account(&dir, None)? == *id,
                    "ChatGPT account no longer matches the active sign-in; refresh the model picker or select the account in /providers"
                );
                return Ok(Some(id));
            }
        }
        Ok(None)
    }

    /// Bind the current model to an account without turning its estimated window into a cap.
    pub fn with_account_id(&self, account: &str) -> Self {
        let mut selection = self.selection();
        selection.account_id = Some(account.to_owned());
        selection.context_window = self.context_limit.tokens();
        self.with_selection(&selection)
    }

    /// Resolve an explicitly named, operator-configured profile without accepting inline
    /// provider/model overrides from task input.
    pub fn with_named_model_profile(&self, name: &str) -> anyhow::Result<Self> {
        let profile = self
            .model_profiles
            .get(name)
            .ok_or_else(|| anyhow::anyhow!("unknown configured model profile {name:?}"))?;
        let selection = crate::llm::model_config::ModelSelection {
            provider: profile.provider.clone(),
            model: profile.model.clone(),
            context_window: profile.context_window,
            ..Default::default()
        };
        let mut config = self.with_selection(&selection);
        config.model_profile = Some(name.to_owned());
        Ok(config)
    }

    fn family_context_limit(
        &self,
        selection: &crate::llm::model_config::ModelSelection,
    ) -> types::ContextWindow {
        let local = (selection.provider == "mlx" && selection.base_url.is_none())
            || selection.provider == crate::llm::apple::PROVIDER
            || selection
                .base_url
                .as_deref()
                .and_then(crate::llm::host_of)
                .is_some_and(|host| crate::llm::is_local_host(&host));
        if local {
            self.local_context_window
        } else {
            self.cloud_context_window
        }
    }

    /// Operator cap before capacity resolution, used when a local server reports a fresh loaded size.
    pub fn requested_context_window(&self) -> Option<u32> {
        self.active_model_profile()
            .and_then(|profile| profile.context_window)
            .or_else(|| self.context_limit.tokens())
            .or_else(|| self.family_context_limit(&self.selection()).tokens())
    }

    pub fn local_engine(&self) -> crate::llm::local_runtime::LocalEngine {
        self.local_model_engines
            .get(&crate::llm::local_runtime::LocalEngine::model_key(
                &self.model,
            ))
            .copied()
            .unwrap_or_default()
    }

    fn resolve_context_window(&self) -> u32 {
        // Look up the effective route, including endpoint defaults, not the partial picker selection.
        let mut metadata = self.selection();
        metadata.context_window = None;
        if metadata.headers.is_none() && !self.request_headers().is_empty() {
            metadata.headers = Some(self.request_headers().to_vec());
        }
        let capacity = crate::llm::catalog::model_context_window(&self.user_dir, &metadata);
        let requested = self.requested_context_window();
        match (requested, capacity) {
            (Some(limit), Some(capacity)) => limit.min(capacity),
            (Some(limit), None) => limit,
            (None, Some(capacity)) => capacity,
            (None, None) => types::DEFAULT_CONTEXT_WINDOW,
        }
    }

    /// Configuration for a model role. An assigned role resolves to its selection; an unassigned role
    /// (and `main`) resolves to the session model.
    pub fn for_role(&self, role: &str) -> Self {
        let mut resolved = match self.role_selection(role) {
            Some(selection) => {
                let mut resolved = self.with_selection(selection);
                if selection.provider == "chatgpt"
                    && selection.account_id.is_none()
                    && self.provider.as_deref() == Some("chatgpt")
                    && let Some(endpoint) = &mut resolved.endpoint
                {
                    endpoint.account_id = self.endpoint.as_ref().and_then(|e| e.account_id.clone());
                }
                // Validation rejects unknown levels on load; a level the model cannot honour
                // keeps the model default rather than failing every request for the role.
                match selection.thinking.as_deref() {
                    Some(level) => {
                        thinking::apply_role_thinking(resolved.clone(), level).unwrap_or(resolved)
                    }
                    None => resolved,
                }
            }
            None => self.clone(),
        };
        resolved.steering.enabled = false;
        resolved.steering.automatic = false;
        resolved.adaptive.enabled = false;
        resolved
    }

    /// The selection an assigned role resolves to. Callers apply their own fallback to the session model
    /// when this returns `None`.
    pub fn role_selection(&self, role: &str) -> Option<&crate::llm::model_config::ModelSelection> {
        self.model_roles.get(role)
    }

    /// `/roles` rows in `ROLES` order: the model each role uses now and where that model comes from.
    /// `turn_drafter` is listed only while `experimental.turn_optimizer` is on.
    pub fn role_statuses(&self) -> Vec<crate::llm::model_config::RoleStatus> {
        use crate::llm::model_config::{RoleSource, RoleStatus, TURN_DRAFTER};
        let main = self.selection().display_name();
        crate::llm::model_config::ROLES
            .iter()
            .filter(|&&(role, _)| role != TURN_DRAFTER || self.experimental.turn_optimizer)
            .map(|&(role, _)| {
                let assigned = if role == "main" {
                    // Main's level lives in its profile or `thinking_auto`; carry it with the row.
                    let mut main = self.selection();
                    main.thinking = thinking::main_level(self);
                    Some(main)
                } else {
                    self.model_roles.get(role).cloned()
                };
                let (effective, source) = match (role, &assigned) {
                    ("main", _) => (Some(main.clone()), RoleSource::Main),
                    (_, Some(selection)) => (Some(selection.display_name()), RoleSource::Assigned),
                    ("decision", None) => match self.model_roles.get("small") {
                        Some(small) => (Some(small.display_name()), RoleSource::FollowsSmall),
                        None => (Some(main.clone()), RoleSource::FollowsMain),
                    },
                    ("embedding", None) => (None, RoleSource::NotSet),
                    // The memory role never falls back to main: local and sharpshooter stay inactive,
                    // and semantic auto-retain uses the small role or pauses (`auto_retain_role`).
                    ("memory", None) => (None, RoleSource::NotSet),
                    (_, None) => (Some(main.clone()), RoleSource::FollowsMain),
                };
                RoleStatus {
                    role,
                    assigned,
                    effective,
                    source,
                }
            })
            .collect()
    }

    /// Missing model roles leave memory inactive, without blocking access to its setup UI.
    pub fn memory_setup_error(&self) -> Option<String> {
        use crate::config::memory_backend::{MemoryBackendId, calls_model};
        if !calls_model(&self.memory) {
            return None;
        }
        let roles = match self.memory.backend {
            MemoryBackendId::Local => vec![
                self.memory.local.extraction_role.as_str(),
                self.memory.local.consolidation_role.as_str(),
            ],
            // A non-empty model override replaces the role (the driver resolves it directly).
            MemoryBackendId::Sharpshooter if self.memory.sharpshooter.model.trim().is_empty() => {
                vec![self.memory.sharpshooter.model_role.as_str()]
            }
            _ => Vec::new(),
        };
        roles
            .into_iter()
            .find(|role| self.role_selection(role).is_none())
            .map(|role| {
                format!(
                    "the {} backend needs a model, so assign the {role} role in /roles",
                    self.memory.backend.as_str()
                )
            })
    }

    /// Configuration for architecture synthesis. An assigned `small` role wins; otherwise the Project
    /// understanding model (`codebase.architecture_model`, local MLX by default) runs synthesis when set,
    /// and an empty setting falls back to `main`.
    pub fn architecture_config(&self) -> Self {
        let model = self.codebase.architecture_model.trim();
        if self.model_roles.contains_key("small") || model.is_empty() {
            return self.for_role("small");
        }
        let mut resolved = self.with_selection(&crate::llm::model_config::ModelSelection {
            model: model.into(),
            context_window: Some(32768),
            ..Default::default()
        });
        resolved.steering.enabled = false;
        resolved.steering.automatic = false;
        resolved.adaptive.enabled = false;
        resolved
    }

    fn qualified_model_override<'a>(&self, name: &'a str) -> Option<(&'a str, &'a str)> {
        name.split_once('/').filter(|(provider, _)| {
            self.providers.contains_key(*provider)
                || matches!(
                    *provider,
                    "mlx" | "apple" | "openai" | "chatgpt" | "anthropic" | "gemini" | "ollama"
                )
        })
    }

    fn memory_role_is_local(&self, role: &str, model: Option<&str>) -> bool {
        let selection = self.role_selection(role);
        if selection
            .is_some_and(|model| matches!(model.provider.as_str(), laya::PROVIDER | omni::PROVIDER))
        {
            return false;
        }
        let provider = selection
            .map(|selection| selection.provider.as_str())
            .or(self.provider.as_deref())
            .unwrap_or("mlx");
        // The system model runs in an OS service, not in Dial's local-compute lease.
        if provider == crate::llm::apple::PROVIDER && model.is_none() {
            return false;
        }
        let base = if let Some((overridden, _)) = model
            .map(str::trim)
            .and_then(|name| self.qualified_model_override(name))
            .filter(|(overridden, _)| *overridden != provider)
        {
            self.provider_base_url(overridden)
        } else if let Some(selection) = selection {
            self.selection_base_url(selection)
        } else {
            self.endpoint
                .as_ref()
                .map(|endpoint| std::borrow::Cow::Borrowed(endpoint.base_url.as_str()))
        };
        base.is_none_or(|url| {
            crate::llm::host_of(&url)
                .as_deref()
                .is_some_and(crate::llm::is_local_host)
        })
    }

    /// Role that performs semantic auto-retain: the `memory` role when assigned, otherwise the
    /// `small` (Fast helpers) role. Never the main conversation model; `None` pauses auto-retain.
    pub fn auto_retain_role(&self) -> Option<&'static str> {
        ["memory", "small"]
            .into_iter()
            .find(|role| self.role_selection(role).is_some())
    }

    /// Selected memory work participates in the same local-compute lease as foreground turns.
    /// This route inspection borrows selectors; it never constructs a backend or clones Config.
    pub fn memory_uses_local_compute(&self) -> bool {
        use crate::config::memory_backend::MemoryBackendId;
        match self.memory.backend {
            MemoryBackendId::Local => {
                self.memory_role_is_local(&self.memory.local.extraction_role, None)
                    || self.memory_role_is_local(&self.memory.local.consolidation_role, None)
            }
            MemoryBackendId::Sharpshooter => self.memory_role_is_local(
                &self.memory.sharpshooter.model_role,
                Some(&self.memory.sharpshooter.model),
            ),
            // Automatic fact saving runs on the memory role, else the small role, else pauses.
            MemoryBackendId::Semantic => {
                self.memory.semantic.auto_retain
                    && self
                        .auto_retain_role()
                        .is_some_and(|role| self.memory_role_is_local(role, None))
            }
            _ => false,
        }
    }

    /// Shared role-model resolver for private model workers (memory backends, subagents).
    /// Applies the same selector/header/account conventions as `for_role`, then an optional
    /// operator/model override. A bare name — including a local repository name that
    /// contains a slash — keeps the role's provider; a qualified "provider/model" changes
    /// the provider only when it is a builtin or configured provider.
    pub fn memory_role_config(
        &self,
        role: &str,
        model_override: Option<&str>,
    ) -> anyhow::Result<Self> {
        let Some(name) = model_override
            .map(str::trim)
            .filter(|name| !name.is_empty())
        else {
            return Ok(self.for_role(role));
        };
        anyhow::ensure!(
            name.len() <= 512,
            "model override for {role:?} exceeds 512 bytes"
        );
        let mut selection = self
            .role_selection(role)
            .cloned()
            .unwrap_or_else(|| self.selection());
        if let Some((provider, model)) = self.qualified_model_override(name) {
            if selection.provider != provider {
                selection = crate::llm::model_config::ModelSelection {
                    provider: provider.to_owned(),
                    model: model.to_owned(),
                    ..Default::default()
                };
            } else {
                selection.model = model.to_owned();
            }
        } else {
            selection.model = name.to_owned();
        }
        if !self.model_roles.contains_key(role) && selection.model != self.model {
            selection.context_window = None;
        }
        anyhow::ensure!(
            !selection.model.trim().is_empty() && selection.model.trim().len() <= 512,
            "model override {name:?} for {role:?} does not name a model"
        );
        let mut resolved = self.with_selection(&selection);
        resolved.steering.enabled = false;
        resolved.steering.automatic = false;
        resolved.adaptive.enabled = false;
        if selection.provider == "chatgpt"
            && selection.account_id.is_none()
            && self.provider.as_deref() == Some("chatgpt")
            && let Some(endpoint) = &mut resolved.endpoint
        {
            endpoint.account_id = self.endpoint.as_ref().and_then(|e| e.account_id.clone());
        }
        let resolvable = selection.base_url.is_some()
            || self.providers.contains_key(&selection.provider)
            || matches!(selection.provider.as_str(), "chatgpt" | "gemini" | "ollama")
            || selection.provider == "mlx"
            || selection.provider == crate::llm::apple::PROVIDER;
        anyhow::ensure!(
            resolvable,
            "model override {name:?} for {role:?} names provider {:?} without a configured endpoint",
            selection.provider
        );
        Ok(resolved)
    }

    pub fn active_model_profile(&self) -> Option<&crate::llm::profiles::ModelProfile> {
        let selection = self.selection();
        if let Some(name) = &self.model_profile {
            return self
                .model_profiles
                .get(name)
                .filter(|p| p.provider == selection.provider && p.model == selection.model);
        }
        let mut matches = self
            .model_profiles
            .values()
            .filter(|p| p.provider == selection.provider && p.model == selection.model);
        let first = matches.next();
        if matches.next().is_none() {
            first
        } else {
            None
        }
    }

    /// Explicit edit grammar pins, strongest first: the process override, the active model profile,
    /// the harness, then the longest matching `[edit] model_variants` selector.
    pub fn pinned_edit_mode(&self, harness: &Harness) -> Option<types::EditMode> {
        self.edit_mode_override
            .or_else(|| {
                self.active_model_profile()
                    .and_then(|profile| profile.edit_mode)
            })
            .or(harness.edit_mode)
            .or_else(|| {
                self.edit.variant_mode(&format!(
                    "{}/{}",
                    self.provider.as_deref().unwrap_or("mlx"),
                    self.model
                ))
            })
    }

    /// The edit grammar in effect: a pin, else the local-route default (`assistance.local.edit_mode`),
    /// else `[edit] mode`.
    pub fn resolved_edit_mode(&self, harness: &Harness) -> types::EditMode {
        self.pinned_edit_mode(harness)
            .or_else(|| self.local_edit_mode())
            .unwrap_or(self.edit.mode)
    }

    /// The edit grammar without the local-route default, for hermetic evaluation.
    pub fn base_edit_mode(&self, harness: &Harness) -> types::EditMode {
        self.pinned_edit_mode(harness).unwrap_or(self.edit.mode)
    }
    /// `(local, configured)` when the local route's explicitly set `assistance.local.edit_mode` replaces
    /// an explicitly set `[edit] mode`; `None` when a pin decides, the modes agree, either mode is
    /// unset or the local profile does not apply.
    pub fn local_edit_mode_replacing_configured(
        &self,
        harness: &Harness,
    ) -> Option<(types::EditMode, types::EditMode)> {
        if !self.edit_mode_explicit
            || !self.local_edit_mode_explicit
            || self.pinned_edit_mode(harness).is_some()
        {
            return None;
        }
        self.local_edit_mode()
            .filter(|local| *local != self.edit.mode)
            .map(|local| (local, self.edit.mode))
    }

    /// `assistance.local.edit_mode` when the local profile applies to the main route. The built-in
    /// local default yields to an explicit `[edit] mode`.
    fn local_edit_mode(&self) -> Option<types::EditMode> {
        if !self.local_profile_applies() {
            return None;
        }
        if self.edit_mode_explicit && !self.local_edit_mode_explicit {
            return None;
        }
        self.assistance.local.edit_mode.0
    }

    /// The `[assistance.local]` profile is on and the selected main model is served locally.
    pub fn local_profile_applies(&self) -> bool {
        self.assistance.local.enabled && !self.model.is_empty() && self.local_main_model()
    }

    /// Whether the main model is local and `assistance.local.guards` leaves it unguarded.
    pub fn local_guards_off(&self) -> bool {
        !self.assistance.local.guards && !self.model.is_empty() && self.local_main_model()
    }

    /// Whether a local model keeps its own sampling. `assistance.local.sampling = "model"` is the
    /// specific setting for local models, so it outranks the global `[harness]` temperature and the
    /// phase presets, which are usually chosen for a hosted model. `adaptive.pin_sampling` wins.
    pub fn follows_local_model_sampling(&self) -> bool {
        self.local_profile_applies() && self.keeps_model_sampling()
    }

    /// The sampling half of [`Self::follows_local_model_sampling`], for callers whose route comes
    /// from another configuration.
    pub fn keeps_model_sampling(&self) -> bool {
        self.assistance.local.sampling == types::LocalSamplingSource::Model
            && !(self.adaptive.enabled && self.adaptive.pin_sampling)
    }

    /// Resolve coding controls without changing the learned harness on disk.
    pub fn effective_harness(&self, harness: &Harness) -> Result<Harness> {
        let mut effective = harness.clone();
        // Operator `[harness]` values that differ from the defaults are pins and win over the stored harness.
        let defaults = Harness::default();
        let pins = &self.harness;
        if pins.system_prompt != defaults.system_prompt {
            effective.system_prompt = pins.system_prompt.clone();
        }
        if pins.tools != defaults.tools {
            effective.tools = pins.tools.clone();
        }
        if pins.memory != defaults.memory {
            effective.memory = pins.memory.clone();
        }
        if pins.subagents != defaults.subagents {
            effective.subagents = pins.subagents.clone();
        }
        if pins.max_steps != defaults.max_steps {
            effective.max_steps = pins.max_steps;
        }
        if self.harness_temperature_pinned || pins.temperature != defaults.temperature {
            effective.temperature = pins.temperature;
        }
        if pins.max_tokens != defaults.max_tokens {
            effective.max_tokens = pins.max_tokens;
        }
        if pins.edit_mode != defaults.edit_mode {
            effective.edit_mode = pins.edit_mode;
        }
        if let Some(profile) = self.active_model_profile() {
            profile.validate()?;
            if let Some(t) = profile.temperature {
                effective.temperature = t;
            }
            if let Some(n) = profile.max_tokens {
                effective.max_tokens = n;
            }
            if let Some(mode) = profile.edit_mode {
                effective.edit_mode = Some(mode);
            }
            if let Some(tools) = &profile.tools {
                effective.tools = tools.clone();
            } else if profile.capabilities.tools == Some(false) {
                effective.tools.clear();
            }
        }
        Ok(effective)
    }

    /// "Teach this model" is on and the main model runs locally: Dial's MLX runtime, or a server on
    /// this machine or the local network (Ollama, LM Studio). Hosted models are never taught.
    pub fn teaching(&self) -> bool {
        self.improve.teach && !self.model.is_empty() && self.local_main_model()
    }

    /// The main model runs on this machine or the local network: Dial's MLX/GGUF runtime (no
    /// endpoint), or an endpoint on a loopback, private-range or `.local` host (Ollama, LM Studio,
    /// llama.cpp). The single classification every local-model policy uses.
    pub fn local_main_model(&self) -> bool {
        self.endpoint.as_ref().is_none_or(|endpoint| {
            crate::llm::host_of(&endpoint.base_url)
                .is_some_and(|host| crate::llm::is_local_host(&host))
        })
    }

    /// Whether the main model runs on Dial's supervised MLX/GGUF runtime (no endpoint and not the
    /// Apple system model). Training, adapters, steering and the Python runtime apply only here.
    pub fn runs_dial_mlx(&self) -> bool {
        self.endpoint.is_none() && self.provider.as_deref() != Some(crate::llm::apple::PROVIDER)
    }

    /// Whether this session needs the shared local-compute lock: a local main model or any explicit local role.
    /// The Apple system model runs in an OS service and does not take the lease.
    pub fn uses_local_compute(&self) -> bool {
        (!self.model.is_empty() && self.runs_dial_mlx())
            || self.model_roles.values().any(|model| {
                !matches!(model.provider.as_str(), laya::PROVIDER | omni::PROVIDER)
                    && model.provider != crate::llm::apple::PROVIDER
                    && model.base_url.is_none()
            })
            || self.memory_uses_local_compute()
    }

    /// Lock policy is independent of route classification and model-cost accounting.
    pub fn requires_compute_lock(&self) -> bool {
        self.compute_locks && self.uses_local_compute()
    }
}

/// A provider's base URL. An Azure Responses provider without one resolves it from
/// `AZURE_OPENAI_BASE_URL` / `AZURE_OPENAI_RESOURCE_NAME`; an unresolved one stays empty, and
/// validation then names those variables.
pub(crate) fn spec_base_url<'a>(
    provider: &str,
    spec: &'a crate::llm::model_config::ProviderSpec,
    env: &dyn Fn(&str) -> Option<String>,
) -> std::borrow::Cow<'a, str> {
    let protocol = spec
        .protocol
        .unwrap_or_else(|| crate::llm::model_config::ApiProtocol::builtin(provider));
    match crate::llm::azure::fallback_base_url(protocol, &spec.base_url, env) {
        Some(Ok(url)) => std::borrow::Cow::Owned(url),
        _ => std::borrow::Cow::Borrowed(spec.base_url.as_str()),
    }
}

/// Whether `spec` is the provider behind an endpoint at `url`, comparing its resolved base (so an
/// Azure spec without a base URL matches its environment-supplied endpoint).
pub(crate) fn spec_serves(
    provider: &str,
    spec: &crate::llm::model_config::ProviderSpec,
    url: &str,
    env: &dyn Fn(&str) -> Option<String>,
) -> bool {
    spec_base_url(provider, spec, env).trim_end_matches('/') == url.trim_end_matches('/')
}

#[cfg(test)]
#[path = "tests/harness_pin_tests.rs"]
mod harness_pin_tests;

#[cfg(test)]
#[path = "tests/teach_tests.rs"]
mod teach_tests;

#[cfg(test)]
#[path = "tests/chatgpt_tests.rs"]
mod chatgpt_tests;

#[cfg(test)]
#[path = "tests/memory_migration_tests.rs"]
mod memory_migration_tests;

#[cfg(test)]
#[path = "tests/kernel_integration_tests.rs"]
mod kernel_integration_tests;

#[cfg(test)]
#[path = "tests/tier_precedence_tests.rs"]
mod tier_precedence_tests;

#[cfg(test)]
#[path = "tests/hook_layer_tests.rs"]
mod hook_layer_tests;

#[cfg(test)]
#[path = "tests/model_role_tests.rs"]
mod model_role_tests;

#[cfg(test)]
#[path = "tests/requirement_tests.rs"]
mod requirement_tests;

#[cfg(test)]
#[path = "tests/budget_revert_tests.rs"]
mod budget_revert_tests;

#[cfg(test)]
#[path = "tests/timeout_tests.rs"]
mod timeout_tests;
