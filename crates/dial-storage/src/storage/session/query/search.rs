//! Full-text search across sessions: the derived FTS5 index, its incremental sync and query parsing.

use super::*;
use sha2::{Digest, Sha256};

/// Tool outputs larger than this are not searchable (their names and the model's replies are).
const MAX_INDEXED_TOOL_BODY: usize = 2048;
const MAX_INDEXED_TEXT: usize = 16 * 1024;
/// Largest result window, including one lookahead hit for callers displaying up to 1000 hits.
const MAX_SEARCH_HITS: usize = 1001;
#[derive(Debug, Clone)]
pub struct SearchHit {
    pub session_id: String,
    /// Immutable journal entry identity. Empty for legacy records without an id.
    pub entry_id: String,
    /// Bounded full matching message for read-only inspection, never a rewind target.
    pub preview: String,
    pub role: String,
    pub snippet: String,
    pub when: String,
}

fn query_terms(query: &str) -> Vec<String> {
    query
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .take(12)
        .map(|t| t.chars().take(64).collect())
        .collect()
}

fn open_index(layout: &Layout) -> Result<Connection> {
    crate::platform::atomic::private_dir(&layout.state_dir)?;
    let db = layout.state_dir.join("sessions.sqlite3");
    let _file =
        platform_fs::open_owner_only(OpenOptions::new().create(true).read(true).write(true), &db)?;
    ensure!(
        platform_fs::owned_by_current_user(&_file)? && platform_fs::link_count(&_file)? == 1,
        "session search index requires an owner-owned file without hard links"
    );
    platform_fs::set_owner_only_file(&_file)?;
    let conn = Connection::open(&db).with_context(|| format!("opening {}", db.display()))?;
    conn.busy_timeout(Duration::from_secs(10))?;
    let migrations = [
        "CREATE TABLE IF NOT EXISTS indexed(session_id TEXT PRIMARY KEY, bytes INTEGER NOT NULL);
         CREATE VIRTUAL TABLE IF NOT EXISTS msgs USING fts5(text, session_id UNINDEXED, role UNINDEXED, ts UNINDEXED, tokenize='porter unicode61');
         ALTER TABLE indexed ADD COLUMN identity TEXT NOT NULL DEFAULT '';",
        "ALTER TABLE indexed ADD COLUMN prefix_digest TEXT NOT NULL DEFAULT '';",
        "DROP TABLE msgs;
         DELETE FROM indexed;
         CREATE VIRTUAL TABLE msgs USING fts5(text, session_id UNINDEXED, role UNINDEXED, ts UNINDEXED, entry_id UNINDEXED, tokenize='porter unicode61');",
    ];
    crate::storage::sqlite::check_version(&conn, migrations.len())?;
    conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;")?;
    crate::storage::sqlite::migrate(&conn, &migrations)
        .context("creating the session search index (SQLite without FTS5?)")?;
    Ok(conn)
}

/// What of a message is searchable: user/assistant text plus the names of tools the assistant called,
/// and short tool results.
fn index_text(message: &Value) -> Option<(&str, String)> {
    if is_companion_notice(message) {
        return None;
    }
    let role = role_of(message);
    let mut text = content_text(message);
    match role {
        "user" => {}
        "assistant" => {
            for call in message
                .get("tool_calls")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                if let Some(name) = call.pointer("/function/name").and_then(Value::as_str) {
                    text.push_str(&format!("\n[tool: {name}]"));
                }
            }
        }
        "tool" if text.len() <= MAX_INDEXED_TOOL_BODY => {}
        _ => return None,
    }
    let text = text.trim();
    (!text.is_empty()).then(|| (role, text.chars().take(MAX_INDEXED_TEXT).collect()))
}

