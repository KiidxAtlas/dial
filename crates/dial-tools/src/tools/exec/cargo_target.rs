//! Session-scoped Cargo build output for commands Dial runs.
//!
//! Each session gets one target directory under the workspace scratch dir, so concurrent sessions
//! stop contending for one `target/` lock. The directory is fixed per session, never per command.
//! An explicit `CARGO_TARGET_DIR` in the inherited environment is left alone, and a `--target-dir`
//! flag still wins because Cargo applies it after the environment. Copied workers have their own
//! root, so they get their own directory; shared-checkout workers share their session's.
//!
//! Each export touches a marker in the directory. Directories of other sessions whose marker is
//! older than [`STALE_AFTER`] are deleted by [`prune_stale`], so finished sessions do not leave
//! build output behind indefinitely. A new session first adopts the most recently used idle
//! directory ([`adopt_idle`]) so its first build is incremental instead of cold.

use crate::tools::fs::system::disk_free;
use anyhow::{Context, Result, ensure};
use std::ffi::OsStr;
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

const TARGET_ROOT: &str = "cargo-target";
const MAX_SESSION_LEN: usize = 128;
/// Records when Dial last exported the directory for a command.
const USED_MARKER: &str = ".dial-last-used";
/// Session target directories unused for this long are removed.
pub const STALE_AFTER: Duration = Duration::from_secs(3 * 24 * 60 * 60);
const DEFAULT_IDLE_MIB: u64 = 16 * 1024;
const BUILD_RESERVE: u64 = 512 * 1024 * 1024;
/// Another session's directory unused for this long, with no Cargo build holding it, may be
/// taken over by a new session.
pub const ADOPT_AFTER: Duration = Duration::from_secs(30 * 60);

/// Whether a session name is safe to use as one path component.
pub(crate) fn valid_session(session: &str) -> bool {
    !session.is_empty()
        && session.len() <= MAX_SESSION_LEN
        && session
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

/// The per-session target directory for a workspace root.
pub(crate) fn dir_for(root: &Path, session: &str) -> PathBuf {
    root.join(crate::workspace_copy::SCRATCH_DIR)
        .join(TARGET_ROOT)
        .join(session)
}

// Lease files stay outside movable target directories and are never unlinked: replacing a lock
// inode would allow two owners. Workspace clones retain a shared lease until their jobs finish.
fn lease_file(root: &Path, session: &str) -> Result<File> {
    ensure!(valid_session(session), "invalid Cargo session name");
    let base = root
        .join(crate::workspace_copy::SCRATCH_DIR)
        .join(TARGET_ROOT);
    let dir = base.join(".leases");
    crate::platform::atomic::private_dir(&dir)?;
    // Leases exist from the first launch, so without this a clean project would show a change.
    // Best effort: the ignore file only affects what Git reports.
    if let Ok(mut ignore) = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(base.join(".gitignore"))
    {
        let _ = std::io::Write::write_all(&mut ignore, b"*\n");
    }
    let file = crate::platform::fs::open_nofollow_nonblocking(
        OpenOptions::new().read(true).write(true).create(true),
        &dir.join(session),
    )?;
    ensure!(
        file.metadata()?.is_file()
            && crate::platform::fs::owned_by_current_user(&file)?
            && crate::platform::fs::link_count(&file)? == 1,
        "unsafe Cargo target lease"
    );
    Ok(file)
}

#[derive(Debug)]
pub(crate) struct TargetLease {
    file: File,
}

impl Drop for TargetLease {
    fn drop(&mut self) {
        // A concurrent spawn can inherit the open-file description until exec, even with
        // CLOEXEC. Explicitly unlock here so closing only our descriptor cannot delay release.
        if let Err(error) = self.file.unlock() {
            eprintln!("dial: could not release Cargo target lease: {error}");
        }
    }
}

pub(crate) fn session_lease(root: &Path, session: &str) -> Result<Arc<TargetLease>> {
    let file = lease_file(root, session)?;
    file.try_lock_shared()
        .map_err(std::io::Error::from)
        .context("Cargo session target is being maintained; retry after maintenance")?;
    Ok(Arc::new(TargetLease { file }))
}

fn maintenance_lease(root: &Path, session: &str) -> Option<TargetLease> {
    let file = lease_file(root, session).ok()?;
    file.try_lock().ok()?;
    Some(TargetLease { file })
}

/// Chooses the directory to export: none when the inherited environment already names one.
fn chosen<'a>(inherited: Option<&OsStr>, dir: Option<&'a Path>) -> Option<&'a Path> {
    match inherited {
        Some(_) => None,
        None => dir,
    }
}

