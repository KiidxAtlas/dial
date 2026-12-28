//! Built-in adapter catalogue and automatic selection by
//! program extension and project root markers when no adapter is named.
use crate::config::tools::dap::DapAdapterConfig;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

/// Preference order when several adapters match equally (declaration order).
const ORDER: &[&str] = &[
    "gdb",
    "lldb-dap",
    "codelldb",
    "debugpy",
    "dlv",
    "js-debug-adapter",
    "netcoredbg",
    "kotlin-debug-adapter",
    "rdbg",
    "php-debug-adapter",
    "bash-debug-adapter",
    "dart-debug-adapter",
    "flutter-debug-adapter",
    "elixir-ls-debugger",
];

/// Resolve a bare command on PATH or in Dial's managed tools directory; paths with separators
/// resolve against `root`, the adapter's spawn cwd.
pub fn which(program: &Path, root: &Path) -> Option<PathBuf> {
    if program.components().count() > 1 {
        return crate::platform::fs::find_program(&root.join(program), None);
    }
    let name = program.to_str()?;
    let user_dir = crate::config::types::default_user_dir();
    let env = crate::setup::deps::Env::current(&user_dir).outside_workspace(root);
    adapter_program(name, &env)
}

fn adapter_program(name: &str, env: &crate::setup::deps::Env) -> Option<PathBuf> {
    match name {
        "debugpy-adapter" => {
            crate::setup::deps::locate(crate::setup::deps::recipe("debugpy")?, env)
        }
        "dlv" => crate::setup::deps::locate(crate::setup::deps::recipe("dlv")?, env),
        _ => env.find(name),
    }
}

// The built-in Python adapter can also run as a standalone console script.
fn resolved(config: &DapAdapterConfig, root: &Path) -> Option<DapAdapterConfig> {
    let mut selected = config.clone();
    if !config.address.is_empty() {
        return Some(selected);
    }
    if config.program == Path::new("python")
        && config.args == ["-m", "debugpy.adapter"]
        && let Some(adapter) = which(Path::new("debugpy-adapter"), root)
    {
        selected.program = adapter;
        selected.args.clear();
    } else {
        selected.program = which(&config.program, root)?;
    }
    Some(selected)
}

fn marker_present(dir: &Path, marker: &str) -> bool {
    if let Some(suffix) = marker.strip_prefix('*') {
        return std::fs::read_dir(dir).is_ok_and(|entries| {
            entries
                .flatten()
                .any(|entry| entry.file_name().to_string_lossy().ends_with(suffix))
        });
    }
    dir.join(marker).exists()
}

/// True when a root marker exists in `start` or any ancestor up to and including `root`.
fn root_match(start: &Path, root: &Path, markers: &[String]) -> bool {
    let mut dir = Some(start);
    while let Some(current) = dir {
        if markers.iter().any(|marker| marker_present(current, marker)) {
            return true;
        }
        if current == root {
            break;
        }
        dir = current.parent().filter(|parent| parent.starts_with(root));
    }
    false
}

fn rank(name: &str) -> usize {
    ORDER.iter().position(|n| *n == name).unwrap_or(ORDER.len())
}

/// Pick an adapter for a session. An explicit `requested` name wins; otherwise the program's
/// extension narrows candidates, root markers break ties, then the built-in preference order. Only
/// adapters whose executable is installed are considered.
pub fn select(
    catalogue: &BTreeMap<String, DapAdapterConfig>,
    requested: Option<&str>,
    program: Option<&Path>,
    root: &Path,
) -> Result<(String, DapAdapterConfig), String> {
    if let Some(name) = requested {
        let config = catalogue.get(name).ok_or_else(|| {
            format!(
                "unknown DAP adapter {name:?}; known: {}",
                catalogue.keys().cloned().collect::<Vec<_>>().join(", ")
            )
        })?;
        return resolved(config, root).map(|selected| (name.to_owned(), selected)).ok_or_else(|| format!(
            "DAP adapter {name:?} needs `{}` on PATH; install it or configure [dap.{name}] program",
            config.program.display()
        ));
    }
    let candidates = ranked(catalogue, program, root);
    let installed = candidates.iter().find_map(|(name, config)| {
        resolved(config, root).map(|selected| ((*name).clone(), selected))
    });
    installed.ok_or_else(|| {
        if candidates.is_empty() {
            "no DAP adapter matches this program or project; pass `adapter` (e.g. gdb, lldb-dap, debugpy, dlv) or configure [dap.<id>]".to_owned()
        } else {
            format!(
                "matching DAP adapters are not installed: {}; install one or pass `adapter`",
                candidates
                    .iter()
                    .map(|(name, config)| format!("{name} (`{}`)", config.program.display()))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        }
    })
}

/// Adapters matching `program` (by extension) or the project (by root markers), best first.
fn ranked<'a>(
    catalogue: &'a BTreeMap<String, DapAdapterConfig>,
    program: Option<&Path>,
    root: &Path,
) -> Vec<(&'a String, &'a DapAdapterConfig)> {
    let extension = program
        .and_then(|p| p.extension())
        .map(|e| format!(".{}", e.to_string_lossy().to_lowercase()));
    let start = program
        .and_then(|p| if p.is_dir() { Some(p) } else { p.parent() })
        .unwrap_or(root);
    let mut candidates: Vec<(bool, bool, usize, &String, &DapAdapterConfig)> = catalogue
        .iter()
        .map(|(name, config)| {
            let ext = extension.as_ref().is_some_and(|ext| {
                config
                    .file_types
                    .iter()
                    .any(|t| t.eq_ignore_ascii_case(ext))
            });
            let marker = root_match(start, root, &config.root_markers);
            (ext, marker, rank(name), name, config)
        })
        .filter(|(ext, marker, ..)| if extension.is_some() { *ext } else { *marker })
        .collect();
    // Extension match first, then root marker, then preference order.
    candidates.sort_by_key(|(ext, marker, rank, ..)| (!*ext, !*marker, *rank));
    candidates
        .into_iter()
        .map(|(.., name, config)| (name, config))
        .collect()
}

