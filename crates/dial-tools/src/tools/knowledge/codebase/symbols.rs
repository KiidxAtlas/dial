//! Persistent symbol and name-use index, kept current without model calls.
//!
//! Every row is derived from project sources, so the database is separate from saved findings and
//! can be rebuilt at any time. Uses are matched by name within a language family; they are not
//! resolved references, and every rendered result says so.
mod parse;
mod query;
mod unused;

use crate::{
    config::paths::Layout,
    storage::memory::screen,
    tools::{
        Workspace,
        code::navigation,
        fs::{
            search::conventional_test,
            walk::{Walk, open_search_file},
        },
    },
};
use anyhow::{Result, ensure};
use parking_lot::Mutex;
use parse::{Kind, Parsed, Symbol};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

/// Bump whenever parsing or the tables change; older databases are rebuilt from source.
const VERSION: i64 = 2;
/// Matches the per-file limit of text search, so what search can find the index can hold.
const MAX_SOURCE: u64 = 1024 * 1024;
/// Files parsed and committed together. Small enough that queries never wait long for the lock.
const BATCH: usize = 64;
const SCAN_WORKERS: usize = 4;
/// Use lines kept per name and file; a reader needs the first few, not every one.
const MAX_USE_LINES: usize = 32;

const SCHEMA: &str = "
DROP TABLE IF EXISTS files; DROP TABLE IF EXISTS symbols; DROP TABLE IF EXISTS names;
DROP TABLE IF EXISTS uses; DROP TABLE IF EXISTS symbols_fts; DROP TABLE IF EXISTS meta;
CREATE TABLE files(id INTEGER PRIMARY KEY, path TEXT NOT NULL UNIQUE, identity TEXT NOT NULL, digest TEXT NOT NULL, family TEXT NOT NULL, test INTEGER NOT NULL);
CREATE TABLE symbols(id INTEGER PRIMARY KEY, file INTEGER NOT NULL, name TEXT NOT NULL, owner TEXT, kind TEXT NOT NULL, start INTEGER NOT NULL, end INTEGER NOT NULL, header TEXT NOT NULL, doc TEXT NOT NULL, fingerprint INTEGER NOT NULL, implicit INTEGER NOT NULL);
CREATE INDEX symbols_file ON symbols(file);
CREATE INDEX symbols_name ON symbols(name);
CREATE TABLE names(id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE);
CREATE TABLE uses(name INTEGER NOT NULL, file INTEGER NOT NULL, lines TEXT NOT NULL, PRIMARY KEY(name, file)) WITHOUT ROWID;
CREATE INDEX uses_file ON uses(file);
CREATE VIRTUAL TABLE symbols_fts USING fts5(name, words, tokenize='unicode61');
CREATE TABLE meta(key TEXT PRIMARY KEY, value TEXT NOT NULL);
";

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Synced {
    pub indexed: usize,
    pub reused: usize,
    pub removed: usize,
    pub complete: bool,
}

pub struct Index {
    root: PathBuf,
    conn: Mutex<Connection>,
    /// Edited files whose impact has not reached the model yet, with their symbols before the
    /// first such edit (`None` until read from the index). Never locked together with `conn`.
    pending: Mutex<BTreeMap<String, Option<Parsed>>>,
}