/// Exports `CARGO_TARGET_DIR` on `command` unless the process environment already sets one.
pub(crate) fn apply(command: &mut Command, dir: Option<PathBuf>) {
    // Named-shell state and callers such as edit preview may already set an override on
    // this command; checking only Dial's inherited environment would overwrite it.
    if command.get_envs().any(|(key, _)| {
        if cfg!(windows) {
            key.to_string_lossy()
                .eq_ignore_ascii_case("CARGO_TARGET_DIR")
        } else {
            key == OsStr::new("CARGO_TARGET_DIR")
        }
    }) {
        return;
    }
    let inherited = std::env::var_os("CARGO_TARGET_DIR");
    if let Some(dir) = chosen(inherited.as_deref(), dir.as_deref()) {
        mark_used(dir);
        command.env("CARGO_TARGET_DIR", dir);
    }
}

/// Refreshes the last-used marker of an existing target directory. Cargo creates the directory on
/// its first build; a command that never runs Cargo leaves nothing behind.
pub(crate) fn mark_used(dir: &Path) {
    if dir.is_dir() {
        let _ = std::fs::write(dir.join(USED_MARKER), b"");
    }
}

/// When `session` has no target directory yet, renames the most recently used directory of another
/// session that has been idle for at least `idle` and is not locked by a running Cargo build, so
/// the new session starts with a warm cache. Returns the directory that was adopted.
pub fn adopt_idle(root: &Path, session: &str, idle: Duration) -> Option<PathBuf> {
    if !valid_session(session) {
        return None;
    }
    let own = dir_for(root, session);
    if own.exists() {
        return None;
    }
    let mut candidates = idle_directories(root, session, idle);
    candidates.sort_by_key(|(_, used)| std::cmp::Reverse(*used));
    for (candidate, _) in candidates {
        let name = candidate.file_name()?.to_str()?;
        let Some(_lease) = maintenance_lease(root, name) else {
            continue;
        };
        let Ok(_build_locks) = cargo_build_locks(&candidate) else {
            continue;
        };
        // Recheck after taking ownership; another maintainer may already have moved it.
        if own.exists() || !candidate.is_dir() {
            continue;
        }
        if std::fs::rename(&candidate, &own).is_ok() {
            mark_used(&own);
            return Some(candidate);
        }
    }
    None
}

/// Hold every existing Cargo profile lock through maintenance, including cross-target profiles.
/// Enumeration errors, links and unexpectedly large layouts fail closed rather than imply idle.
fn cargo_build_locks(dir: &Path) -> Result<Vec<File>> {
    let mut pending = vec![(dir.to_path_buf(), 0)];
    let mut locks = Vec::new();
    let mut entries = 0;
    while let Some((path, depth)) = pending.pop() {
        for entry in std::fs::read_dir(&path)? {
            let entry = entry?;
            entries += 1;
            ensure!(
                entries <= 1024,
                "Cargo target layout exceeds maintenance bound"
            );
            let kind = entry.file_type()?;
            ensure!(!kind.is_symlink(), "Cargo target layout contains a link");
            if !kind.is_dir() {
                continue;
            }
            let lock = entry.path().join(".cargo-lock");
            match crate::platform::fs::open_nofollow_nonblocking(
                OpenOptions::new().read(true).write(true),
                &lock,
            ) {
                Ok(file) => {
                    ensure!(file.metadata()?.is_file(), "invalid Cargo profile lock");
                    file.try_lock()
                        .map_err(std::io::Error::from)
                        .context("Cargo build holds its profile lock")?;
                    locks.push(file);
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    // Only a target triple can contain a second profile level. Never enumerate
                    // profile artifacts (deps/incremental can contain millions of entries).
                    if depth == 0 {
                        pending.push((entry.path(), depth + 1));
                    }
                }
                Err(error) => return Err(error.into()),
            }
        }
    }
    Ok(locks)
}