/// The best adapter `select` would want that is missing but has a Dial install recipe for its
/// bare program name, as `(adapter, recipe id)`. `None` when one is installed already, nothing
/// matches, or no matching adapter can be installed.
pub fn installable(
    catalogue: &BTreeMap<String, DapAdapterConfig>,
    requested: Option<&str>,
    program: Option<&Path>,
    root: &Path,
) -> Option<(String, String)> {
    let candidates: Vec<(&String, &DapAdapterConfig)> = match requested {
        Some(name) => catalogue.get_key_value(name).into_iter().collect(),
        None => ranked(catalogue, program, root),
    };
    if candidates
        .iter()
        .any(|(_, config)| resolved(config, root).is_some())
    {
        return None;
    }
    candidates.into_iter().find_map(|(name, config)| {
        let bare = config.program.to_str()?;
        if (bare == "python" && config.args == ["-m", "debugpy.adapter"])
            || bare == "debugpy-adapter"
        {
            return Some((name.clone(), "debugpy".to_owned()));
        }
        (config.address.is_empty()
            && config.program.components().count() == 1
            && crate::setup::deps::recipe(bare).is_some())
        .then(|| (name.clone(), bare.to_owned()))
    })
}

/// Whether one of this project's languages can be debugged, and the single next step if not.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectDebugger {
    /// The adapter Dial would use, or the preferred one when none is installed.
    pub adapter: String,
    /// File extensions it debugs, such as `.py`.
    pub file_types: Vec<String>,
    pub installed: bool,
    /// Setup capability that installs `adapter`, when Dial has one.
    pub setup_id: Option<String>,
    /// What to do when nothing is installed; empty when it is ready.
    pub fix: String,
}

/// Debuggers for the languages `root`'s markers name, one row per language family. Adapters that
/// share a file type are alternatives, so any installed one makes that family ready. Read-only:
/// nothing is started or installed.
pub fn project_debuggers(
    configured: &BTreeMap<String, DapAdapterConfig>,
    root: &Path,
) -> Vec<ProjectDebugger> {
    let catalogue = crate::config::tools::dap::catalogue(configured);
    let mut families: Vec<Vec<(&String, &DapAdapterConfig)>> = Vec::new();
    for (name, config) in ranked(&catalogue, None, root) {
        // `.git` marks any repository, not a language.
        if !config
            .root_markers
            .iter()
            .any(|marker| marker != ".git" && marker_present(root, marker))
        {
            continue;
        }
        let family = families.iter_mut().find(|family| {
            family.iter().any(|(_, other)| {
                config
                    .file_types
                    .iter()
                    .any(|file_type| other.file_types.contains(file_type))
            })
        });
        match family {
            Some(family) => family.push((name, config)),
            None => families.push(vec![(name, config)]),
        }
    }
    families
        .into_iter()
        .map(|family| {
            let ready = family
                .iter()
                .find(|(_, config)| resolved(config, root).is_some());
            let setup = family.iter().find_map(|(name, _)| {
                installable(&catalogue, Some(name.as_str()), None, root).map(|(_, id)| (*name, id))
            });
            let (adapter, setup_id, fix) = match (ready, setup) {
                (Some((name, _)), _) => (*name, None, String::new()),
                (None, Some((name, id))) => {
                    let fix = format!("Set up {id} with `dial doctor --fix {id}`");
                    (name, Some(id), fix)
                }
                (None, None) => {
                    let mut programs: Vec<String> = family
                        .iter()
                        .map(|(_, config)| format!("`{}`", config.program.display()))
                        .collect();
                    programs.dedup();
                    let fix = format!("Install {} and put it on PATH", programs.join(" or "));
                    (family[0].0, None, fix)
                }
            };
            ProjectDebugger {
                adapter: adapter.clone(),
                file_types: catalogue[adapter].file_types.clone(),
                installed: ready.is_some(),
                setup_id,
                fix,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests;
