//! `dial gc`: reclaim disk space held by Dial state.
//!
//! Sweeps, in the order they run: `stale` (dangling artifact lifecycle records), `blobs` (unreferenced
//! content-addressed artifacts), `archive` (cold sessions moved to `sessions/archive/`), `wal`
//! (SQLite WAL checkpoints), `subagents` (idle worker transcript directories) and
//! `orphaned-projects` (idle state of other projects whose directory no longer exists). With no
//! sweep flag, blobs, archive and wal run; the others are opt-in because they delete history.
//! Dry-run is the default and touches nothing; `--apply` takes `gc.sqlite3.lock` first.
use std::{
    collections::HashSet,
    fs,
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use regex::bytes::Regex;
use rusqlite::Connection;
use serde::Serialize;
use serde_json::Value;

use crate::cli::out::{self, Column, Style};
use crate::config::paths::Layout;
use crate::config::settings_store;
use crate::storage::checkpoint::SHELL_SNAPSHOT_DIR;
use crate::storage::retention::{self, ArchiveRecord, Candidate, RetentionPolicy, Store, Verdict};
use crate::units::human_bytes;

pub const DEFAULT_COLD_ARCHIVE_AFTER_DAYS: u64 = 30;
pub const DEFAULT_RETAIN_NEWEST_GLOBAL: usize = 20;
pub const DEFAULT_RETAIN_NEWEST_PER_CWD: usize = 10;
pub const DEFAULT_STALE_RETAIN_NEWEST: usize = 20;
pub const DEFAULT_STALE_RETAIN_DAYS: u64 = 30;
pub const DEFAULT_PRUNE_AFTER_DAYS: u64 = 30;
const SUBAGENTS_DIR: &str = "subagents";
const ARTIFACTS_DIR: &str = "artifacts";
const LIFECYCLE_DIR: &str = ".lifecycle";
const ARCHIVE_DIR: &str = "archive";
const SPOOL_PREFIX: &str = ".spool-";
const SCAN_ATTEMPTS: usize = 3;
const BUSY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
/// Session header lines are read with a cap so a corrupt file cannot exhaust memory.
const HEADER_LIMIT: u64 = 64 * 1024;

/// Arguments for `dial gc [flags]`.
#[derive(Debug, Clone, Default, clap::Args)]
pub struct GcArgs {
    /// Clean up. Without this, only report what would change.
    #[arg(long)]
    pub apply: bool,
    /// Print JSON.
    #[arg(long)]
    pub json: bool,
    /// Delete saved output that no session uses.
    #[arg(long)]
    pub blobs: bool,
    /// Move old sessions to the archive.
    #[arg(long)]
    pub archive: bool,
    /// Compact database logs.
    #[arg(long)]
    pub wal: bool,
    /// Delete records of saved output that is gone (only when asked).
    #[arg(long)]
    pub stale: bool,
    /// Delete subagent transcripts untouched for `--prune-after-days` (only when asked).
    #[arg(long)]
    pub subagents: bool,
    /// Delete saved data of projects whose folder is gone and that is untouched for
    /// `--prune-after-days` (only when asked).
    #[arg(long)]
    pub orphaned_projects: bool,
    /// Age in days after which `--subagents` and `--orphaned-projects` delete.
    #[arg(long, value_name = "DAYS")]
    pub prune_after_days: Option<u64>,
    /// Sessions untouched for this many days are archived (0 archives every unprotected one).
    #[arg(long, value_name = "DAYS")]
    pub cold_archive_after_days: Option<u64>,
    /// Newest sessions protected globally from archiving.
    #[arg(long, value_name = "N")]
    pub retain_newest_global: Option<usize>,
    /// Newest sessions protected per working directory.
    #[arg(long, value_name = "N")]
    pub retain_newest_per_cwd: Option<usize>,
    /// Newest stale records kept regardless of age.
    #[arg(long, value_name = "N")]
    pub stale_retain_newest: Option<usize>,
    /// Stale records older than this many days are pruned.
    #[arg(long, value_name = "DAYS")]
    pub stale_retain_days: Option<u64>,
}

/// Retention settings an apply run used; stored with the run record.
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppliedSettings {
    pub cold_archive_after_days: u64,
    pub retain_newest_global: usize,
    pub retain_newest_per_cwd: usize,
    pub stale_retain_newest: usize,
    pub stale_retain_days: u64,
    pub prune_after_days: u64,
}

impl AppliedSettings {
    fn archive_policy(&self) -> RetentionPolicy {
        RetentionPolicy {
            cold_archive_after_days: self.cold_archive_after_days,
            retain_newest_global: self.retain_newest_global,
            retain_newest_per_cwd: self.retain_newest_per_cwd,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BlobResult {
    pub referenced: usize,
    pub candidates: usize,
    pub would_delete: usize,
    pub deleted: usize,
    pub bytes: u64,
    /// Referenced artifacts whose bodies are absent. They hold nothing to keep.
    pub missing_references: usize,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveResult {
    pub scanned: usize,
    pub skipped_recent: usize,
    pub kept_newest_global: usize,
    pub kept_newest_per_cwd: usize,
    pub not_cold: usize,
    pub would_archive: usize,
    pub archived: usize,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct StaleResult {
    pub dangling_records: usize,
    pub kept_newest: usize,
    pub would_delete: usize,
    pub deleted: usize,
    pub bytes: u64,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WalDatabase {
    pub db_path: String,
    pub wal_bytes: u64,
    pub would_checkpoint: bool,
    pub checkpointed: bool,
    pub busy: i64,
    pub log: i64,
    pub checkpointed_frames: i64,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WalResult {
    pub databases: Vec<WalDatabase>,
    pub wal_bytes: u64,
    pub would_checkpoint: bool,
    pub checkpointed: bool,
    pub errors: Vec<String>,
}

/// A directory sweep: whole directories untouched for `prune_after_days` are deleted.
#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PruneResult {
    pub scanned: usize,
    /// Directories still in use: recently modified, or (for projects) with a live or unknown
    /// project directory.
    pub kept: usize,
    pub would_delete: usize,
    pub deleted: usize,
    pub bytes: u64,
    pub errors: Vec<String>,
}

/// Full gc report. Serialized as camelCase JSON, with `stateDir` as the Dial state directory.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GcReport {
    pub state_dir: String,
    pub lock_path: String,
    pub apply: bool,
    pub settings: AppliedSettings,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stale: Option<StaleResult>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blobs: Option<BlobResult>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub archive: Option<ArchiveResult>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wal: Option<WalResult>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subagents: Option<PruneResult>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub orphaned_projects: Option<PruneResult>,
}

impl GcReport {
    /// Every error from every sweep that ran, in sweep order.
    pub fn errors(&self) -> Vec<&str> {
        let mut out = Vec::new();
        if let Some(s) = &self.stale {
            out.extend(s.errors.iter().map(String::as_str));
        }
        if let Some(b) = &self.blobs {
            out.extend(b.errors.iter().map(String::as_str));
        }
        if let Some(a) = &self.archive {
            out.extend(a.errors.iter().map(String::as_str));
        }
        if let Some(w) = &self.wal {
            out.extend(w.errors.iter().map(String::as_str));
        }
        for p in [&self.subagents, &self.orphaned_projects]
            .into_iter()
            .flatten()
        {
            out.extend(p.errors.iter().map(String::as_str));
        }
        out
    }
}

/// Which sweeps a set of flags selects. With no sweep flag: blobs, archive and wal; stale,
/// subagents and orphaned projects are opt-in. With any sweep flag: exactly the flagged ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Selection {
    pub stale: bool,
    pub blobs: bool,
    pub archive: bool,
    pub wal: bool,
    pub subagents: bool,
    pub orphaned_projects: bool,
}

pub fn select(args: &GcArgs) -> Selection {
    let any = args.blobs
        || args.archive
        || args.wal
        || args.stale
        || args.subagents
        || args.orphaned_projects;
    if any {
        Selection {
            stale: args.stale,
            blobs: args.blobs,
            archive: args.archive,
            wal: args.wal,
            subagents: args.subagents,
            orphaned_projects: args.orphaned_projects,
        }
    } else {
        Selection {
            stale: false,
            blobs: true,
            archive: true,
            wal: true,
            subagents: false,
            orphaned_projects: false,
        }
    }
}

pub fn applied_settings(args: &GcArgs) -> AppliedSettings {
    AppliedSettings {
        cold_archive_after_days: args
            .cold_archive_after_days
            .unwrap_or(DEFAULT_COLD_ARCHIVE_AFTER_DAYS),
        retain_newest_global: args
            .retain_newest_global
            .unwrap_or(DEFAULT_RETAIN_NEWEST_GLOBAL),
        retain_newest_per_cwd: args
            .retain_newest_per_cwd
            .unwrap_or(DEFAULT_RETAIN_NEWEST_PER_CWD),
        stale_retain_newest: args
            .stale_retain_newest
            .unwrap_or(DEFAULT_STALE_RETAIN_NEWEST),
        stale_retain_days: args.stale_retain_days.unwrap_or(DEFAULT_STALE_RETAIN_DAYS),
        prune_after_days: args.prune_after_days.unwrap_or(DEFAULT_PRUNE_AFTER_DAYS),
    }
}

/// Run gc against `layout`, print the report, and return the exit code (1 when any sweep
/// reported errors, else 0).
pub fn run(layout: &Layout, args: GcArgs) -> Result<i32> {
    let report = execute(layout, &args, retention::now_ms())?;
    if args.json {
        out::json(&report)?;
    } else {
        print!("{}", render_text(&Style::stdout(), &report));
        if !report.apply {
            out::hint("\nNothing changed. Clean up with `dial gc --apply`");
        }
    }
    Ok(if report.errors().is_empty() { 0 } else { 1 })
}

/// Perform the selected sweeps. Takes the gc lock only when applying; dry-run writes nothing.
pub fn execute(layout: &Layout, args: &GcArgs, now_ms: i64) -> Result<GcReport> {
    let selection = select(args);
    let settings = applied_settings(args);
    let policy = settings.archive_policy();
    let db_path = crate::config::paths::gc_db_file(&layout.user_dir);
    let lock_path = db_path.with_extension("sqlite3.lock");
    let _lock = if args.apply {
        crate::platform::atomic::private_dir(&layout.user_dir)?;
        Some(settings_store::locked(&db_path)?)
    } else {
        None
    };

    let stale = selection
        .stale
        .then(|| sweep_stale(layout, &settings, args.apply, now_ms));
    let blobs = selection
        .blobs
        .then(|| sweep_blobs(layout, args.apply, now_ms));
    let archive = selection
        .archive
        .then(|| sweep_archive(layout, &policy, &settings, args.apply, now_ms));
    let wal = selection.wal.then(|| sweep_wal(layout, args.apply));
    let subagents = selection
        .subagents
        .then(|| sweep_subagents(layout, &settings, args.apply, now_ms));
    let orphaned_projects = selection
        .orphaned_projects
        .then(|| sweep_orphaned_projects(layout, &settings, args.apply, now_ms));

    Ok(GcReport {
        state_dir: layout.state_dir.display().to_string(),
        lock_path: lock_path.display().to_string(),
        apply: args.apply,
        settings,
        stale,
        blobs,
        archive,
        wal,
        subagents,
        orphaned_projects,
    })
}

// ---------------------------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------------------------

/// Select the entries in a newest-first list that are not protected by `keep_newest` and are
/// older than `cutoff_ms`. Input is `(key, modified_ms)` in any order.
pub fn expired_beyond_keep<T: Clone>(
    mut items: Vec<(T, i64)>,
    keep_newest: usize,
    cutoff_ms: i64,
) -> (usize, Vec<T>) {
    items.sort_by_key(|item| std::cmp::Reverse(item.1));
    let kept = keep_newest.min(items.len());
    let expired = items[kept..]
        .iter()
        .filter(|(_, mtime)| *mtime < cutoff_ms)
        .map(|(item, _)| item.clone())
        .collect();
    (kept, expired)
}

fn regular_file_entries(dir: &Path) -> Result<Vec<(PathBuf, fs::Metadata)>> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
        let entry = entry?;
        let meta = fs::symlink_metadata(entry.path())?;
        if meta.is_file() {
            out.push((entry.path(), meta));
        }
    }
    Ok(out)
}

fn remove_file_counted(path: &Path, bytes: u64) -> Result<u64> {
    fs::remove_file(path).with_context(|| format!("removing {}", path.display()))?;
    Ok(bytes)
}

// ---------------------------------------------------------------------------------------------
// Stale: dangling artifact lifecycle records
// ---------------------------------------------------------------------------------------------

/// Dial's only stale category: `artifacts/.lifecycle/<hash>.json` records whose artifact file is
/// gone. Ranked newest first; the newest `stale_retain_newest` are kept, and the rest are pruned
/// once older than `max(stale_retain_days, write grace)`.
fn sweep_stale(
    layout: &Layout,
    settings: &AppliedSettings,
    apply: bool,
    now_ms: i64,
) -> StaleResult {
    let mut result = StaleResult::default();
    let artifacts = layout.state_dir.join(ARTIFACTS_DIR);
    let lifecycle = artifacts.join(LIFECYCLE_DIR);
    if !lifecycle.is_dir() {
        return result;
    }
    let entries = match regular_file_entries(&lifecycle) {
        Ok(e) => e,
        Err(e) => {
            result.errors.push(format!("{e:#}"));
            return result;
        }
    };
    let mut dangling = Vec::new();
    for (path, meta) in entries {
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Some(hash) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if !is_artifact_hash(hash) || artifacts.join(hash).exists() {
            continue;
        }
        result.dangling_records += 1;
        dangling.push(((path, meta.len()), retention::modified_ms(&meta)));
    }
    let age_ms = i64::try_from(
        settings
            .stale_retain_days
            .saturating_mul(retention::DAY_MS as u64),
    )
    .unwrap_or(i64::MAX);
    let cutoff = now_ms.saturating_sub(age_ms.max(retention::WRITE_GRACE_MS));
    let (kept, expired) = expired_beyond_keep(dangling, settings.stale_retain_newest, cutoff);
    result.kept_newest = kept;
    result.would_delete = expired.len();
    result.bytes = expired.iter().map(|(_, len)| *len).sum();
    if apply {
        for (path, len) in expired {
            match remove_file_counted(&path, len) {
                Ok(_) => result.deleted += 1,
                Err(e) => result.errors.push(format!("{e:#}")),
            }
        }
    }
    result
}

// ---------------------------------------------------------------------------------------------
// Blobs: unreferenced content-addressed artifacts
// ---------------------------------------------------------------------------------------------

fn is_artifact_hash(name: &str) -> bool {
    name.len() == 64
        && name
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn artifact_ref_regex() -> Regex {
    Regex::new(r"artifact://([0-9a-fA-F]{64})").expect("static regex")
}

/// Result of a complete reference scan. `missing` lists referenced artifacts whose bodies are
/// absent: there is nothing to keep for them, so they are reported rather than treated as failures.
#[derive(Debug, Default)]
pub struct ReferenceScan {
    pub refs: HashSet<String>,
    pub missing: Vec<String>,
}

/// Collect every artifact hash referenced from state files and top-level user-dir files, then
/// transitively from the bodies of referenced artifacts. Scanning raw bytes is deliberately
/// conservative: a reference anywhere keeps the blob. Any read failure other than a missing
/// referenced body fails the whole scan, because a partial reference set is not safe to sweep.
/// Other sessions keep writing meanwhile, so a scan that lost a file starts over a few times.
pub fn collect_references(layout: &Layout) -> Result<ReferenceScan> {
    let mut attempt = 1;
    loop {
        match scan_references(layout) {
            Err(error) if attempt < SCAN_ATTEMPTS && lost_file(&error) => attempt += 1,
            done => return done,
        }
    }
}

fn lost_file(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<std::io::Error>()
        .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound)
}

/// `None` when `path` vanished from a shell snapshot. Those copies of project files are replaced
/// every turn and never own an artifact, so losing one does not make the scan incomplete.
fn unless_replaced<T>(path: &Path, result: std::io::Result<T>) -> Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(e)
            if e.kind() == std::io::ErrorKind::NotFound
                && path
                    .components()
                    .any(|part| part.as_os_str() == SHELL_SNAPSHOT_DIR) =>
        {
            Ok(None)
        }
        Err(e) => Err(anyhow::Error::new(e).context(format!("reading {}", path.display()))),
    }
}

fn scan_references(layout: &Layout) -> Result<ReferenceScan> {
    let re = artifact_ref_regex();
    let artifacts = layout.state_dir.join(ARTIFACTS_DIR);
    let mut refs: HashSet<String> = HashSet::new();
    let mut stack: Vec<PathBuf> = Vec::new();
    if layout.user_dir.is_dir() {
        for (path, _) in regular_file_entries(&layout.user_dir)? {
            stack.push(path);
        }
    }
    let mut dirs = vec![layout.state_dir.clone()];
    while let Some(dir) = dirs.pop() {
        if !dir.is_dir() {
            continue;
        }
        let Some(entries) = unless_replaced(&dir, fs::read_dir(&dir))? else {
            continue;
        };
        for entry in entries {
            let Some(entry) = unless_replaced(&dir, entry)? else {
                continue;
            };
            let path = entry.path();
            let Some(meta) = unless_replaced(&path, fs::symlink_metadata(&path))? else {
                continue;
            };
            if meta.is_dir() {
                if path != artifacts {
                    dirs.push(path);
                }
            } else if meta.is_file() {
                stack.push(path);
            }
        }
    }
    let scan = |bytes: &[u8], refs: &mut HashSet<String>, pending: &mut Vec<String>| {
        for cap in re.captures_iter(bytes) {
            let hash = String::from_utf8_lossy(&cap[1]).to_ascii_lowercase();
            if refs.insert(hash.clone()) {
                pending.push(hash);
            }
        }
    };
    let mut pending: Vec<String> = Vec::new();
    for path in stack {
        if let Some(bytes) = unless_replaced(&path, fs::read(&path))? {
            scan(&bytes, &mut refs, &mut pending);
        }
    }
    if artifacts.is_dir() && !refs.is_empty() {
        let store = crate::storage::artifact::ArtifactStore::new(&artifacts)?;
        let mut uris = refs
            .iter()
            .map(|hash| format!("artifact://{hash}"))
            .collect();
        store.expand_evidence_references(&mut uris)?;
        for uri in uris {
            let hash = crate::storage::artifact::artifact_id(&uri)
                .map_err(anyhow::Error::msg)
                .context("invalid expanded artifact reference")?;
            if refs.insert(hash.clone()) {
                pending.push(hash);
            }
        }
    }
    // Bodies of referenced artifacts may themselves reference other artifacts.
    let mut missing = Vec::new();
    while let Some(hash) = pending.pop() {
        let body = artifacts.join(&hash);
        match fs::read(&body) {
            Ok(bytes) => scan(&bytes, &mut refs, &mut pending),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => missing.push(hash),
            Err(e) => {
                return Err(anyhow::Error::new(e).context(format!(
                    "reading referenced artifact {hash} ({})",
                    body.display()
                )));
            }
        }
    }
    Ok(ReferenceScan { refs, missing })
}

/// Claim a spool for deletion without blocking. The owning spool holds an exclusive lock on its
/// file and tail ring for its whole lifetime, so a lock that cannot be taken at once means the
/// spool is live. Returns the held claim, or `None` when the spool is live or cannot be opened.
fn claim_spool(path: &Path) -> Option<fs::File> {
    let file = crate::platform::fs::open_nofollow_nonblocking(
        fs::OpenOptions::new().read(true).write(true),
        path,
    )
    .ok()?;
    std::fs::File::try_lock(&file)
        .map_err(std::io::Error::from)
        .ok()?;
    Some(file)
}

fn sweep_blobs(layout: &Layout, apply: bool, now_ms: i64) -> BlobResult {
    let mut result = BlobResult::default();
    let artifacts = layout.state_dir.join(ARTIFACTS_DIR);
    if !artifacts.is_dir() {
        return result;
    }
    let scan = match collect_references(layout) {
        Ok(s) => s,
        Err(e) => {
            // Without a complete reference set nothing is safe to delete.
            result
                .errors
                .push(format!("reference scan incomplete, nothing deleted: {e:#}"));
            return result;
        }
    };
    result.referenced = scan.refs.len();
    result.missing_references = scan.missing.len();
    let refs = scan.refs;
    let entries = match regular_file_entries(&artifacts) {
        Ok(e) => e,
        Err(e) => {
            result.errors.push(format!("{e:#}"));
            return result;
        }
    };
    let cutoff = now_ms - retention::WRITE_GRACE_MS;
    // Each doomed spool carries its claim until its file is removed.
    let mut doomed: Vec<(PathBuf, u64, Option<fs::File>)> = Vec::new();
    for (path, meta) in entries {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let is_blob = is_artifact_hash(name);
        let is_spool = name.starts_with(SPOOL_PREFIX);
        if !is_blob && !is_spool {
            continue;
        }
        if is_blob && refs.contains(name) {
            continue;
        }
        // A live spool is not a candidate at all, however old its head looks.
        let claim = if is_spool {
            match claim_spool(&path) {
                Some(claim) => Some(claim),
                None => continue,
            }
        } else {
            None
        };
        result.candidates += 1;
        if retention::modified_ms(&meta) < cutoff {
            result.would_delete += 1;
            result.bytes += meta.len();
            doomed.push((path, meta.len(), claim));
        }
    }
    if apply {
        for (path, len, _claim) in doomed {
            match remove_file_counted(&path, len) {
                Ok(_) => {
                    result.deleted += 1;
                    if let Some(name) = path.file_name().and_then(|n| n.to_str())
                        && is_artifact_hash(name)
                    {
                        let record = artifacts.join(LIFECYCLE_DIR).join(format!("{name}.json"));
                        match fs::remove_file(&record) {
                            Ok(()) => {}
                            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                            Err(e) => result.errors.push(format!("{}: {e}", record.display())),
                        }
                    }
                }
                Err(e) => result.errors.push(format!("{e:#}")),
            }
        }
    }
    result
}

// ---------------------------------------------------------------------------------------------
// Archive: cold sessions into sessions/archive/
// ---------------------------------------------------------------------------------------------

/// Top-level `<ts>_<id>.jsonl` session files in `sessions_dir`, with cwd read from the header.
pub fn session_candidates(sessions_dir: &Path) -> Result<Vec<Candidate>> {
    if !sessions_dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for (path, meta) in regular_file_entries(sessions_dir)? {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let Some(stem) = name.strip_suffix(".jsonl") else {
            continue;
        };
        let Some((_, session_id)) = stem.split_once('_') else {
            continue;
        };
        if session_id.is_empty() {
            continue;
        }
        out.push(Candidate {
            cwd: header_cwd(&path),
            session_id: session_id.to_string(),
            modified_ms: retention::modified_ms(&meta),
            path,
        });
    }
    Ok(out)
}

/// The `cwd` field of a session's header line, or empty when unreadable.
fn header_cwd(path: &Path) -> String {
    let Ok(file) = fs::File::open(path) else {
        return String::new();
    };
    let mut line = Vec::new();
    if BufReader::new(file.take(HEADER_LIMIT))
        .read_until(b'\n', &mut line)
        .is_err()
    {
        return String::new();
    }
    serde_json::from_slice::<Value>(&line)
        .ok()
        .and_then(|v| v.get("cwd").and_then(Value::as_str).map(str::to_string))
        .unwrap_or_default()
}

/// Classify the project journals without claiming, moving or recording any of them.
fn archive_plan(
    sessions_dir: &Path,
    policy: &RetentionPolicy,
    now_ms: i64,
) -> Result<(ArchiveResult, Vec<Candidate>)> {
    let mut result = ArchiveResult::default();
    let candidates = session_candidates(sessions_dir)?;
    result.scanned = candidates.len();
    let mut to_archive = Vec::new();
    for (candidate, verdict) in retention::classify(candidates, policy, now_ms) {
        match verdict {
            Verdict::Recent => result.skipped_recent += 1,
            Verdict::KeptNewestGlobal => result.kept_newest_global += 1,
            Verdict::KeptNewestPerCwd => result.kept_newest_per_cwd += 1,
            Verdict::Young => result.not_cold += 1,
            Verdict::Archive => {
                result.would_archive += 1;
                to_archive.push(candidate);
            }
        }
    }
    Ok((result, to_archive))
}

fn sweep_archive(
    layout: &Layout,
    policy: &RetentionPolicy,
    settings: &AppliedSettings,
    apply: bool,
    now_ms: i64,
) -> ArchiveResult {
    let sessions_dir = layout.sessions_dir();
    let (mut result, to_archive) = match archive_plan(&sessions_dir, policy, now_ms) {
        Ok(plan) => plan,
        Err(e) => {
            return ArchiveResult {
                errors: vec![format!("{e:#}")],
                ..Default::default()
            };
        }
    };
    if !apply || to_archive.is_empty() {
        return result;
    }
    let archive_dir = sessions_dir.join(ARCHIVE_DIR);
    let store = match open_archive_store(layout, settings) {
        Ok(s) => s,
        Err(e) => {
            result.errors.push(format!("{e:#}"));
            return result;
        }
    };
    let (store, run_id) = store;
    for candidate in to_archive {
        let Some(name) = candidate.path.file_name() else {
            continue;
        };
        // Retention never relocates an active actor's claimed inode.
        let claim = match crate::platform::fs::open_nofollow_nonblocking(
            std::fs::OpenOptions::new().read(true).write(true),
            &candidate.path,
        ) {
            Ok(file) => file,
            Err(error) => {
                result.errors.push(format!(
                    "claiming {} for archive: {error}",
                    candidate.path.display()
                ));
                continue;
            }
        };
        if std::fs::File::try_lock(&claim)
            .map_err(std::io::Error::from)
            .is_err()
        {
            result.errors.push(format!(
                "session is still owned by an active writer; archive skipped: {}",
                candidate.path.display()
            ));
            continue;
        }
        let dest = archive_dir.join(name);
        if dest.exists() {
            result
                .errors
                .push(format!("archive destination exists: {}", dest.display()));
            continue;
        }
        if let Err(error) = crate::storage::session::ensure_side_thread_free(&dest) {
            result.errors.push(format!("{error:#}"));
            continue;
        }
        if let Err(e) = fs::rename(&candidate.path, &dest) {
            result.errors.push(format!(
                "moving {} to {}: {e}",
                candidate.path.display(),
                dest.display()
            ));
            continue;
        }
        if let Err(error) = crate::runtime::stream_journal::relocate(&candidate.path, &dest) {
            // The stream journal did not move, so only the main file needs to come back.
            let note = match fs::rename(&dest, &candidate.path) {
                Ok(()) => String::new(),
                Err(re) => format!(
                    "; rollback failed: the session stays archived while its stream journal stays live: {re}"
                ),
            };
            result.errors.push(format!(
                "moving stream journal for {}: {error}{note}",
                candidate.path.display()
            ));
            continue;
        }
        if let Err(error) = crate::storage::session::relocate_side_thread(&candidate.path, &dest) {
            // Streams and the main file go back so the session is whole at its original path.
            let note = match restore_archived(&dest, &candidate.path) {
                Ok(()) => "; rolled back".to_string(),
                Err(re) => format!("; rollback failed: {re}"),
            };
            result.errors.push(format!(
                "moving side thread for {}: {error}{note}",
                candidate.path.display()
            ));
            continue;
        }
        let record = ArchiveRecord {
            session_id: candidate.session_id.clone(),
            original_path: candidate.path.display().to_string(),
            archived_path: dest.display().to_string(),
            archived_at_ms: now_ms,
            cwd: candidate.cwd.clone(),
            reason: format!(
                "cold: untouched for more than {} days, outside newest {} global / {} per cwd",
                settings.cold_archive_after_days,
                settings.retain_newest_global,
                settings.retain_newest_per_cwd
            ),
        };
        if let Err(e) = store.record_archive(run_id, &record) {
            // Without the record the move cannot be reversed by name, so put the pair back.
            let note = match restore_archived(&dest, &candidate.path) {
                Ok(()) => "rolled back".to_string(),
                Err(re) => format!("rollback failed: {re}"),
            };
            result.errors.push(format!(
                "recording archive of {} failed ({e:#}); {note}",
                candidate.path.display()
            ));
            continue;
        }
        result.archived += 1;
    }
    result
}

/// Moves an archived session, its stream journal and its side-thread file back. The main file returns
/// first, then the companions, so a failed main rename leaves everything together in the archive.
fn restore_archived(dest: &Path, original: &Path) -> Result<(), String> {
    fs::rename(dest, original).map_err(|e| format!("restoring {}: {e}", original.display()))?;
    crate::runtime::stream_journal::relocate(dest, original).map_err(|e| {
        format!(
            "restoring stream journal of {}: {e}; the session file is back",
            original.display()
        )
    })?;
    crate::storage::session::relocate_side_thread(dest, original).map_err(|e| {
        format!(
            "restoring side thread of {}: {e}; the session and its stream journal are back",
            original.display()
        )
    })
}

/// Open the gc store, make sure the archive directory exists, and begin a run.
fn open_archive_store(layout: &Layout, settings: &AppliedSettings) -> Result<(Store, i64)> {
    let archive_dir = layout.sessions_dir().join(ARCHIVE_DIR);
    crate::platform::atomic::private_dir(&layout.sessions_dir())?;
    crate::platform::atomic::private_dir(&archive_dir)?;
    let store = Store::open(&layout.user_dir)?;
    let run_id = store.begin_run(settings)?;
    Ok((store, run_id))
}

// ---------------------------------------------------------------------------------------------
// WAL: checkpoint SQLite write-ahead logs
// ---------------------------------------------------------------------------------------------

/// Databases gc checkpoints: the user-level stats db and each learn trajectory store
/// (`state_dir/models/<id>/state.sqlite3`) that exists.
pub fn wal_databases(layout: &Layout) -> Vec<PathBuf> {
    let mut out = vec![crate::config::paths::stats_db_file(&layout.user_dir)];
    if let Ok(entries) = fs::read_dir(layout.state_dir.join("models")) {
        for entry in entries.flatten() {
            let db = entry.path().join("state.sqlite3");
            if db.is_file() {
                out.push(db);
            }
        }
    }
    out.retain(|p| p.is_file());
    out
}

fn wal_path(db: &Path) -> PathBuf {
    let mut name = db.as_os_str().to_owned();
    name.push("-wal");
    PathBuf::from(name)
}

fn wal_size(db: &Path) -> u64 {
    fs::metadata(wal_path(db)).map(|m| m.len()).unwrap_or(0)
}

fn sweep_wal(layout: &Layout, apply: bool) -> WalResult {
    let mut result = WalResult::default();
    for db in wal_databases(layout) {
        let wal_bytes = wal_size(&db);
        let mut entry = WalDatabase {
            db_path: db.display().to_string(),
            wal_bytes,
            would_checkpoint: wal_bytes > 0,
            ..Default::default()
        };
        result.wal_bytes += wal_bytes;
        if wal_bytes > 0 {
            result.would_checkpoint = true;
        }
        if apply {
            match checkpoint(&db) {
                Ok((busy, log, frames)) => {
                    entry.busy = busy;
                    entry.log = log;
                    entry.checkpointed_frames = frames;
                    let remaining = wal_size(&db);
                    entry.checkpointed = busy == 0 && remaining == 0;
                    if busy > 0 {
                        result.errors.push(format!(
                            "{}: WAL checkpoint busy (another connection is active)",
                            db.display()
                        ));
                    } else if remaining > 0 {
                        result.errors.push(format!(
                            "{}: WAL still {remaining} bytes after TRUNCATE checkpoint",
                            db.display()
                        ));
                    }
                }
                Err(e) => result.errors.push(format!("{e:#}")),
            }
            result.checkpointed |= entry.checkpointed;
        }
        result.databases.push(entry);
    }
    result
}

/// `PRAGMA wal_checkpoint(TRUNCATE)`, returning (busy, log, checkpointed frames).
fn checkpoint(db: &Path) -> Result<(i64, i64, i64)> {
    let conn = Connection::open(db).with_context(|| format!("opening {}", db.display()))?;
    conn.busy_timeout(BUSY_TIMEOUT)?;
    let row = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, i64>(2)?,
        ))
    })?;
    Ok(row)
}

