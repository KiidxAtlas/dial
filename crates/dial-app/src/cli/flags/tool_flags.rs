//! Tool, system-prompt, skill, rule, LSP, PTY and title flags.
//!
//! Parsing and validation are pure. [`apply`] folds the flags that Dial's config
//! overlay can express into a `toml::Table` layer and reports every flag without an
//! honored hook as [`Blocked`] instead of silently dropping it.

use std::path::PathBuf;

use anyhow::{Result, bail};
use clap::Args;

use crate::config::tools::integrations::INTEGRATION_TOOLS;
use crate::config::tools::selectors;
use crate::config::tools::{BUILTIN, EXTRA_TOOLS};

/// Flags accepted by `dial` for tools, system prompt, skills, rules, LSP, PTY and title.
#[derive(Debug, Clone, Default, Args)]
#[command(next_help_heading = crate::cli::help_heading::CONTEXT)]
pub struct ToolFlagArgs {
    /// Restrict tools to a comma-separated list of owner names or supported public selectors
    /// (e.g. search.paths, plan.view, shell.*). Quote * to prevent shell expansion.
    #[arg(long, value_name = "CSV")]
    pub tools: Option<String>,
    /// Disable all tools. Ignored when `--tools` is also given.
    #[arg(long)]
    pub no_tools: bool,
    /// Additional directory the agent may access. Repeatable.
    #[arg(long = "add-dir", value_name = "DIR", help_heading = crate::cli::help_heading::SAFETY)]
    pub add_dir: Vec<PathBuf>,
    /// Additional directory native file/search tools may read, but not write. Repeatable.
    #[arg(long = "read-only-dir", value_name = "DIR", help_heading = crate::cli::help_heading::SAFETY)]
    pub read_only_dir: Vec<PathBuf>,
    /// Replace the system prompt. A value containing a newline is literal text; otherwise it is a file path.
    #[arg(
        long,
        value_name = "TEXT|FILE",
        conflicts_with = "system_prompt_template"
    )]
    pub system_prompt: Option<String>,
    /// Render the system prompt from a template file.
    #[arg(long, value_name = "FILE", conflicts_with = "system_prompt")]
    pub system_prompt_template: Option<String>,
    /// Text appended to the system prompt.
    #[arg(long, value_name = "TEXT", global = true)]
    pub append_system_prompt: Option<String>,
    /// Shorter text sent instead of --append-system-prompt while a local model uses the lean profile.
    #[arg(long, value_name = "TEXT", global = true)]
    pub append_system_prompt_local: Option<String>,
    /// Disable skills for this session.
    #[arg(long)]
    pub no_skills: bool,
    /// Enable only the named skills (comma-separated).
    #[arg(long, value_name = "CSV")]
    pub skills: Option<String>,
    /// Disable rules for this session.
    #[arg(long)]
    pub no_rules: bool,
    /// Disable LSP servers and write-through diagnostics.
    #[arg(long)]
    pub no_lsp: bool,
    /// Disable PTY-backed execution.
    #[arg(long)]
    pub no_pty: bool,
    /// Disable session title generation.
    #[arg(long)]
    pub no_title: bool,
}

/// A flag that could not be honored, with the missing hook named.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Blocked {
    pub flag: &'static str,
    pub reason: String,
}

/// Result of [`apply`]: resolved values plus the flags that need cross-slice work.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EffectiveSettings {
    /// Resolved `--tools` allowlist (after `--no-tools` handling). `None` means unchanged.
    pub tools: Option<Vec<String>>,
    /// Candidate provider names requiring exact registry validation by `Agent::set_launch`.
    pub deferred_tools: Vec<String>,
    /// Resolved `--add-dir` paths, for the workspace once it accepts extra roots.
    pub add_dirs: Vec<PathBuf>,
    /// Process-local native read/search roots; never persisted as writable session grants.
    pub read_only_dirs: Vec<PathBuf>,
    /// Resolved `--system-prompt` text (file contents or literal).
    pub system_prompt: Option<String>,
    /// `--system-prompt-template` file path, unread until the agent loads it.
    pub system_prompt_template: Option<String>,
    /// `--append-system-prompt` text.
    pub append_system_prompt: Option<String>,
    /// `--append-system-prompt-local` text.
    pub append_system_prompt_local: Option<String>,
    /// Resolved skill allowlist. `Some(vec![])` means no skills; `None` means unchanged.
    pub skills: Option<Vec<String>>,
    /// Flags applied through the overlay but with a remaining gap (see `reason`).
    pub partial: Vec<Blocked>,
    /// Flags with no honored hook; nothing was applied for them.
    pub blocked: Vec<Blocked>,
    /// Flags accepted as no-ops, with the reason.
    pub notes: Vec<Blocked>,
}

