//! Lookups over the symbol index: find a declaration by words, and find what mentions it.
use super::{Index, Kind, Symbol, identity, navigation, parse};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, Params, params};
use std::{collections::BTreeSet, path::Path};

pub(super) const NOTE: &str =
    "names matched in parsed code, not resolved references; read the lines before relying on them";
/// Changed declarations reported for one edit, and files listed for each.
const MAX_CHANGES: usize = 8;
const MAX_FILES: usize = 6;
const MAX_LINES: usize = 3;
/// Files examined for one name. A name used more widely than this is reported by count.
const MAX_CANDIDATES: usize = 400;
const MAX_MATCHES: usize = 60;
/// Declarations shown for one name in a text search. A name declared more often is too common to
/// say which one is meant, so none are shown.
const MAX_NAMESAKES: usize = 4;
/// Names taken from one text-search pattern.
const MAX_NAMES: usize = 3;
/// Text search never waits longer than this for an index that is being updated.
const TEXT_SEARCH_WAIT: std::time::Duration = std::time::Duration::from_millis(50);
/// Words that may precede the name in a pattern such as `pub fn name`.
const LEADING_WORDS: &[&str] = &[
    "async",
    "class",
    "const",
    "def",
    "enum",
    "export",
    "fn",
    "func",
    "function",
    "impl",
    "interface",
    "let",
    "mod",
    "pub",
    "self",
    "static",
    "struct",
    "this",
    "trait",
    "type",
    "var",
];

/// The identifiers a text-search pattern asks for, each with the type written before it as in
/// `Queue::push`. Only alternatives that spell out one name count; anything else is ordinary text.
fn pattern_names(pattern: &str) -> Vec<(Option<String>, String)> {
    let identifier = |word: &str| {
        word.len() >= 3
            && !word.starts_with(|c: char| c.is_ascii_digit())
            && word.chars().all(|c| c == '_' || c.is_alphanumeric())
    };
    let mut names = Vec::new();
    for alternative in pattern.split('|') {
        let text = ["\\b", "\\s+", "\\s*", "\\(", "\\)", "\\."]
            .iter()
            .fold(alternative.to_owned(), |text, escape| {
                text.replace(escape, " ")
            });
        let words: Vec<&str> = text
            .split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | '.'))
            .filter(|word| !word.is_empty())
            .collect();
        let Some((last, before)) = words.split_last() else {
            continue;
        };
        if !before.iter().all(|word| LEADING_WORDS.contains(word)) {
            continue;
        }
        let mut parts = last.rsplit("::");
        let name = parts.next().unwrap_or_default();
        // A lowercase qualifier is a module, which the index does not record as an owner.
        let owner = parts
            .next()
            .filter(|owner| owner.starts_with(char::is_uppercase));
        let found = (owner.map(str::to_owned), name.to_owned());
        if identifier(name) && !LEADING_WORDS.contains(&name) && !names.contains(&found) {
            names.push(found);
        }
    }
    names.truncate(MAX_NAMES);
    names
}

pub(super) struct Found {
    pub path: String,
    pub family: String,
    test: bool,
    pub symbol: Symbol,
}

