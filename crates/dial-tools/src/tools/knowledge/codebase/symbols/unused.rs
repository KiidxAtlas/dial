//! Declarations nothing appears to use. A starting point for cleanup, never proof: each row carries
//! the evidence against it, and what the index cannot judge is counted instead of listed.
use super::{
    Index, MAX_SOURCE, MAX_USE_LINES, SCAN_WORKERS,
    query::{Found, NOTE, load, push_within},
};
use crate::{
    storage::memory::screen,
    tools::{
        Workspace,
        fs::{
            search::conventional_test,
            walk::{Walk, open_search_file},
        },
    },
};
use anyhow::{Result, ensure};
use rusqlite::params;
use std::{
    collections::{HashMap, HashSet},
    io::Read,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
    thread,
};

/// Text mentions shown for one name.
const MAX_MENTIONS: usize = 2;
/// Mentions collected for one name and file before filtering.
const MAX_FILE_MENTIONS: usize = 8;

/// Where a name occurs as a whole word, whatever the syntax around it.
type Mentions = HashMap<String, Vec<(String, usize)>>;

struct Candidate {
    found: Found,
    tests_only: bool,
    mentions: Vec<(String, usize)>,
}

fn mentions_in(root: &Path, path: &str, names: &HashSet<&str>, into: &mut Mentions) {
    let mut bytes = Vec::new();
    let Ok(file) = open_search_file(&root.join(path)) else {
        return;
    };
    if file.take(MAX_SOURCE + 1).read_to_end(&mut bytes).is_err()
        || bytes.len() as u64 > MAX_SOURCE
        || bytes.contains(&0)
    {
        return;
    }
    let text = String::from_utf8_lossy(&bytes);
    let mut seen: HashMap<&str, usize> = HashMap::new();
    for (line, content) in text.lines().enumerate() {
        for word in content.split(|c: char| !(c.is_alphanumeric() || c == '_')) {
            if let Some(name) = names.get(word) {
                let count = seen.entry(name).or_default();
                if *count < MAX_FILE_MENTIONS {
                    *count += 1;
                    into.entry((*name).to_owned())
                        .or_default()
                        .push((path.to_owned(), line + 1));
                }
            }
        }
    }
}

impl Index {
    /// Declarations under `scopes` (files or folders; all when empty) with no use outside
    /// themselves, or none outside test files.
    pub(in crate::tools::knowledge::codebase) fn unused(
        &self,
        ws: &Workspace,
        scopes: &[String],
        max_bytes: usize,
    ) -> Result<String> {
        let scopes: Vec<PathBuf> = scopes
            .iter()
            .map(|scope| {
                let path = scope.trim_start_matches("./");
                let path = if path == "." { "" } else { path };
                ensure!(
                    self.root.join(path).exists(),
                    "no such file or folder: {scope}"
                );
                Ok(Path::new(path).components().collect())
            })
            .collect::<Result<_>>()?;
        let within = |path: &str| {
            scopes.is_empty()
                || scopes
                    .iter()
                    .any(|scope| Path::new(path).starts_with(scope))
        };
        // A stale row could call code unused that was just given its first caller.
        let complete = self.refresh(ws, &AtomicBool::new(false))?.complete;
        let (mut candidates, unjudged) = self.unused_candidates(&within)?;
        let names: HashSet<&str> = candidates
            .iter()
            .map(|candidate| candidate.found.symbol.name.as_str())
            .collect();
        let mentions = self.mentions(ws, &names);
        for candidate in &mut candidates {
            let Found { path, symbol, .. } = &candidate.found;
            candidate.mentions = mentions
                .get(&symbol.name)
                .into_iter()
                .flatten()
                .filter(|(file, line)| {
                    !(file == path && (symbol.start..=symbol.end).contains(line))
                        && !(candidate.tests_only && conventional_test(Path::new(file)))
                })
                .cloned()
                .collect();
        }
        candidates.sort_by_key(|candidate| (candidate.tests_only, !candidate.mentions.is_empty()));

        let mut out = format!("Possibly unused declarations ({NOTE}):\n");
        if !complete {
            out.push_str("The index is incomplete, so some users may be missing.\n");
        }
        let total = candidates.len();
        let mut shown = 0;
        // Leave room for the closing notes.
        let budget = max_bytes.saturating_sub(700);
        for tests_only in [false, true] {
            let group: Vec<&Candidate> = candidates
                .iter()
                .filter(|candidate| candidate.tests_only == tests_only)
                .collect();
            if group.is_empty() {
                continue;
            }
            let title = if tests_only {
                "Used only by tests"
            } else {
                "No use found"
            };
            // The second group keeps a share when the first is long.
            let limit = if tests_only { budget } else { budget * 2 / 3 };
            if !push_within(&mut out, &format!("{title} ({}):\n", group.len()), limit) {
                continue;
            }
            for candidate in group {
                if !push_within(&mut out, &candidate.render(), limit) {
                    break;
                }
                shown += 1;
            }
        }
        if total == 0 {
            out.push_str("None found.\n");
        } else if shown < total {
            out.push_str(&format!(
                "{} more not listed; pass sources (files or folders) to narrow the report.\n",
                total - shown
            ));
        }
        out.push_str(&format!(
            "{unjudged} declarations were not judged: tests, attribute-registered code, trait or base-class members, entry points and very short names.\n\
             Before deleting, read each declaration and any text mention, consider other projects that use public items, and build and test afterwards. A name shared with used code is never listed."
        ));
        Ok(out)
    }