impl std::fmt::Debug for Index {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Index")
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

struct Scanned {
    path: String,
    identity: String,
    digest: String,
    family: &'static str,
    parsed: Parsed,
}

fn identity(path: &Path) -> Option<String> {
    let meta = fs::symlink_metadata(path).ok()?;
    (meta.is_file() && meta.len() <= MAX_SOURCE).then(|| navigation::file_identity(&meta))
}

fn indexable(path: &str) -> bool {
    parse::family(Path::new(path)).is_some() && screen(path).is_ok()
}

fn scan(root: &Path, path: &str) -> Option<Scanned> {
    let absolute = root.join(path);
    let family = parse::family(&absolute)?;
    // Taken before reading: a write during the read leaves a mismatch that forces a rescan.
    let identity = identity(&absolute)?;
    let mut text = String::new();
    open_search_file(&absolute)
        .ok()?
        .take(MAX_SOURCE + 1)
        .read_to_string(&mut text)
        .ok()?;
    if text.len() as u64 > MAX_SOURCE || text.contains('\0') {
        return None;
    }
    let mut parsed = parse::parse(&absolute, &text)?;
    for symbol in &mut parsed.symbols {
        if screen(&symbol.header).is_err() {
            symbol.header = "[withheld: matches secret screening]".into();
        }
        if screen(&symbol.doc).is_err() {
            symbol.doc.clear();
        }
    }
    Some(Scanned {
        path: path.to_owned(),
        identity,
        digest: dial_core::sha256_hex(text.as_bytes()),
        family,
        parsed,
    })
}

fn remove(tx: &Transaction, path: &str) -> Result<bool> {
    let Some(id) = tx
        .prepare_cached("SELECT id FROM files WHERE path=?1")?
        .query_row([path], |r| r.get::<_, i64>(0))
        .optional()?
    else {
        return Ok(false);
    };
    for sql in [
        "DELETE FROM symbols_fts WHERE rowid IN (SELECT id FROM symbols WHERE file=?1)",
        "DELETE FROM symbols WHERE file=?1",
        "DELETE FROM uses WHERE file=?1",
        "DELETE FROM files WHERE id=?1",
    ] {
        tx.prepare_cached(sql)?.execute([id])?;
    }
    Ok(true)
}

/// Store one scan. Returns false when only the file's metadata had changed.
fn store(tx: &Transaction, scanned: &Scanned) -> Result<bool> {
    let same = tx
        .prepare_cached("UPDATE files SET identity=?2 WHERE path=?1 AND digest=?3")?
        .execute([&scanned.path, &scanned.identity, &scanned.digest])?;
    if same == 1 {
        return Ok(false);
    }
    remove(tx, &scanned.path)?;
    tx.prepare_cached(
        "INSERT INTO files(path,identity,digest,family,test) VALUES(?1,?2,?3,?4,?5)",
    )?
    .execute(params![
        scanned.path,
        scanned.identity,
        scanned.digest,
        scanned.family,
        conventional_test(Path::new(&scanned.path))
    ])?;
    let file = tx.last_insert_rowid();
    let mut symbols = tx.prepare_cached(
        "INSERT INTO symbols(file,name,owner,kind,start,end,header,doc,fingerprint,implicit) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
    )?;
    let mut search =
        tx.prepare_cached("INSERT INTO symbols_fts(rowid,name,words) VALUES(?1,?2,?3)")?;
    for symbol in &scanned.parsed.symbols {
        symbols.execute(params![
            file,
            symbol.name,
            symbol.owner,
            symbol.kind.label(),
            symbol.start as i64,
            symbol.end as i64,
            symbol.header,
            symbol.doc,
            symbol.fingerprint.cast_signed(),
            symbol.implicit
        ])?;
        let (name, words) = parse::search_text(symbol, &scanned.path);
        search.execute(params![tx.last_insert_rowid(), name, words])?;
    }
    let mut add_name = tx.prepare_cached("INSERT OR IGNORE INTO names(name) VALUES(?1)")?;
    let mut add_use = tx.prepare_cached(
        "INSERT INTO uses(name,file,lines) SELECT id,?2,?3 FROM names WHERE name=?1",
    )?;
    for (name, lines) in &scanned.parsed.uses {
        let mut lines = lines.clone();
        lines.dedup();
        let lines: Vec<String> = lines
            .iter()
            .take(MAX_USE_LINES)
            .map(ToString::to_string)
            .collect();
        add_name.execute([name])?;
        add_use.execute(params![name, file, lines.join(",")])?;
    }
    Ok(true)
}

impl Index {
    pub(super) fn open(layout: &Layout) -> Result<Self> {
        let mut conn = crate::storage::sqlite::open_private_writable(
            layout,
            "symbols.sqlite3",
            Duration::from_secs(2),
            VERSION as usize,
        )?;
        let version = |conn: &Connection| -> rusqlite::Result<i64> {
            conn.pragma_query_value(None, "user_version", |r| r.get(0))
        };
        if version(&conn)? < VERSION {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            // Another session may have built the tables while this one waited.
            if version(&tx)? < VERSION {
                tx.execute_batch(SCHEMA)?;
                tx.pragma_update(None, "user_version", VERSION)?;
            }
            tx.commit()?;
        }
        Ok(Self {
            root: layout.project_root.clone(),
            conn: Mutex::new(conn),
            pending: Mutex::default(),
        })
    }

    pub(in crate::tools) fn root(&self) -> &Path {
        &self.root
    }