/// `filter` must join `files` as `f`.
pub(super) fn load(conn: &Connection, filter: &str, args: impl Params) -> Result<Vec<Found>> {
    let sql = format!(
        "SELECT f.path,f.family,f.test,s.name,s.owner,s.kind,s.start,s.end,s.header,s.doc,s.fingerprint,s.implicit FROM symbols s {filter}"
    );
    let rows = conn
        .prepare_cached(&sql)?
        .query_map(args, |r| {
            Ok(Found {
                path: r.get(0)?,
                family: r.get(1)?,
                test: r.get(2)?,
                symbol: Symbol {
                    name: r.get(3)?,
                    owner: r.get(4)?,
                    kind: Kind::from_label(&r.get::<_, String>(5)?),
                    start: r.get::<_, i64>(6)? as usize,
                    end: r.get::<_, i64>(7)? as usize,
                    header: r.get(8)?,
                    doc: r.get(9)?,
                    fingerprint: r.get::<_, i64>(10)?.cast_unsigned(),
                    implicit: r.get(11)?,
                    bytes: 0..0,
                },
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

struct Dependent {
    path: String,
    test: bool,
    /// Some use shares a line with the qualifier, as in `Queue::push`.
    direct: bool,
    /// Use lines, each with the declaration around it.
    lines: Vec<(usize, Option<String>)>,
}

#[derive(Default)]
struct Dependents {
    files: Vec<Dependent>,
    /// Files using the same name that could not be tied to this declaration.
    unattributed: usize,
}

/// What a file must also name before a use of a commonly declared name counts: the owning type,
/// or for a free declaration the module it lives in.
fn qualifier(symbol: &Symbol, path: &str) -> String {
    if let Some(owner) = &symbol.owner {
        return owner.clone();
    }
    let path = Path::new(path);
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    if matches!(
        &*stem,
        "mod" | "lib" | "main" | "index" | "tests" | "__init__"
    ) && let Some(parent) = path.parent().and_then(Path::file_name)
    {
        return parent.to_string_lossy().into_owned();
    }
    stem.into_owned()
}

/// Path prefix outside which a declaration cannot be used, when syntax settles that: a private
/// Rust item is visible in its own module and those below it. Members are left out because a
/// trait implementation's methods carry no visibility of their own.
fn private_to(symbol: &Symbol, path: &str, family: &str) -> Option<String> {
    if family != "rust"
        || symbol.owner.is_some()
        || symbol.kind == Kind::Macro
        || symbol.header.starts_with("pub")
    {
        return None;
    }
    let path = Path::new(path);
    let module = match path.file_name()?.to_str()? {
        "mod.rs" | "lib.rs" | "main.rs" => path.parent()?.to_path_buf(),
        _ => path.with_extension(""),
    };
    if module.as_os_str().is_empty() {
        return None;
    }
    Some(format!("{}{}", module.display(), std::path::MAIN_SEPARATOR))
}

fn dependents(conn: &Connection, path: &str, family: &str, symbol: &Symbol) -> Result<Dependents> {
    let private = private_to(symbol, path, family);
    let ambiguous: bool = private.is_none() && conn
        .prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM symbols s JOIN files f ON f.id=s.file WHERE s.name=?1 AND f.family=?2 AND NOT (f.path=?3 AND s.owner IS ?4))",
        )?
        .query_row(params![symbol.name, family, path, symbol.owner], |r| {
            r.get(0)
        })?;
    let qualifier = ambiguous.then(|| qualifier(symbol, path));
    let rows = conn
        .prepare_cached(
            "SELECT f.id,f.path,f.test,u.lines,
                (SELECT w.lines FROM names q JOIN uses w ON w.name=q.id WHERE q.name=?3 AND w.file=f.id) AS beside
             FROM names n JOIN uses u ON u.name=n.id JOIN files f ON f.id=u.file
             WHERE n.name=?1 AND f.family=?2 AND (?3 IS NULL OR f.path=?4 OR beside IS NOT NULL)
                AND (?6 IS NULL OR f.path=?4 OR substr(f.path,1,length(?6))=?6)
             ORDER BY f.path LIMIT ?5",
        )?
        .query_map(
            params![symbol.name, family, qualifier, path, MAX_CANDIDATES as i64, private],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, bool>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<String>>(4)?,
                ))
            },
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut around = conn.prepare_cached(
        "SELECT name,owner FROM symbols WHERE file=?1 AND start<=?2 AND end>=?2 ORDER BY end-start LIMIT 1",
    )?;
    let candidates = rows.len();
    let mut files = Vec::new();
    for (file, used_in, test, lines, beside) in rows {
        let beside: BTreeSet<usize> = beside
            .iter()
            .flat_map(|lines| lines.split(','))
            .filter_map(|line| line.parse().ok())
            .collect();
        let mut found = Vec::new();
        for line in lines.split(',').filter_map(|line| line.parse::<i64>().ok()) {
            let enclosing = around
                .query_row([file, line], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
                })
                .optional()?;
            // Recursion is not a dependency.
            if used_in == path
                && enclosing
                    .as_ref()
                    .is_some_and(|(name, owner)| *name == symbol.name && *owner == symbol.owner)
            {
                continue;
            }
            let enclosing = enclosing.map(|(name, owner)| match owner {
                Some(owner) => format!("{owner}::{name}"),
                None => name,
            });
            found.push((line as usize, enclosing));
        }
        if !found.is_empty() {
            // Code inside a declaration says more than an import line.
            found.sort_by_key(|(line, enclosing)| {
                (!beside.contains(line), enclosing.is_none(), *line)
            });
            files.push(Dependent {
                path: used_in,
                test,
                direct: found.iter().any(|(line, _)| beside.contains(line)),
                lines: found,
            });
        }
    }
    let near = |other: &str| {
        Path::new(path)
            .components()
            .zip(Path::new(other).components())
            .take_while(|(a, b)| a == b)
            .count()
    };
    files.sort_by_cached_key(|file| {
        (
            !file.direct,
            file.test,
            std::cmp::Reverse(near(&file.path)),
            std::cmp::Reverse(file.lines.len()),
            file.path.clone(),
        )
    });
    let unattributed = if ambiguous {
        let all: i64 = conn
            .prepare_cached(
                "SELECT count(*) FROM names n JOIN uses u ON u.name=n.id JOIN files f ON f.id=u.file WHERE n.name=?1 AND f.family=?2",
            )?
            .query_row([&symbol.name, family], |r| r.get(0))?;
        (all as usize).saturating_sub(candidates)
    } else {
        0
    };
    Ok(Dependents {
        files,
        unattributed,
    })
}