#[cfg(test)]
fn cargo_build_running(dir: &Path) -> bool {
    cargo_build_locks(dir).is_err()
}

/// Other sessions' target directories unused for at least `idle`, with their last-use time.
fn idle_directories(root: &Path, keep_session: &str, idle: Duration) -> Vec<(PathBuf, SystemTime)> {
    let scratch = root.join(crate::workspace_copy::SCRATCH_DIR);
    let base = scratch.join(TARGET_ROOT);
    if !scratch.symlink_metadata().is_ok_and(|m| m.is_dir())
        || !base.symlink_metadata().is_ok_and(|m| m.is_dir())
    {
        return Vec::new();
    }
    let Ok(entries) = std::fs::read_dir(&base) else {
        return Vec::new();
    };
    let now = SystemTime::now();
    entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let name = name.to_str()?;
            // Never follow a link out of the scratch directory.
            if name == keep_session
                || !valid_session(name)
                || !entry.file_type().is_ok_and(|kind| kind.is_dir())
            {
                return None;
            }
            let path = entry.path();
            let used = std::fs::metadata(path.join(USED_MARKER))
                .or_else(|_| std::fs::metadata(&path))
                .and_then(|meta| meta.modified())
                .ok()?;
            now.duration_since(used)
                .is_ok_and(|age| age >= idle)
                .then_some((path, used))
        })
        .collect()
}

// A best-effort launch guard, not a shell interpreter or a reservation. Never block
// cleanup, custom destinations or arbitrary scripts on the managed target's behalf.
pub(super) fn preflight(
    ws: &crate::tools::Workspace,
    script: &str,
) -> Option<crate::tools::ToolOutput> {
    if !script.contains("cargo") || std::env::var_os("CARGO_TARGET_DIR").is_some() {
        return None;
    }
    let target = ws.cargo_target_dir()?;
    check_build_space(script, || {
        disk_free(&target).or_else(|| disk_free(target.parent()?))
    })
}

fn check_build_space(
    script: &str,
    available: impl FnOnce() -> Option<u64>,
) -> Option<crate::tools::ToolOutput> {
    if script.contains("CARGO_TARGET_DIR") {
        return None;
    }
    let command = super::bash_interceptor::sole_command(script)?;
    let words = crate::runtime::arguments::split_words(&command);
    let (program, args) = words.split_first()?;
    if !matches!(
        Path::new(program).file_name().and_then(OsStr::to_str),
        Some("cargo" | "cargo.exe")
    ) || args.iter().any(|arg| {
        matches!(arg.as_str(), "--target-dir" | "-h" | "--help") || arg.starts_with("--target-dir=")
    }) {
        return None;
    }
    let args = match args.split_first() {
        Some((selector, rest)) if selector.starts_with('+') => rest,
        _ => args,
    };
    let subcommand = args.iter().find(|arg| !arg.starts_with('-'));
    if matches!(
        subcommand.map(String::as_str),
        Some(
            "build"
                | "b"
                | "check"
                | "c"
                | "clippy"
                | "test"
                | "t"
                | "doc"
                | "bench"
                | "nextest"
                | "run"
                | "r"
                | "rustc"
                | "install"
        )
    ) && let Some(bytes) = available().filter(|bytes| *bytes < BUILD_RESERVE)
    {
        let mut refusal = crate::tools::ToolOutput::err(format!("Cargo command not started: only {} MiB free on the session target volume. Free space to at least {} MiB or choose --target-dir on another volume.", bytes >> 20, BUILD_RESERVE >> 20)).with_effects(crate::runtime::execution::Effects::None);
        refusal.data = Some(
            serde_json::json!({"resource_exhausted":true,"available_bytes":bytes,"required_bytes":BUILD_RESERVE}),
        );
        return Some(refusal);
    }
    None
}

/// Free space below which builds are likely to fill the volume soon.
const LOW_SPACE: u64 = 10 * 1024 * 1024 * 1024;
/// Least time between two notes about it in one session.
const LOW_SPACE_EVERY: Duration = Duration::from_secs(30 * 60);