// ---------------------------------------------------------------------------------------------
// Subagents and orphaned projects: whole idle directories
// ---------------------------------------------------------------------------------------------

/// Total file bytes and the newest file modification under `dir`, without following symlinks.
/// Directory mtimes are ignored (adding or removing an entry is not activity); a tree with no
/// files reports the directory's own mtime.
fn tree_usage(dir: &Path) -> Result<(u64, i64)> {
    let mut bytes = 0;
    let mut newest = None;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        for entry in
            fs::read_dir(&current).with_context(|| format!("reading {}", current.display()))?
        {
            let path = entry?.path();
            let meta = fs::symlink_metadata(&path)
                .with_context(|| format!("checking {}", path.display()))?;
            if meta.is_dir() {
                stack.push(path);
            } else {
                bytes += meta.len();
                newest = newest.max(Some(retention::modified_ms(&meta)));
            }
        }
    }
    let newest = match newest {
        Some(newest) => newest,
        None => retention::modified_ms(&fs::symlink_metadata(dir)?),
    };
    Ok((bytes, newest))
}

fn prune_cutoff(settings: &AppliedSettings, now_ms: i64) -> i64 {
    let age_ms = i64::try_from(
        settings
            .prune_after_days
            .saturating_mul(retention::DAY_MS as u64),
    )
    .unwrap_or(i64::MAX);
    now_ms.saturating_sub(age_ms.max(retention::WRITE_GRACE_MS))
}