/// Verifies that an already-indexed session file still has a supported schema header and an
/// unchanged full-file SHA-256 digest without acquiring a SQLite write transaction.
fn is_indexed_unchanged(
    path: &Path,
    expected_bytes: u64,
    expected_identity: &str,
    expected_digest: &str,
) -> Result<bool> {
    let mut file = platform_fs::open_nofollow_nonblocking(OpenOptions::new().read(true), path)?;
    let len = file.metadata()?.len();
    if len != expected_bytes {
        return Ok(false);
    }
    let identity = platform_fs::identity(&file)?;
    if format!("{}:{}", identity.device, identity.inode) != expected_identity {
        return Ok(false);
    }
    let header = journal::first_schema_header(BufReader::new((&mut file).take(len)))?;
    if header
        .as_ref()
        .map(migrate::header_version)
        .transpose()
        .is_err()
    {
        return Ok(false);
    }
    file.rewind()?;
    let mut prefix = (&mut file).take(len);
    let mut hash = Sha256::new();
    let mut buffer = [0; 64 * 1024];
    let mut read = 0u64;
    loop {
        let n = prefix.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
        read += n as u64;
    }
    Ok(read == len && dial_core::hex(&hash.finalize()) == expected_digest)
}

fn sync_index(conn: &mut Connection, dir: &Path) -> Result<()> {
    let files = session_files(dir)?;
    let known: HashMap<String, (u64, String, String)> = {
        let mut stmt =
            conn.prepare("SELECT session_id, bytes, identity, prefix_digest FROM indexed")?;
        stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                (
                    r.get::<_, i64>(1)? as u64,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ),
            ))
        })?
        .collect::<rusqlite::Result<_>>()?
    };
    let mut present = HashSet::new();
    for path in files {
        let Some(sid) = path
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(file_id)
            .map(str::to_string)
        else {
            continue;
        };
        present.insert(sid.clone());
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        // Metadata alone cannot distinguish an in-place rewrite, even at the same length.
        // Validate the schema header and indexed prefix digest before skipping a write transaction;
        // parsing remains incremental for appends.
        if let Some((old_bytes, old_identity, old_digest)) = known.get(&sid)
            && meta.len() == *old_bytes
            && is_indexed_unchanged(&path, *old_bytes, old_identity, old_digest)?
        {
            continue;
        }
        index_session(conn, &sid, &path)?;
    }
    let mut gone = known.keys().filter(|k| !present.contains(*k)).peekable();
    if gone.peek().is_some() {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut del_msgs = tx.prepare("DELETE FROM msgs WHERE session_id = ?1")?;
        let mut del_indexed = tx.prepare("DELETE FROM indexed WHERE session_id = ?1")?;
        for sid in gone {
            del_msgs.execute([sid])?;
            del_indexed.execute([sid])?;
        }
        drop(del_msgs);
        drop(del_indexed);
        tx.commit()?;
    }
    Ok(())
}