/// Advice for a heavy build started while little space is left. It never holds the build back.
pub(super) fn low_space_note(ws: &crate::tools::Workspace, script: &str) -> Option<String> {
    super::schedule::build_slots::classify(script)?;
    let free = disk_free(ws.root()).filter(|bytes| *bytes < LOW_SPACE)?;
    ws.schedule.space_note_due(LOW_SPACE_EVERY).then(|| {
        format!(
            "[hint] Only {:.1} GiB free on the volume this project builds on, and every session's builds share it. Avoid new build directories and remove build output this session created and no longer needs. Leave other sessions' directories alone; tell the user if more space is needed.",
            free as f64 / f64::from(1u32 << 30)
        )
    })
}

fn idle_budget(mib: Option<u64>, available: Option<u64>) -> Option<u64> {
    let limit = mib?.checked_mul(1024 * 1024)?;
    Some(available.map_or(limit, |bytes| {
        limit.min(bytes.saturating_sub(BUILD_RESERVE) / 4)
    }))
}

/// Background maintenance after adoption. Active and recently used targets never
/// compete for the idle budget. Invalid overrides retain age-only cleanup.
pub fn prune_stale(root: &Path, keep_session: &str, stale: Duration) -> Vec<PathBuf> {
    let mib = match std::env::var_os("DIAL_CARGO_IDLE_MIB") {
        None => Some(DEFAULT_IDLE_MIB),
        Some(raw) => raw.to_str().and_then(|s| s.parse::<u64>().ok()),
    };
    let available = disk_free(
        &root
            .join(crate::workspace_copy::SCRATCH_DIR)
            .join(TARGET_ROOT),
    );
    let budget = idle_budget(mib, available);
    prune_idle(root, keep_session, stale, ADOPT_AFTER, budget)
}

// Count logical bytes per path, not allocated blocks. Stop as soon as a cache
// cannot fit; do not follow links or infer sizes from partial enumeration.
fn remaining_budget(path: &Path, mut left: u64) -> std::io::Result<Option<u64>> {
    let mut pending = vec![path.to_owned()];
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_dir() {
                pending.push(entry.path());
            } else if kind.is_file() {
                let Some(rest) = left.checked_sub(entry.metadata()?.len()) else {
                    return Ok(None);
                };
                left = rest;
            }
        }
    }
    Ok(Some(left))
}

fn prune_idle(
    root: &Path,
    keep_session: &str,
    stale: Duration,
    idle: Duration,
    mut budget: Option<u64>,
) -> Vec<PathBuf> {
    let mut removed = Vec::new();
    let mut candidates = idle_directories(root, keep_session, stale.min(idle));
    candidates.sort_by_key(|(_, used)| std::cmp::Reverse(*used));
    for (path, used) in candidates {
        let Some(name) = path.file_name().and_then(OsStr::to_str) else {
            continue;
        };
        let Some(_lease) = maintenance_lease(root, name) else {
            continue;
        };
        if !path.symlink_metadata().is_ok_and(|m| m.is_dir()) {
            continue;
        }
        let Ok(build_locks) = cargo_build_locks(&path) else {
            continue;
        };
        // Recheck the snapshot under both locks before removing anything.
        let marker = path.join(USED_MARKER).symlink_metadata();
        let marked = marker.as_ref().is_ok_and(|m| m.is_file());
        let current = match marker {
            Ok(meta) if marked => meta.modified(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                path.symlink_metadata().and_then(|m| m.modified())
            }
            _ => continue,
        };
        if current.ok() != Some(used) {
            continue;
        }
        if !used.elapsed().is_ok_and(|age| age >= stale) {
            // Only apply early eviction to Dial-marked Cargo output.
            let Some(left) = budget.filter(|_| marked && !build_locks.is_empty()) else {
                continue;
            };
            match remaining_budget(&path, left) {
                Ok(Some(rest)) => {
                    budget = Some(rest);
                    continue;
                }
                Ok(None) => {}
                Err(_) => continue,
            }
        }
        if std::fs::remove_dir_all(&path).is_ok() {
            removed.push(path);
        }
    }
    removed
}

#[cfg(test)]
mod tests;