    /// Candidates without mentions, and how many declarations in scope could not be judged.
    fn unused_candidates(&self, within: &dyn Fn(&str) -> bool) -> Result<(Vec<Candidate>, usize)> {
        let conn = self.conn.lock();
        let found = load(
            &conn,
            "JOIN files f ON f.id=s.file WHERE f.test=0 AND s.implicit=0 AND NOT EXISTS(
                SELECT 1 FROM names n JOIN uses u ON u.name=n.id JOIN files g ON g.id=u.file
                WHERE n.name=s.name AND g.family=f.family AND g.id<>f.id AND g.test=0)
             ORDER BY f.path,s.start",
            [],
        )?;
        let mut own = conn.prepare_cached(
            "SELECT u.lines FROM names n JOIN uses u ON u.name=n.id JOIN files f ON f.id=u.file WHERE n.name=?1 AND f.path=?2",
        )?;
        let mut tested = conn.prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM names n JOIN uses u ON u.name=n.id JOIN files g ON g.id=u.file WHERE n.name=?1 AND g.family=?2 AND g.test=1)",
        )?;
        let mut candidates = Vec::new();
        for found in found {
            if !within(&found.path) {
                continue;
            }
            let symbol = &found.symbol;
            let lines: Vec<String> = own
                .query_map(params![symbol.name, found.path], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            let lines: Vec<usize> = lines
                .iter()
                .flat_map(|lines| lines.split(','))
                .filter_map(|line| line.parse().ok())
                .collect();
            // Recursion is not a use. A full list may have dropped a line that is one.
            if lines.len() >= MAX_USE_LINES
                || lines
                    .iter()
                    .any(|line| !(symbol.start..=symbol.end).contains(line))
            {
                continue;
            }
            let tests_only = tested.query_row(params![symbol.name, found.family], |r| r.get(0))?;
            candidates.push(Candidate {
                found,
                tests_only,
                mentions: Vec::new(),
            });
        }
        let unjudged = conn
            .prepare("SELECT f.path FROM symbols s JOIN files f ON f.id=s.file WHERE f.test=0 AND s.implicit=1")?
            .query_map([], |r| r.get::<_, String>(0))?
            .filter(|path| path.as_ref().is_ok_and(|path| within(path)))
            .count();
        Ok((candidates, unjudged))
    }

    /// Whole-word occurrences in every admitted text file, including languages the index cannot
    /// parse, comments and strings.
    fn mentions(&self, ws: &Workspace, names: &HashSet<&str>) -> Mentions {
        let mut paths = Vec::new();
        if names.is_empty() {
            return Mentions::new();
        }
        Walk::new(ws).run(ws.root(), &mut |absolute| {
            if let Ok(relative) = absolute.strip_prefix(ws.root())
                && let path = relative.to_string_lossy().into_owned()
                && screen(&path).is_ok()
            {
                paths.push(path);
            }
            true
        });
        let parts: Vec<Mentions> = thread::scope(|scope| {
            let workers: Vec<_> = paths
                .chunks(paths.len().div_ceil(SCAN_WORKERS).max(1))
                .map(|paths| {
                    scope.spawn(move || {
                        let mut found = Mentions::new();
                        for path in paths {
                            mentions_in(&self.root, path, names, &mut found);
                        }
                        found
                    })
                })
                .collect();
            workers
                .into_iter()
                .map(|worker| {
                    worker
                        .join()
                        .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
                })
                .collect()
        });
        let mut all = Mentions::new();
        for (name, places) in parts.into_iter().flatten() {
            all.entry(name).or_default().extend(places);
        }
        all
    }
}

impl Candidate {
    fn render(&self) -> String {
        let Found { path, symbol, .. } = &self.found;
        let public = if symbol.header.starts_with("pub ") {
            " (public)"
        } else {
            ""
        };
        let mentions = if self.mentions.is_empty() {
            String::new()
        } else {
            let shown: Vec<String> = self
                .mentions
                .iter()
                .take(MAX_MENTIONS)
                .map(|(path, line)| format!("{path}:{line}"))
                .collect();
            let more = self.mentions.len().saturating_sub(MAX_MENTIONS);
            let more = if more > 0 {
                format!(" (+{more})")
            } else {
                String::new()
            };
            format!("; name also in text at {}{more}", shown.join(", "))
        };
        format!(
            "- {path}:{}-{} {} {}{public}{mentions}\n",
            symbol.start,
            symbol.end,
            symbol.kind.label(),
            symbol.qualified()
        )
    }
}