/// Indexes complete lines of `path` from the stored offset up to `len` (a half-written tail line is
/// left for the next sync). Serialised per database by an immediate transaction, so two processes
/// searching at once never index a line twice.
fn index_session(conn: &mut Connection, sid: &str, path: &Path) -> Result<()> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut file = platform_fs::open_nofollow_nonblocking(OpenOptions::new().read(true), path)?;
    let len = file.metadata()?.len();
    // Check even when the cached prefix matches: older indexers accepted any header version.
    // Use the same open file and length limit as the index pass, then rewind before hashing.
    let header = journal::first_schema_header(BufReader::new((&mut file).take(len)))?;
    let schema = match header.as_ref().map(migrate::header_version).transpose() {
        Ok(schema) => schema.unwrap_or(0),
        Err(_) => {
            // This is a derived cache, not session state. Keep other journals searchable and
            // leave the incompatible source alone so a compatible build can read it later.
            tx.execute("DELETE FROM msgs WHERE session_id = ?1", [sid])?;
            tx.execute("DELETE FROM indexed WHERE session_id = ?1", [sid])?;
            tx.commit()?;
            return Ok(());
        }
    };
    file.rewind()?;
    let identity = platform_fs::identity(&file)?;
    let identity = format!("{}:{}", identity.device, identity.inode);
    let previous: Option<(i64, String, String)> = tx
        .query_row(
            "SELECT bytes, identity, prefix_digest FROM indexed WHERE session_id = ?1",
            [sid],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let mut offset = previous.as_ref().map_or(0, |(bytes, _, _)| *bytes as u64);
    let mut hash = Sha256::new();
    let mut unchanged = false;
    if let Some((_, old_identity, digest)) = &previous
        && *old_identity == identity
        && offset <= len
    {
        let mut prefix = (&mut file).take(offset);
        let mut buffer = [0; 64 * 1024];
        let mut read = 0;
        loop {
            let n = prefix.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            hash.update(&buffer[..n]);
            read += n as u64;
        }
        unchanged = read == offset && *digest == dial_core::hex(&hash.clone().finalize());
    }
    if unchanged && offset == len {
        return Ok(());
    }
    if !unchanged {
        tx.execute("DELETE FROM msgs WHERE session_id = ?1", [sid])?;
        offset = 0;
        hash = Sha256::new();
    }
    let mut committed_hash = hash.clone();
    if len > offset {
        file.seek(SeekFrom::Start(offset))?;
        let mut reader = IndexReader {
            inner: BufReader::new(file.take(len - offset)),
            hash,
        };
        let mut buf = Vec::new();
        let mut insert_msg = tx.prepare(
            "INSERT INTO msgs(text, session_id, role, ts, entry_id) VALUES(?1, ?2, ?3, ?4, ?5)",
        )?;
        while let Some(line) = read_bounded_line(&mut reader, &mut buf)? {
            if !line.terminated {
                break;
            }
            offset += line.consumed as u64;
            committed_hash = reader.hash.clone();
            if line.oversized {
                continue;
            }
            let Ok(mut v) = serde_json::from_slice::<Value>(&buf) else {
                continue;
            };
            migrate::upgrade_record(schema, &mut v);
            if v.get("type").and_then(Value::as_str) != Some("message")
                || v.get("copied").and_then(Value::as_bool) == Some(true)
            {
                continue;
            }
            let Some((role, text)) = v.get("message").and_then(index_text) else {
                continue;
            };
            let ts = v.get("ts").and_then(Value::as_str).unwrap_or("");
            insert_msg.execute(params![
                text,
                sid,
                role,
                ts,
                v.get("id").and_then(Value::as_str).unwrap_or("")
            ])?;
        }
    }
    let digest = dial_core::hex(&committed_hash.finalize());
    tx.execute(
        "INSERT OR REPLACE INTO indexed(session_id, bytes, identity, prefix_digest) VALUES(?1, ?2, ?3, ?4)",
        params![sid, offset as i64, identity, digest],
    )?;
    tx.commit()?;
    Ok(())
}

/// Hash exactly the bytes consumed by the bounded line reader, including skipped oversized rows.
/// Hashing below `BufReader` would also hash read-ahead bytes and accidentally admit a torn tail.
struct IndexReader<R> {
    inner: BufReader<R>,
    hash: Sha256,
}

impl<R: Read> Read for IndexReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.hash.update(&buf[..n]);
        Ok(n)
    }
}

impl<R: Read> BufRead for IndexReader<R> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        self.inner.fill_buf()
    }

    fn consume(&mut self, amount: usize) {
        self.hash.update(&self.inner.buffer()[..amount]);
        self.inner.consume(amount);
    }
}

// ---------------------------------------------------------------- session_search tool

#[derive(Default)]
pub(in crate::storage::session) struct Filters<'a> {
    pub session: Option<&'a str>,
    pub exclude: Option<&'a str>,
    pub roles: Option<Vec<&'a str>>,
    pub group: bool,
    pub context: usize,
}

pub(in crate::storage::session) struct Match {
    pub hit: SearchHit,
    pub count: i64,
    pub nearby: Vec<(bool, String, String)>,
}

impl Session {
    /// Full-text search over every session of the project, best match first.
    ///
    /// `limit` is clamped to `1..=1001`; callers can request one lookahead hit beyond a
    /// 1000-hit display window without an unbounded query or allocation.
    pub fn search(layout: &Layout, query: &str, limit: usize) -> Result<Vec<SearchHit>> {
        Ok(
            Self::search_filtered(layout, query, limit, &search::Filters::default())?
                .into_iter()
                .map(|found| found.hit)
                .collect(),
        )
    }