impl Dependents {
    fn count(&self) -> String {
        let more = if self.files.len() >= MAX_CANDIDATES {
            "+"
        } else {
            ""
        };
        let plural = if self.files.len() == 1 { "" } else { "s" };
        let mut text = format!("{}{more} file{plural}", self.files.len());
        if self.unattributed > 0 {
            text.push_str(&format!(
                "; {} more use this common name and could not be tied to it",
                self.unattributed
            ));
        }
        text
    }

    fn render(&self) -> String {
        let mut out = String::new();
        for file in self.files.iter().take(MAX_FILES) {
            let lines: Vec<String> = file
                .lines
                .iter()
                .take(MAX_LINES)
                .map(|(line, enclosing)| match enclosing {
                    Some(name) => format!("{line} in {name}"),
                    None => line.to_string(),
                })
                .collect();
            let more = file.lines.len().saturating_sub(MAX_LINES);
            out.push_str(&format!(
                "    {}{}:{}{}\n",
                if file.test { "test " } else { "" },
                file.path,
                lines.join(", "),
                if more > 0 {
                    format!(" (+{more} lines)")
                } else {
                    String::new()
                }
            ));
        }
        if self.files.len() > MAX_FILES {
            out.push_str(&format!(
                "    … {} more files\n",
                self.files.len() - MAX_FILES
            ));
        }
        out
    }
}

/// Append whole rows while they fit.
pub(super) fn push_within(out: &mut String, row: &str, max_bytes: usize) -> bool {
    let fits = out.len() + row.len() <= max_bytes;
    if fits {
        out.push_str(row);
    }
    fits
}

impl Index {
    /// Dependents whose shown files match the disk, after re-reading any that do not.
    fn current_dependents(&self, path: &str, family: &str, symbol: &Symbol) -> Result<Dependents> {
        let found = dependents(&self.conn.lock(), path, family, symbol)?;
        if self.reread_stale(found.files.iter().take(MAX_FILES).map(|file| &file.path))? {
            return dependents(&self.conn.lock(), path, family, symbol);
        }
        Ok(found)
    }