/// Real subdirectories of `dir` (symlinks are skipped, never followed).
fn subdirectories(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
        let path = entry?.path();
        if fs::symlink_metadata(&path)?.is_dir() {
            out.push(path);
        }
    }
    out.sort();
    Ok(out)
}

/// Deletes (or, in dry-run, counts) each directory in `dirs` whose files are all older than the
/// prune cutoff. `keep` marks directories that must stay whatever their age.
fn prune_idle_dirs(
    dirs: Vec<PathBuf>,
    keep: impl Fn(&Path) -> bool,
    settings: &AppliedSettings,
    apply: bool,
    now_ms: i64,
) -> PruneResult {
    let mut result = PruneResult::default();
    let cutoff = prune_cutoff(settings, now_ms);
    for dir in dirs {
        result.scanned += 1;
        if keep(&dir) {
            result.kept += 1;
            continue;
        }
        let (bytes, newest) = match tree_usage(&dir) {
            Ok(usage) => usage,
            Err(e) => {
                result.errors.push(format!("{e:#}"));
                continue;
            }
        };
        if newest >= cutoff {
            result.kept += 1;
            continue;
        }
        result.would_delete += 1;
        result.bytes += bytes;
        if apply {
            match fs::remove_dir_all(&dir) {
                Ok(()) => result.deleted += 1,
                Err(e) => result
                    .errors
                    .push(format!("removing {}: {e}", dir.display())),
            }
        }
    }
    result
}