    pub(in crate::storage::session) fn search_filtered(
        layout: &Layout,
        query: &str,
        limit: usize,
        filters: &Filters<'_>,
    ) -> Result<Vec<Match>> {
        let dir = layout.sessions_dir();
        let terms = query_terms(query);
        if terms.is_empty() || !dir.is_dir() {
            return Ok(Vec::new());
        }
        let limit = limit.clamp(1, MAX_SEARCH_HITS);
        let mut conn = open_index(layout)?;
        sync_index(&mut conn, &dir)?;
        // Keep neighboring rows and matches in one snapshot even if another process reindexes.
        let tx = conn.transaction()?;
        let roles = filters
            .roles
            .as_deref()
            .unwrap_or(&["user", "assistant", "tool"]);
        let predicate = "msgs MATCH ?1 AND role IN (?2,?3,?4)
            AND (?5 IS NULL OR session_id = ?5) AND (?6 IS NULL OR session_id != ?6)";
        let columns =
            "msgs.rowid, session_id, role, snippet(msgs, 0, '', '', '…', 24), ts, entry_id, text";
        // Only rank row IDs in the window. FTS5 snippet() needs the live MATCH cursor.
        let sql = if filters.group {
            format!("WITH ranked AS (
                SELECT rowid AS rid, row_number() OVER (PARTITION BY session_id ORDER BY rank, rowid) AS pos,
                       count(*) OVER (PARTITION BY session_id) AS total FROM msgs WHERE {predicate})
                SELECT {columns}, total FROM msgs JOIN ranked ON msgs.rowid = ranked.rid
                WHERE msgs MATCH ?1 AND pos = 1 ORDER BY rank, msgs.rowid LIMIT ?7")
        } else {
            format!("SELECT {columns}, 1 FROM msgs WHERE {predicate} ORDER BY rank LIMIT ?7")
        };
        let mut stmt = tx.prepare(&sql)?;
        // Every term is a quoted FTS string, so no query syntax from the caller reaches the parser.
        // Prefer sessions containing all terms; fall back to any term.
        for joiner in [" ", " OR "] {
            let q = terms
                .iter()
                .map(|t| format!("\"{t}\""))
                .collect::<Vec<_>>()
                .join(joiner);
            let mut hits = Vec::new();
            let mut rows = stmt.query(params![
                q,
                roles.first(),
                roles.get(1),
                roles.get(2),
                filters.session,
                filters.exclude,
                limit as i64
            ])?;
            while let Some(row) = rows.next()? {
                let hit = SearchHit {
                    session_id: row.get(1)?,
                    role: row.get(2)?,
                    snippet: row.get(3)?,
                    when: row.get(4)?,
                    entry_id: row.get(5)?,
                    preview: row.get(6)?,
                };
                let mut nearby = Vec::new();
                if filters.context > 0 {
                    // Append order within one indexed journal, not branch ancestry or raw messages.
                    let id: i64 = row.get(0)?;
                    for (before, cmp, order) in [(true, "<", "DESC"), (false, ">", "ASC")] {
                        let mut neighbors = tx.prepare_cached(&format!(
                            "SELECT role, substr(text,1,320) FROM msgs WHERE session_id = ?1
                             AND role IN (?2,?3,?4) AND rowid {cmp} ?5 ORDER BY rowid {order} LIMIT ?6"))?;
                        let mut context = neighbors.query(params![
                            hit.session_id,
                            roles.first(),
                            roles.get(1),
                            roles.get(2),
                            id,
                            filters.context as i64
                        ])?;
                        while let Some(other) = context.next()? {
                            nearby.push((before, other.get(0)?, other.get(1)?));
                        }
                        if before {
                            nearby.reverse();
                        }
                    }
                }
                hits.push(Match {
                    hit,
                    count: row.get(7)?,
                    nearby,
                });
            }
            if !hits.is_empty() || terms.len() == 1 {
                return Ok(hits);
            }
        }
        Ok(Vec::new())
    }
}
