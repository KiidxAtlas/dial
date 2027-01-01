//! Opt-in search context. Only a stable release number and a fixed ecosystem label may
//! leave this module. Never include parser diagnostics, paths or registry URLs in errors.

use super::{ToolContext, Workspace};
use crate::tools::knowledge::evidence::source;
use serde::Deserialize;
use std::collections::BTreeMap;

#[cfg(test)]
mod tests;

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Dependency {
    pub(super) version: String,
    pub(super) ecosystem: &'static str,
}

#[derive(Deserialize)]
struct CargoLock {
    package: Vec<Crate>,
}

#[derive(Deserialize)]
struct Crate {
    name: String,
    source: Option<String>,
    version: String,
}

#[derive(Deserialize)]
struct NpmLock {
    packages: BTreeMap<String, NpmPackage>,
}

#[derive(Deserialize)]
struct NpmPackage {
    name: Option<String>,
    version: Option<String>,
    resolved: Option<String>,
    #[serde(default)]
    private: bool,
}

fn lockfile(ws: &Workspace, name: &str) -> Result<Option<String>, String> {
    const MAX_BYTES: u64 = 8 * 1024 * 1024;
    let denied = || format!("cannot safely read {name} for package search");
    let path = ws.root().join(name);
    if ws.sandbox_hides(&path) || ws.resolve_read(name).map_err(|_| denied())? != path {
        return Err(denied());
    }
    match source::read_bounded(ws, name, MAX_BYTES) {
        Ok(bytes) => String::from_utf8(bytes).map(Some).map_err(|_| denied()),
        Err(error)
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
        {
            Ok(None)
        }
        Err(_) => Err(denied()),
    }
}

fn valid_name(package: &str) -> bool {
    let plain = |name: &str| {
        name.as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    };
    package.len() <= 214
        && match package.strip_prefix('@') {
            Some(scoped) => scoped
                .split_once('/')
                .is_some_and(|(scope, name)| plain(scope) && plain(name)),
            None => plain(package),
        }
}

fn record(
    found: &mut Option<Dependency>,
    ecosystem: &'static str,
    version: String,
) -> Result<(), String> {
    // Even valid semver suffixes can contain arbitrary workspace-specific labels.
    let mut parts = version.split('.');
    if !(0..3).all(|_| {
        parts
            .next()
            .is_some_and(|n| n.parse::<u32>().is_ok_and(|v| v.to_string() == n))
    }) || parts.next().is_some()
    {
        return Err("package search requires a stable x.y.z release".into());
    }
    let dep = Dependency { version, ecosystem };
    if found.as_ref().is_some_and(|previous| previous != &dep) {
        return Err("multiple locked versions or ecosystems; omit package and specify the desired version in the query".into());
    }
    *found = Some(dep);
    Ok(())
}

/// Resolve only the caller's explicit package, refusing aliases and ambiguous releases.
pub(super) fn resolve(ctx: &ToolContext<'_>, package: &str) -> Result<Dependency, String> {
    if !valid_name(package) {
        return Err("expected a public package name without a version".into());
    }
    let mut found = None;
    if !package.starts_with('@')
        && let Some(raw) = lockfile(ctx.workspace, "Cargo.lock")?
    {
        let lock: CargoLock = toml::from_str(&raw).map_err(|_| "cannot parse Cargo.lock")?;
        for entry in lock
            .package
            .into_iter()
            .filter(|entry| entry.name == package)
        {
            if entry.source.as_deref()
                != Some("registry+https://github.com/rust-lang/crates.io-index")
            {
                return Err("package is not locked to crates.io".into());
            }
            record(&mut found, "cargo", entry.version)?;
        }
    }
    if let Some(raw) = lockfile(ctx.workspace, "package-lock.json")? {
        let lock: NpmLock = serde_json::from_str(&raw).map_err(
            |_| "expected package-lock.json with a packages map (npm lockfile v2 or v3)",
        )?;
        let key = format!("node_modules/{package}");
        let filename = package.rsplit_once('/').map_or(package, |(_, name)| name);
        for (path, entry) in lock.packages {
            if !path
                .strip_suffix(&key)
                .is_some_and(|prefix| prefix.is_empty() || prefix.ends_with('/'))
            {
                continue;
            }
            let version = entry.version.ok_or("missing npm package version")?;
            let url = format!("https://registry.npmjs.org/{package}/-/{filename}-{version}.tgz");
            if entry.private
                || entry.name.is_some_and(|name| name != package)
                || entry.resolved.as_deref() != Some(url.as_str())
            {
                return Err("package is not locked to its public npm registry tarball".into());
            }
            record(&mut found, "npm", version)?;
        }
    }
    found
        .ok_or_else(|| "package not found in workspace-root Cargo.lock or package-lock.json".into())
}