    fn reread_stale<'a>(&self, paths: impl Iterator<Item = &'a String>) -> Result<bool> {
        let mut stale = Vec::new();
        for path in paths {
            let known: Option<String> = self
                .conn
                .lock()
                .prepare_cached("SELECT identity FROM files WHERE path=?1")?
                .query_row([path], |r| r.get(0))
                .optional()?;
            if known != identity(&self.root.join(path)) && !stale.contains(path) {
                stale.push(path.clone());
            }
        }
        if stale.is_empty() {
            return Ok(false);
        }
        self.update(&stale)?;
        Ok(true)
    }

    /// Whether every admitted file has been read at least once.
    pub(in crate::tools) fn complete(&self) -> Result<bool> {
        Ok(self
            .conn
            .lock()
            .query_row("SELECT value FROM meta WHERE key='complete'", [], |r| {
                r.get::<_, String>(0)
            })
            .optional()?
            .is_some_and(|value| value == "true"))
    }

    /// Size and coverage, for people inspecting the index.
    pub(in crate::tools::knowledge::codebase) fn summary(&self) -> Result<serde_json::Value> {
        let complete = self.complete()?;
        let (files, declarations): (i64, i64) = self.conn.lock().query_row(
            "SELECT (SELECT COUNT(*) FROM files),(SELECT COUNT(*) FROM symbols)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok(serde_json::json!({"files":files,"declarations":declarations,"complete":complete}))
    }

    /// What the undelivered edits changed and which code uses it, with the files compared.
    pub(in crate::tools::knowledge::codebase) fn edit_impact(
        &self,
        max_bytes: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<(String, Vec<String>)> {
        let paths: Vec<String> = self.pending.lock().keys().cloned().collect();
        if paths.is_empty() {
            return Ok(Default::default());
        }
        self.update(&paths)?;
        let mut changed = Vec::new();
        for path in &paths {
            ensure!(!cancelled(), "impact hints cancelled");
            let Some(family) = parse::family(Path::new(path)) else {
                continue;
            };
            let after = self.stored(path)?;
            let found = match self.pending.lock().get(path) {
                Some(Some(before)) => parse::changes(before, &after),
                _ => continue,
            };
            changed.extend(
                found
                    .into_iter()
                    .map(|(change, symbol)| (change, path, family, symbol)),
            );
        }
        changed.sort_by_key(|(change, ..)| *change);
        let mut out = format!("\nChange impact ({NOTE}):\n");
        let header = out.len();
        let (mut shown, mut omitted) = (0, 0);
        for (change, path, family, symbol) in changed {
            ensure!(!cancelled(), "impact hints cancelled");
            if shown == MAX_CHANGES {
                omitted += 1;
                continue;
            }
            let users = self.current_dependents(path, family, &symbol)?;
            if users.files.is_empty() {
                continue;
            }
            let row = format!(
                "- {} ({path}) {}: used in {}\n{}",
                symbol.qualified(),
                change.label(),
                users.count(),
                users.render()
            );
            // Leave room for the closing count.
            if push_within(&mut out, &row, max_bytes.saturating_sub(80)) {
                shown += 1;
            } else {
                omitted += 1;
            }
        }
        if omitted > 0 {
            out.push_str(&format!(
                "- {omitted} more changed declarations were not listed\n"
            ));
        }
        if out.len() == header {
            out.clear();
        }
        Ok((out, paths))
    }

    /// Where a named declaration, or each declaration of a file, is used.
    pub(in crate::tools::knowledge::codebase) fn users(
        &self,
        name: Option<&str>,
        paths: &[String],
        max_bytes: usize,
    ) -> Result<String> {
        let mut found = Vec::new();
        if let Some(name) = name {
            let name = name.trim().trim_end_matches("()").replace('.', "::");
            let (owner, name) = name
                .rsplit_once("::")
                .map_or((None, name.as_str()), |(owner, name)| {
                    (owner.rsplit("::").next(), name)
                });
            found = load(
                &self.conn.lock(),
                "JOIN files f ON f.id=s.file WHERE s.name=?1 AND (?2 IS NULL OR s.owner=?2) ORDER BY f.test,f.path,s.start LIMIT 20",
                params![name, owner],
            )?;
        }
        self.reread_stale(paths.iter())?;
        for path in paths {
            found.extend(load(
                &self.conn.lock(),
                "JOIN files f ON f.id=s.file WHERE f.path=?1 ORDER BY s.start",
                [path],
            )?);
        }
        let mut rows = Vec::new();
        for item in found {
            let users = self.current_dependents(&item.path, &item.family, &item.symbol)?;
            let elsewhere = users.files.iter().filter(|f| f.path != item.path).count();
            // A file listing is about its effect on other files; a named lookup shows everything.
            if name.is_some() || elsewhere > 0 {
                rows.push((elsewhere, item, users));
            }
        }
        rows.sort_by_key(|(elsewhere, ..)| std::cmp::Reverse(*elsewhere));
        if rows.is_empty() {
            return Ok(String::new());
        }
        let mut out = format!("\nUsed by ({NOTE}):\n");
        let total = rows.len();
        let mut shown = 0;
        for (_, item, users) in rows {
            let row = format!(
                "- {} {}:{}-{}: used in {}\n{}",
                item.symbol.qualified(),
                item.path,
                item.symbol.start,
                item.symbol.end,
                users.count(),
                users.render()
            );
            if !push_within(&mut out, &row, max_bytes.saturating_sub(80)) {
                break;
            }
            shown += 1;
        }
        if shown < total {
            out.push_str(&format!("- {} more declarations omitted\n", total - shown));
        }
        Ok(out)
    }

    /// Declarations whose name, signature, comment or path share words with `query`.
    pub(in crate::tools) fn search(
        &self,
        query: &str,
        scope: &str,
        limit: usize,
        max_bytes: usize,
    ) -> Result<String> {
        let terms = navigation::search_terms(query);
        if terms.is_empty() {
            return Ok(String::new());
        }
        let matches = self.matches(&terms, scope, limit)?;
        let matches = if self.reread_stale(matches.iter().map(|found| &found.path))? {
            self.matches(&terms, scope, limit)?
        } else {
            matches
        };
        let mut out = format!("Matching declarations (project symbol index; {NOTE}):\n");
        let header = out.len();
        for found in matches {
            push_within(&mut out, &self.declaration_row(&found)?, max_bytes);
        }
        if out.len() == header {
            out.clear();
        }
        Ok(out)
    }

    /// One declaration with its lines, header, comment and the files that use it.
    fn declaration_row(&self, found: &Found) -> Result<String> {
        let Found {
            path,
            family,
            symbol,
            ..
        } = found;
        let users = dependents(&self.conn.lock(), path, family, symbol)?;
        let others: Vec<&str> = users
            .files
            .iter()
            .filter(|file| file.path != *path)
            .take(MAX_LINES)
            .map(|file| file.path.as_str())
            .collect();
        let doc = if symbol.doc.is_empty() {
            String::new()
        } else {
            format!(" — {}", symbol.doc)
        };
        let used = if others.is_empty() {
            String::new()
        } else {
            format!(" [used in {}: {}]", users.count(), others.join(", "))
        };
        Ok(format!(
            "{path}:{}-{} {} {}: {}{doc}{used}\n",
            symbol.start,
            symbol.end,
            symbol.kind.label(),
            symbol.qualified(),
            symbol.clipped_header()
        ))
    }

    /// Declarations of the names a text-search `pattern` spells out, anywhere in the project, so a
    /// capped or too narrow search still says where to look. `shown` files are left out: the
    /// caller already listed their matching lines.
    pub(in crate::tools) fn declared(
        &self,
        pattern: &str,
        shown: &BTreeSet<String>,
        max_bytes: usize,
    ) -> Result<String> {
        let names = pattern_names(pattern);
        if names.is_empty() || self.conn.try_lock_for(TEXT_SEARCH_WAIT).is_none() {
            return Ok(String::new());
        }
        let find = || -> Result<Vec<Found>> {
            let mut all = Vec::new();
            for (owner, name) in &names {
                let found = load(
                    &self.conn.lock(),
                    "JOIN files f ON f.id=s.file WHERE s.name=?1 AND (?2 IS NULL OR s.owner=?2) ORDER BY f.test,f.path,s.start LIMIT ?3",
                    params![name, owner, MAX_NAMESAKES as i64 + 1],
                )?;
                if found.len() <= MAX_NAMESAKES {
                    all.extend(
                        found
                            .into_iter()
                            .filter(|found| !shown.contains(&found.path)),
                    );
                }
            }
            Ok(all)
        };
        let mut found = find()?;
        if self.reread_stale(found.iter().map(|found| &found.path))? {
            found = find()?;
        }
        let mut out = format!("Declared in (project symbol index; {NOTE}):\n");
        let header = out.len();
        for found in &found {
            push_within(&mut out, &self.declaration_row(found)?, max_bytes);
        }
        if out.len() == header {
            out.clear();
        }
        Ok(out)
    }

    fn matches(&self, terms: &BTreeSet<String>, scope: &str, limit: usize) -> Result<Vec<Found>> {
        // Terms are alphanumeric, so quoting them is enough for the query syntax.
        let query = terms
            .iter()
            .map(|term| format!("\"{term}\""))
            .collect::<Vec<_>>()
            .join(" OR ");
        let scope = if scope.is_empty() || scope == "." {
            String::new()
        } else {
            scope.trim_end_matches('/').to_owned()
        };
        let found = load(
            &self.conn.lock(),
            "JOIN files f ON f.id=s.file JOIN symbols_fts t ON t.rowid=s.id
             WHERE symbols_fts MATCH ?1 AND (?2='' OR f.path=?2 OR substr(f.path,1,length(?2)+1)=?2||'/')
             ORDER BY bm25(symbols_fts,6.0,1.0) LIMIT ?3",
            params![query, scope, MAX_MATCHES as i64],
        )?;
        let wants_tests = terms.contains("test");
        // One shared word out of many is noise in a long question.
        let required = terms.len().div_ceil(2).min(3);
        let mut ranked: Vec<_> = found
            .into_iter()
            .filter_map(|found| {
                let (name, words) = parse::search_text(&found.symbol, &found.path);
                let has = |text: &str, term: &String| text.split(' ').any(|word| word == term);
                let covered = terms
                    .iter()
                    .filter(|term| has(&name, term) || has(&words, term))
                    .count();
                (covered >= required).then_some((covered, found))
            })
            .collect();
        // Stable: relevance order breaks ties.
        ranked.sort_by_key(|(covered, found)| {
            (found.test && !wants_tests, std::cmp::Reverse(*covered))
        });
        Ok(ranked
            .into_iter()
            .take(limit)
            .map(|(_, found)| found)
            .collect())
    }
}