fn builtin_tool_names() -> impl Iterator<Item = &'static str> {
    BUILTIN
        .iter()
        .chain(INTEGRATION_TOOLS)
        .chain(EXTRA_TOOLS)
        .copied()
}

/// Canonical tool names known to Dial, plus caller-supplied registered and operator names.
pub fn known_tool_names(extra: &[String]) -> Vec<String> {
    let mut out: Vec<String> = builtin_tool_names().map(str::to_owned).collect();
    out.extend(selectors::scoped_names().map(str::to_owned));
    out.extend(extra.iter().cloned());
    let mut seen = std::collections::HashSet::new();
    out.retain(|name| seen.insert(name.clone()));
    out
}

/// Split a comma-separated list, trimming whitespace and dropping empty items.
pub fn split_csv(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Normalize and deduplicate tool names, preserving first-seen order.
///
/// Only Dial-owned names are case-insensitive. Provider and operator names are exact.
pub fn normalize_tool_names(raw: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for name in split_csv(raw) {
        let canonical = match selectors::equivalent_owner(&name) {
            Some(owner) => owner,
            None => canonical_tool_name(&name),
        };
        let lower = canonical.to_ascii_lowercase();
        let normalized = if let Some(scope) = selectors::scoped(&name) {
            scope.selector.to_owned()
        } else if builtin_tool_names().any(|builtin| builtin == lower) {
            lower
        } else {
            name
        };
        if !out.contains(&normalized) {
            out.push(normalized);
        }
    }
    out
}

/// Reject tool names that are not known. Lists every unknown name at once.
pub fn validate_tool_names(requested: &[String], known: &[String]) -> Result<()> {
    let unknown: Vec<&str> = requested
        .iter()
        .filter(|name| !known.iter().any(|k| k == *name))
        .map(String::as_str)
        .collect();
    if unknown.is_empty() {
        return Ok(());
    }
    if unknown.iter().any(|name| selectors::is_qualified(name)) {
        bail!(
            "unknown tool(s) for --tools: {}; qualified selector {} (supported examples: search.paths, plan.view, shell.*)",
            unknown.join(", "),
            selectors::UNSUPPORTED
        );
    }
    bail!("unknown tool(s) for --tools: {}", unknown.join(", "));
}

/// Canonical name for a retired tool. `kernel` was merged into `eval` (`language = "py"`) and the
/// evidence family into `evidence`, so `--tools kernel` or `--tools workbench` selects the
/// successor. This is the single alias point for CLI tool and integration names; the table is
/// `config::tools::integrations::MERGED_INTEGRATIONS`, plus `working_state`, now `todo` state ops.
pub fn canonical_tool_name(name: &str) -> &str {
    if name.eq_ignore_ascii_case("working_state") {
        return "todo";
    }
    crate::config::tools::integrations::canonical_integration(name)
}

/// Integration-gated tools among `tools`, after alias canonicalization. These are the only names
/// that need `config.integrations` entries to be registered.
pub fn integrations_for_tools(tools: &[String]) -> Vec<String> {
    tools
        .iter()
        .map(|name| canonical_tool_name(name))
        .filter(|name| INTEGRATION_TOOLS.contains(name))
        .map(str::to_owned)
        .collect()
}

/// Resolve `--system-prompt`: a value containing a newline is literal text; otherwise it
/// is read as a file, and a failed read falls back to the literal value.
pub fn resolve_prompt_input(raw: &str) -> String {
    if raw.contains('\n') {
        return raw.to_owned();
    }
    std::fs::read_to_string(raw).unwrap_or_else(|_| raw.to_owned())
}

/// `--system-prompt` and `--system-prompt-template` cannot be combined.
pub fn validate_prompt_flags(args: &ToolFlagArgs) -> Result<()> {
    if args.system_prompt.is_some() && args.system_prompt_template.is_some() {
        bail!("--system-prompt and --system-prompt-template cannot be combined");
    }
    Ok(())
}

fn set_value(overlay: &mut toml::Table, table: &str, key: &str, value: toml::Value) {
    let entry = overlay
        .entry(table.to_owned())
        .or_insert_with(|| toml::Value::Table(toml::Table::new()));
    if let toml::Value::Table(t) = entry {
        t.insert(key.to_owned(), value);
    }
}

fn string_array(items: &[String]) -> toml::Value {
    toml::Value::Array(items.iter().cloned().map(toml::Value::String).collect())
}

/// Fold the flags into `overlay` (a config layer) and return the effective settings.
///
/// `base_integrations` is the current `integrations` list, needed for `--no-lsp` alone.
/// `extra_known_tools` are operator (`[tools.*]`) names and exact names from an already
/// discovered extension/MCP catalog. Configuration keys for servers or extensions are
/// not tool names: callers must not infer names from prefixes or start providers just
/// to validate flags. Unknown names remain errors until an authoritative catalog is available.
pub fn apply(
    args: &ToolFlagArgs,
    overlay: &mut toml::Table,
    base_integrations: &[String],
    extra_known_tools: &[String],
) -> Result<EffectiveSettings> {
    apply_with_registry(args, overlay, base_integrations, extra_known_tools, false)
}

fn apply_with_registry(
    args: &ToolFlagArgs,
    overlay: &mut toml::Table,
    base_integrations: &[String],
    extra_known_tools: &[String],
    defer_provider_names: bool,
) -> Result<EffectiveSettings> {
    validate_prompt_flags(args)?;
    let mut out = EffectiveSettings::default();
    let mut known = known_tool_names(extra_known_tools);

    // Tools: --tools wins over --no-tools; --no-tools alone means an empty allowlist.
    let tool_list = match (&args.tools, args.no_tools) {
        (Some(csv), _) => {
            let names = normalize_tool_names(csv);
            if defer_provider_names {
                out.deferred_tools = names
                    .iter()
                    .filter(|name| {
                        !known.contains(name)
                            && name.len() <= 64
                            && name
                                .bytes()
                                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
                    })
                    .cloned()
                    .collect();
                known.extend(out.deferred_tools.iter().cloned());
            }
            validate_tool_names(&names, &known)?;
            Some(names)
        }
        (None, true) => Some(Vec::new()),
        (None, false) => None,
    };
    let mut integrations = base_integrations.to_vec();
    if let Some(names) = &tool_list {
        set_value(overlay, "harness", "tools", string_array(names));
        integrations = integrations_for_tools(names);
    }
    out.tools = tool_list;

    // LSP is registered only when `integrations` contains `lsp`; removing it disables LSP,
    // including write-through diagnostics (lsp::tools is never called).
    if args.no_lsp {
        integrations.retain(|name| name != "lsp");
    }
    if out.tools.is_some() || args.no_lsp {
        set_value_root(overlay, "integrations", string_array(&integrations));
    }

    if args.no_rules {
        set_value(
            overlay,
            "portable_rules",
            "enabled",
            toml::Value::Boolean(false),
        );
    }

    out.skills = if args.no_skills {
        Some(Vec::new())
    } else {
        args.skills.as_deref().map(split_csv)
    };

    out.add_dirs = args.add_dir.clone();
    out.read_only_dirs = args.read_only_dir.clone();

    if let Some(raw) = &args.system_prompt {
        out.system_prompt = Some(resolve_prompt_input(raw));
    }
    if let Some(path) = &args.system_prompt_template {
        out.system_prompt_template = Some(path.clone());
    }
    if let Some(text) = &args.append_system_prompt {
        out.append_system_prompt = Some(text.clone());
    }
    if let Some(text) = &args.append_system_prompt_local {
        out.append_system_prompt_local = Some(text.clone());
    }

    if args.no_pty {
        set_value(overlay, "shell", "no_pty", toml::Value::Boolean(true));
    }

    if args.no_title {
        out.notes.push(Blocked {
            flag: "--no-title",
            reason: "Dial generates no session titles with a model; no title-generation code \
                     path exists to disable."
                .to_owned(),
        });
    }

    Ok(out)
}

/// Resolve flags for a launch that will call `Agent::set_launch` after normal provider
/// registration. Unknown API-valid identifiers are candidates, not accepted tools:
/// the launch must carry `deferred_tools` through to the agent before any model request.
/// This performs no provider discovery, process startup, or prefix-based authorization.
pub fn apply_for_launch(
    args: &ToolFlagArgs,
    overlay: &mut toml::Table,
    base_integrations: &[String],
    extra_known_tools: &[String],
) -> Result<EffectiveSettings> {
    apply_with_registry(args, overlay, base_integrations, extra_known_tools, true)
}

/// Set a root-level overlay key.
fn set_value_root(overlay: &mut toml::Table, key: &str, value: toml::Value) {
    overlay.insert(key.to_owned(), value);
}

#[cfg(test)]
mod tests;