    /// Bring every admitted source file up to date. Unchanged files cost one metadata lookup.
    pub fn refresh(&self, ws: &Workspace, cancel: &AtomicBool) -> Result<Synced> {
        ensure!(
            ws.root() == self.root,
            "symbol index belongs to another workspace"
        );
        let stopped = || cancel.load(Ordering::Acquire);
        let mut known: HashMap<String, String> = self
            .conn
            .lock()
            .prepare("SELECT path,identity FROM files")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let mut stats = Synced::default();
        let mut changed = Vec::new();
        let mut walk = Walk::new(ws);
        walk.run(ws.root(), &mut |absolute| {
            if let Ok(relative) = absolute.strip_prefix(ws.root())
                && let path = relative.to_string_lossy().into_owned()
                && indexable(&path)
                && let Some(current) = identity(absolute)
            {
                if known.remove(&path) == Some(current) {
                    stats.reused += 1;
                } else {
                    changed.push(path);
                }
            }
            !stopped()
        });
        ensure!(!stopped(), "symbol indexing cancelled");
        // Whatever the walk did not visit is gone, ignored now, or beyond a walk limit.
        let missing: Vec<String> = known
            .into_keys()
            .filter(|path| !walk.truncated || identity(&self.root.join(path)).is_none())
            .collect();
        for batch in missing.chunks(BATCH) {
            stats.removed += self.apply(batch, Vec::new())?.1;
        }
        for batch in changed.chunks(BATCH) {
            ensure!(!stopped(), "symbol indexing cancelled");
            let scanned: Vec<Scanned> = thread::scope(|scope| {
                let workers: Vec<_> = batch
                    .chunks(BATCH.div_ceil(SCAN_WORKERS))
                    .map(|paths| {
                        scope.spawn(move || {
                            paths
                                .iter()
                                .filter_map(|path| scan(&self.root, path))
                                .collect::<Vec<_>>()
                        })
                    })
                    .collect();
                workers
                    .into_iter()
                    .flat_map(|worker| worker.join().unwrap_or_default())
                    .collect()
            });
            let (indexed, removed) = self.apply(batch, scanned)?;
            stats.indexed += indexed;
            stats.removed += removed;
        }
        stats.complete = !walk.truncated;
        self.conn.lock().execute(
            "INSERT INTO meta(key,value) VALUES('complete',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [stats.complete.to_string()],
        )?;
        Ok(stats)
    }

    /// Replace the rows of `paths` with `scanned`; a path without a scan is removed.
    fn apply(&self, paths: &[String], scanned: Vec<Scanned>) -> Result<(usize, usize)> {
        for path in paths {
            self.keep_baseline(path)?;
        }
        let mut conn = self.conn.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (mut indexed, mut removed) = (0, 0);
        for path in paths {
            if !scanned.iter().any(|scan| scan.path == *path) {
                removed += usize::from(remove(&tx, path)?);
            }
        }
        for scan in &scanned {
            indexed += usize::from(store(&tx, scan)?);
        }
        tx.commit()?;
        Ok((indexed, removed))
    }

    /// An edited file's symbols must be saved for comparison before its rows are replaced.
    fn keep_baseline(&self, path: &str) -> Result<()> {
        if !matches!(self.pending.lock().get(path), Some(None)) {
            return Ok(());
        }
        let before = self.stored(path)?;
        if let Some(slot @ None) = self.pending.lock().get_mut(path) {
            *slot = Some(before);
        }
        Ok(())
    }

    fn stored(&self, path: &str) -> Result<Parsed> {
        let conn = self.conn.lock();
        let symbols = query::load(
            &conn,
            "JOIN files f ON f.id=s.file WHERE f.path=?1 ORDER BY s.start",
            [path],
        )?;
        Ok(Parsed {
            symbols: symbols.into_iter().map(|found| found.symbol).collect(),
            ..Parsed::default()
        })
    }

    /// Re-read files now, for example after an edit. Ignored and excluded files stay out.
    fn update(&self, paths: &[String]) -> Result<()> {
        let ws = Workspace::new(&self.root)?;
        let scanned = paths
            .iter()
            .filter(|path| indexable(path))
            .filter(|path| {
                let absolute = self.root.join(path);
                let mut visible = false;
                Walk::new(&ws).run_with_prefix(&self.root, &absolute, &mut |found| {
                    visible = found == absolute;
                    !visible
                });
                visible
            })
            .filter_map(|path| scan(&self.root, path))
            .collect();
        self.apply(paths, scanned)?;
        Ok(())
    }

    /// Record edited files. Does no IO; the comparison runs later in the hint worker.
    pub(super) fn edited(&self, paths: &[String]) {
        let mut pending = self.pending.lock();
        for path in paths {
            pending.entry(path.clone()).or_default();
        }
    }

    /// The model has seen the impact of these files; later edits compare against the present.
    pub(super) fn delivered(&self, paths: &[String]) {
        let mut pending = self.pending.lock();
        for path in paths {
            pending.remove(path);
        }
    }
}

/// Background upkeep owned by the codebase cache: at most one refresh at a time, stopped and
/// joined when the cache goes away.
#[derive(Default)]
pub(super) struct Upkeep {
    stop: Arc<AtomicBool>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl Upkeep {
    /// Failures leave the previous rows in place, and the next call tries again.
    pub fn start(&self, index: &Arc<Index>, ws: Workspace) {
        let mut thread = self.thread.lock();
        if thread.as_ref().is_some_and(|thread| !thread.is_finished()) {
            return;
        }
        let (index, stop) = (index.clone(), self.stop.clone());
        *thread = thread::Builder::new()
            .name("dial-symbol-index".into())
            .spawn(move || {
                let _ = index.refresh(&ws, &stop);
            })
            .ok();
    }
}

impl Drop for Upkeep {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.lock().take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests;