/// `subagents/<parent session>/` worker transcript directories with no file written for
/// `prune_after_days`.
fn sweep_subagents(
    layout: &Layout,
    settings: &AppliedSettings,
    apply: bool,
    now_ms: i64,
) -> PruneResult {
    let root = layout.state_dir.join(SUBAGENTS_DIR);
    if !root.is_dir() {
        return PruneResult::default();
    }
    match subdirectories(&root) {
        Ok(dirs) => prune_idle_dirs(dirs, |_| false, settings, apply, now_ms),
        Err(e) => PruneResult {
            errors: vec![format!("{e:#}")],
            ..Default::default()
        },
    }
}

/// The project directory a state directory belongs to, read from its first session header
/// (live sessions first, then archived ones). `None` when no session records it.
fn recorded_project_dir(state_dir: &Path) -> Option<PathBuf> {
    let sessions = state_dir.join("sessions");
    [sessions.clone(), sessions.join(ARCHIVE_DIR)]
        .iter()
        .filter_map(|dir| session_candidates(dir).ok())
        .flat_map(|mut candidates| {
            candidates.sort_by(|a, b| a.path.cmp(&b.path));
            candidates
        })
        .find(|candidate| !candidate.cwd.is_empty())
        .map(|candidate| PathBuf::from(candidate.cwd))
}

/// Other projects' state directories under `projects/` whose recorded project directory no
/// longer exists and that have been idle for `prune_after_days`. The current project, and
/// projects whose directory exists or cannot be determined, are always kept.
fn sweep_orphaned_projects(
    layout: &Layout,
    settings: &AppliedSettings,
    apply: bool,
    now_ms: i64,
) -> PruneResult {
    let root = crate::config::paths::projects_dir(&layout.user_dir);
    if !root.is_dir() {
        return PruneResult::default();
    }
    let keep = |dir: &Path| {
        dir == layout.state_dir
            || recorded_project_dir(dir).is_none_or(|project| fs::symlink_metadata(project).is_ok())
    };
    match subdirectories(&root) {
        Ok(dirs) => prune_idle_dirs(dirs, keep, settings, apply, now_ms),
        Err(e) => PruneResult {
            errors: vec![format!("{e:#}")],
            ..Default::default()
        },
    }
}

// ---------------------------------------------------------------------------------------------
// Text rendering
// ---------------------------------------------------------------------------------------------

fn render_text(style: &Style, report: &GcReport) -> String {
    let (verb, archive_verb) = if report.apply {
        ("deleted", "archived")
    } else {
        ("would delete", "would archive")
    };
    let pick = |done: usize, planned: usize| if report.apply { done } else { planned };
    let mut rows: Vec<[String; 3]> = Vec::new();
    if let Some(s) = &report.stale {
        rows.push([
            "Old output records".to_owned(),
            format!("{verb} {}", pick(s.deleted, s.would_delete)),
            human_bytes(s.bytes),
        ]);
    }
    if let Some(b) = &report.blobs {
        rows.push([
            "Unused saved output".to_owned(),
            format!("{verb} {}", pick(b.deleted, b.would_delete)),
            human_bytes(b.bytes),
        ]);
    }
    if let Some(a) = &report.archive {
        rows.push([
            "Old sessions".to_owned(),
            format!(
                "{archive_verb} {} of {}",
                pick(a.archived, a.would_archive),
                a.scanned
            ),
            "-".to_owned(),
        ]);
    }
    if let Some(w) = &report.wal {
        rows.push([
            "Database logs".to_owned(),
            format!(
                "{} {}",
                if report.apply {
                    "compacted"
                } else {
                    "would compact"
                },
                w.databases.len()
            ),
            human_bytes(w.wal_bytes),
        ]);
    }
    for (label, prune) in [
        ("Subagent transcripts", &report.subagents),
        ("Data of deleted projects", &report.orphaned_projects),
    ] {
        if let Some(p) = prune {
            rows.push([
                label.to_owned(),
                format!(
                    "{verb} {} of {}",
                    pick(p.deleted, p.would_delete),
                    p.scanned
                ),
                human_bytes(p.bytes),
            ]);
        }
    }
    const COLUMNS: [Column; 3] = [
        Column::new("WHAT"),
        Column::new("RESULT"),
        Column::new("SIZE").right(),
    ];
    let mut text = out::table(style, &COLUMNS, &rows);
    for error in report.errors() {
        text.push_str(&format!("error: {error}\n"));
    }
    text
}

#[cfg(test)]
mod tests;
