//! Bounded workspace search. Pages use sorted component/depth-first file order, except for
//! `glob` with `sort="mtime"`, which orders by descending modification time.
//! A bare numeric `cursor` skips that many results (matching lines, or non-overlapping
//! multiline matches; matching files in the `output="files"`/`"count"` summary modes).
//! Copy `next_cursor` from the footer to continue an unchanged query/workspace. It encodes an
//! inclusive file position, matches already consumed there and any skip still pending, or just
//! the numeric offset for mtime-sorted glob.
//! Coverage is per call; ignored subtrees are explicitly not enumerated.
//! Grep edit evidence uses immutable UTF-8 source snapshots and only complete
//! verbatim rows surviving the final 48 KiB page budget, including its footer.
//! Summary modes show no source rows and so record no edit evidence.
//! Freshness failures retain the observation but grant no authority for that file.

use super::walk::SearchWalk;
use crate::tools::{MAX_LIST, Workspace, io_message, opt_bool, opt_str, opt_u64, req_str};
use anyhow::Result;
use ast_grep_core::Language as _;
use regex::bytes::{Regex, RegexBuilder};
use serde_json::Value;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};

mod names;
pub(in crate::tools) use names::find_paths;
mod preview;

const DEFAULT_GREP_MATCHES: usize = 400;
const MAX_GREP_MATCHES: usize = 1000;
const MAX_GREP_CONTEXT: usize = 10;
const MAX_GREP_OUTPUT: usize = 48 * 1024;
const MAX_GREP_FILE: u64 = 4 * 1024 * 1024;
const MAX_GREP_LINE: usize = 300;
const MAX_PATTERN: usize = 512;
const REGEX_SIZE_LIMIT: usize = 1 << 20;
const REGEX_DFA_LIMIT: usize = 8 << 20;
const MAX_GREP_BYTES: u64 = 64 * 1024 * 1024;
/// Matching lines one file may add to a page when `limit` is defaulted. An explicit
/// `limit` lifts it; otherwise the rest of that file is named in the footer.
const GREP_PER_FILE: usize = 20;
/// Unset `context` on a lines search with at most this many matches gets `GREP_AUTO_CONTEXT`.
const GREP_AUTO_CONTEXT_MATCHES: usize = 8;
const GREP_AUTO_CONTEXT: usize = 2;
/// Room for the declarations of a searched name.
const GREP_DECLARATION_BYTES: usize = 1200;
/// Files handed to worker threads at a time, the smallest batch worth the threads, and their cap.
const PARALLEL_BATCH: usize = 64;
const PARALLEL_MIN_FILES: usize = 16;
const MAX_GREP_WORKERS: usize = 8;
/// At most 16 MiB of speculative file buffers, independent of host CPU count.
const PREFETCH_FILES: usize = 4;
const GREP_WITNESS_WARNING: &str = "[edit witnesses: some observed files changed or could not be verified; no new edit authority was recorded for those files]\n";
/// Appended to a capped `lines` page: a summary page names every matching file far more cheaply.
const GREP_FILES_HINT: &str = "; output=\"files\" lists matching files with match counts";

/// What a grep page reports: matching rows (default), matching files with counts, or totals.
#[derive(Clone, Copy, PartialEq, Eq)]
enum OutputMode {
    Lines,
    Files,
    Count,
}

impl OutputMode {
    fn parse(args: &Value) -> Result<Self, String> {
        match opt_str(args, "output")? {
            None | Some("lines") => Ok(Self::Lines),
            Some("files") => Ok(Self::Files),
            Some("count") => Ok(Self::Count),
            Some(other) => Err(format!(
                "output must be \"lines\", \"files\" or \"count\", not {other:?}"
            )),
        }
    }
}

/// Non-overlapping whole-file matches, advancing past empty matches like the multiline page.
fn count_multiline(matcher: &Regex, bytes: &[u8]) -> usize {
    let (mut offset, mut count) = (0, 0);
    while let Some(found) = matcher.find_at(bytes, offset) {
        count += 1;
        if found.end() > found.start() {
            offset = found.end();
        } else if found.end() < bytes.len() {
            offset = found.end() + 1;
        } else {
            break;
        }
    }
    count
}

/// Whether whole-buffer `matcher.is_match(bytes)` is a sound fast-reject for line-by-line
/// matching: when it returns `false`, no `trim_eol(line)` can match.
fn can_whole_buffer_reject(matcher: &Regex, bytes: &[u8]) -> bool {
    let pattern = matcher.as_str();
    if pattern.contains(r"\A")
        || pattern.contains(r"\z")
        || (pattern.contains("(?") && pattern.contains('-'))
    {
        return false;
    }
    // `trim_eol` strips `\r` before `\n` (and trailing `\r`); without `\r` in the buffer,
    // `multi_line(true)` `$` matches the exact same line endings as `trim_eol`.
    !pattern.contains('$') || !bytes.contains(&b'\r')
}

/// Matching lines of a file (or non-overlapping multiline matches), as a summary page counts them.
fn match_count(matcher: &Regex, multiline: bool, invert: bool, bytes: &[u8]) -> usize {
    if multiline {
        count_multiline(matcher, bytes)
    } else {
        if !invert && can_whole_buffer_reject(matcher, bytes) && !matcher.is_match(bytes) {
            return 0;
        }
        bytes
            .split_inclusive(|&b| b == b'\n')
            .filter(|raw| matcher.is_match(trim_eol(raw)) != invert)
            .count()
    }
}

/// Whether a `lines` page could show anything from the file: the same test the row search applies.
fn any_match(matcher: &Regex, multiline: bool, invert: bool, bytes: &[u8]) -> bool {
    if multiline {
        matcher.is_match(bytes)
    } else {
        if !invert && can_whole_buffer_reject(matcher, bytes) && !matcher.is_match(bytes) {
            return false;
        }
        bytes
            .split_inclusive(|&b| b == b'\n')
            .any(|raw| matcher.is_match(trim_eol(raw)) != invert)
    }
}

/// What looking at a path found, before any content is read.
enum Stat {
    /// Outside the workspace, a symlink or unreadable.
    Unreadable,
    /// Not a regular file (a directory entry changed since the walk).
    NotFile,
    /// A regular file; `partial` when it exceeds the per-file read limit.
    File { partial: bool },
}

/// Confinement and type checks repeated immediately before opening a file.
fn stat_file(ws: &Workspace, path: &Path) -> Stat {
    if path.to_str().is_none()
        || ws.root_containing(path).is_none()
        || ws.is_protected_canonical(path)
    {
        return Stat::Unreadable;
    }
    match fs::symlink_metadata(path) {
        Err(_) => Stat::Unreadable,
        Ok(meta) if meta.file_type().is_symlink() => Stat::Unreadable,
        Ok(meta) if !meta.is_file() => Stat::NotFile,
        Ok(meta) => Stat::File {
            partial: meta.len() > MAX_GREP_FILE,
        },
    }
}

/// What reading a file's content produced; each carries the bytes read toward the byte budget.
enum Read {
    Failed(u64),
    /// A NUL byte within the first 8 KiB.
    Binary(u64),
    Text(u64),
}

/// Read up to the per-file limit into `bytes`, probing the first 8 KiB for NUL bytes.
fn read_file(path: &Path, bytes: &mut Vec<u8>) -> Read {
    bytes.clear();
    let Ok(mut file) = super::walk::open_search_file(path) else {
        return Read::Failed(0);
    };
    let prefix = file.by_ref().take(8192).read_to_end(bytes);
    if prefix.is_err() {
        return Read::Failed(bytes.len() as u64);
    }
    if bytes.contains(&0) {
        return Read::Binary(bytes.len() as u64);
    }
    let result = file
        .take(MAX_GREP_FILE - bytes.len() as u64)
        .read_to_end(bytes);
    if result.is_err() {
        return Read::Failed(bytes.len() as u64);
    }
    Read::Text(bytes.len() as u64)
}

/// A file examined by a worker thread. Matching line-mode bytes remain the exact
/// observation used for rendering; final witness publication still checks freshness.
struct Probed {
    stat: Stat,
    read: Option<Read>,
    found: Option<usize>,
    source: Vec<u8>,
}

fn probe_with_buf(
    ws: &Workspace,
    path: &Path,
    matcher: &Regex,
    multiline: bool,
    invert: bool,
    mode: OutputMode,
    scratch: &mut Vec<u8>,
) -> Probed {
    let stat = stat_file(ws, path);
    if !matches!(stat, Stat::File { .. }) {
        return Probed {
            stat,
            read: None,
            found: None,
            source: Vec::new(),
        };
    }
    let read = read_file(path, scratch);
    let found = matches!(read, Read::Text(_)).then(|| {
        if mode == OutputMode::Lines {
            usize::from(any_match(matcher, multiline, invert, scratch))
        } else {
            match_count(matcher, multiline, invert, scratch)
        }
    });
    Probed {
        stat,
        read: Some(read),
        found,
        source: if mode == OutputMode::Lines && found == Some(1) {
            std::mem::take(scratch)
        } else {
            Vec::new()
        },
    }
}

#[cfg(test)]
fn probe(
    ws: &Workspace,
    path: &Path,
    matcher: &Regex,
    multiline: bool,
    invert: bool,
    mode: OutputMode,
) -> Probed {
    probe_with_buf(ws, path, matcher, multiline, invert, mode, &mut Vec::new())
}

type ProbeMap<'a> = super::workers::OrderedMap<'a, PathBuf, Probed>;

/// Share lanes (and each lane's regex cache and scratch buffer) between all microbatches and
/// roots in this grep.
fn with_prober<R>(
    ws: &Workspace,
    workers: usize,
    matcher: Regex,
    multiline: bool,
    invert: bool,
    mode: OutputMode,
    run: impl FnOnce(Option<&mut ProbeMap<'_>>) -> R,
) -> R {
    if workers <= 1 {
        return run(None);
    }
    let mut scratch = Vec::new();
    super::workers::with_workers(
        workers.min(PREFETCH_FILES),
        move |path: PathBuf| {
            probe_with_buf(ws, &path, &matcher, multiline, invert, mode, &mut scratch)
        },
        |prepare| run(Some(prepare)),
    )
}

fn bool_default(args: &Value, key: &str, default: bool) -> Result<bool, String> {
    if args.get(key).is_none_or(Value::is_null) {
        Ok(default)
    } else {
        opt_bool(args, key)
    }
}

/// Search roots plus the scopes that were named but do not exist.
struct Scopes {
    roots: Vec<PathBuf>,
    /// One diagnostic per missing scope, with nearby-path suggestions.
    missing: Vec<String>,
}

impl Scopes {
    /// Footer rows naming every scope that was not searched; empty when all were.
    fn note(&self) -> String {
        self.missing
            .iter()
            .map(|message| format!("[scope not searched] {message}\n"))
            .collect()
    }
}

/// Literal filenames win over semicolon splitting; validate every scope before searching.
/// A missing scope among several is skipped and reported, as long as one scope exists: the
/// search of the others is still the answer the caller asked for.
fn resolve_scopes(ws: &Workspace, args: &Value, glob: Option<&Glob>) -> Result<Scopes, String> {
    let default = glob
        .and_then(|g| g.anchor.as_deref())
        // Keep primary-workspace ignore rules even when another readable root is nested in it.
        .filter(|anchor| !anchor.starts_with(ws.root()))
        .and_then(Path::to_str)
        .unwrap_or(".");
    let joined_array: Option<String> = match args.get("path") {
        Some(Value::Array(items)) => {
            let mut parts = Vec::with_capacity(items.len());
            for item in items {
                let s = item
                    .as_str()
                    .ok_or_else(|| "path array entries must be strings".to_string())?;
                parts.push(s);
            }
            Some(parts.join(";"))
        }
        _ => None,
    };
    let input = match joined_array.as_deref() {
        Some(joined) => joined,
        None => opt_str(args, "path")?.unwrap_or(default),
    };
    resolve_scope_input(ws, input, true)
}

fn resolve_scope_input(
    ws: &Workspace,
    input: &str,
    allow_multiple: bool,
) -> Result<Scopes, String> {
    // A pair of absolute roots joined by ';' (or ',') need not itself resolve under either root.
    // A readable literal still wins, and every split scope must pass resolution below.
    let inputs = if input.contains(';') && !ws.resolve_read(input).is_ok_and(|p| p.exists()) {
        if !allow_multiple {
            return Err(
                "path mode accepts one scope per call; set path to a single file or directory"
                    .into(),
            );
        }
        input.split(';').map(str::trim).collect()
    } else if input.contains(',') && !ws.resolve_read(input).is_ok_and(|p| p.exists()) {
        if !allow_multiple {
            return Err(
                "path mode accepts one scope per call; set path to a single file or directory"
                    .into(),
            );
        }
        input.split(',').map(str::trim).collect()
    } else {
        vec![input]
    };
    if inputs.len() > 64 || inputs.iter().any(|s| s.is_empty()) {
        return Err("path accepts at most 64 non-empty semicolon-separated scopes".into());
    }
    let mut paths = Vec::new();
    let mut missing = Vec::new();
    for input in inputs {
        let path = ws.resolve_read(input)?;
        // Reject symlinked directories and symlinked ancestors rather than silently widening search
        // scope; allow a direct single-file symlink whose canonical target stays inside an allowed
        // root (already verified by `ws.resolve_read`).
        let original = if Path::new(input).is_absolute() {
            PathBuf::from(input)
        } else if input == "~" || input.starts_with("~/") {
            ws.root.join(ws.expand_path_prefixes(input).as_ref())
        } else if input == "$TMPDIR"
            || input.starts_with("$TMPDIR/")
            || input == "${TMPDIR}"
            || input.starts_with("${TMPDIR}/")
        {
            path.clone()
        } else {
            ws.root.join(input)
        };
        let mut ancestor = Some(original.as_path());
        let mut is_leaf = true;
        while let Some(p) = ancestor {
            if fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink()) {
                let safe_file_leaf = is_leaf && fs::metadata(&path).is_ok_and(|m| m.is_file());
                if !safe_file_leaf {
                    return Err(format!("search scopes must not follow symlinks: {input:?}"));
                }
            }
            is_leaf = false;
            // Ancestors above an authorized root are not search scopes. They may
            // include OS aliases such as /var -> /private/var on macOS.
            if p.canonicalize()
                .is_ok_and(|canonical| ws.read_roots().any(|root| root == canonical))
            {
                break;
            }
            ancestor = p.parent();
        }
        if ws.read_roots().any(|root| {
            path.strip_prefix(root)
                .is_ok_and(|relative| relative.components().any(|part| part.as_os_str() == ".git"))
        }) {
            return Err(format!(
                "search scopes must not enter .git ({input:?}); search the workspace without that path, use `read` for a known file under it, or `bash` with `git` for repository metadata"
            ));
        }
        match fs::metadata(&path) {
            Ok(_) => paths.push(path),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                // Rust module directory fallback: `foo/bar.rs` -> `foo/bar/` when `foo/bar/mod.rs` exists.
                let mod_dir = input
                    .strip_suffix(".rs")
                    .and_then(|stem| ws.resolve_read(stem).ok())
                    .filter(|dir| {
                        fs::symlink_metadata(dir)
                            .is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink())
                            && dir.join("mod.rs").is_file()
                    });
                if let Some(dir) = mod_dir {
                    paths.push(dir);
                } else {
                    let message =
                        super::suggest::annotate(ws, io_message("searching", input, &e), &[input]);
                    missing.push(message);
                }
            }
            Err(e) => {
                let message =
                    super::suggest::annotate(ws, io_message("searching", input, &e), &[input]);
                return Err(message);
            }
        }
    }
    if paths.is_empty() {
        return Err(missing.join("\n"));
    }
    paths.sort();
    paths.dedup();
    let mut roots: Vec<PathBuf> = Vec::new();
    for path in paths {
        if !roots.iter().any(|root| path.starts_with(root)) {
            roots.push(path);
        }
    }
    Ok(Scopes { roots, missing })
}

/// Scheduling uses the same whole search scopes, including directory membership, as execution.
pub(crate) fn scheduling_scopes(
    ws: &Workspace,
    tool: &str,
    args: &Value,
) -> Result<Vec<PathBuf>, String> {
    // A filter changes the default scope only when it is an absolute local pattern.
    // Don't compile ordinary search expressions just to plan a batch.
    let filter = match tool {
        "glob" => args["pattern"].as_str(),
        "grep" if args["ast"] != true => args["glob"].as_str(),
        _ => None,
    };
    let glob = filter
        .filter(|p| {
            args["path"].is_null()
                && p.split(';').map(str::trim).any(|part| {
                    !part.is_empty() && !part.starts_with('!') && Path::new(part).is_absolute()
                })
        })
        .map(|pattern| Glob::new(ws, pattern))
        .transpose()?;
    resolve_scopes(ws, args, glob.as_ref()).map(|scopes| scopes.roots)
}

/// Where a page starts: a walk position with the matches already consumed in that file, plus
/// results still to skip. `cursor` is one string: `"N"` skips N results from the start;
/// `"consumed:skip:path"` is a `next_cursor` from an earlier page.
fn continuation(args: &Value, ws: &Workspace) -> Result<(Option<(PathBuf, usize)>, u64), String> {
    let Some(value) = args.get("cursor").filter(|v| !v.is_null()) else {
        return Ok((None, 0));
    };
    let token = value
        .as_str()
        .ok_or("cursor must be the next_cursor string from the previous page, or a number of results to skip as a string")?;
    let number = |text: &str| {
        text.parse::<u64>()
            .map_err(|_| format!("cursor {token:?} is not a next_cursor value"))
    };
    let mut parts = token.splitn(3, ':');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(skip), None, None) => Ok((None, number(skip)?)),
        (Some(consumed), Some(skip), Some(path)) if !path.is_empty() => {
            let consumed = usize::try_from(number(consumed)?)
                .map_err(|_| "cursor match count is too large")?;
            Ok((Some((ws.resolve_read(path)?, consumed)), number(skip)?))
        }
        _ => Err(format!("cursor {token:?} is not a next_cursor value")),
    }
}

fn page_footer(
    ws: &Workspace,
    next: Option<&(PathBuf, usize)>,
    remaining_skip: u64,
    coverage: &str,
) -> Result<String, String> {
    let next = next
        .map(|(path, consumed)| {
            let relative = path.strip_prefix(&ws.root).unwrap_or(path);
            let path = relative
                .to_str()
                .ok_or("cannot encode continuation for a non-UTF-8 filename; narrow the scope")?;
            Ok::<_, String>(format!("{consumed}:{remaining_skip}:{path}"))
        })
        .transpose()?;
    Ok(format_page_footer(
        next.as_deref(),
        "depth-first; resume unchanged query/workspace",
        remaining_skip,
        coverage,
    ))
}

fn format_page_footer(
    next: Option<&str>,
    order: &str,
    remaining_skip: u64,
    coverage: &str,
) -> String {
    // Repeat the traversal order only when there is a continuation to copy.
    let page = match next {
        Some(next) => serde_json::json!({"next_cursor": next, "order": order}),
        None if remaining_skip > 0 => {
            serde_json::json!({"next_cursor": null, "unused_skip": remaining_skip})
        }
        None => return format!("[coverage: {coverage}]\n"),
    };
    format!("[coverage: {coverage}]\n[page: {page}]\n")
}

/// The body of a page with no matches. When files were only partly scanned or unreadable, absence
/// is unknown beyond the scanned bytes, which a bare "no matches" would hide.
fn empty_body(partial: usize, unreadable: usize) -> String {
    if partial == 0 && unreadable == 0 {
        return "no matches\n".to_string();
    }
    "no matches in the scanned bytes; absence in unscanned content is unknown\n".into()
}

/// Skipped binary files matter only when there were some.
fn binary_note(binary: usize) -> String {
    if binary == 0 {
        String::new()
    } else {
        format!("; binary_files={binary}")
    }
}

fn expand_braces(pattern: &str, out: &mut Vec<String>) -> Result<(), String> {
    const MAX_ALTERNATIVES: usize = 64;
    let Some(open) = pattern.find('{') else {
        out.push(pattern.to_string());
        return Ok(());
    };
    let mut depth = 0usize;
    let mut close = None;
    let mut commas = Vec::new();
    for (i, c) in pattern[open..].char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    close = Some(open + i);
                    break;
                }
            }
            ',' if depth == 1 => commas.push(open + i),
            _ => {}
        }
    }
    let Some(close) = close else {
        out.push(pattern.to_string());
        return Ok(());
    };
    let (prefix, suffix) = (&pattern[..open], &pattern[close + 1..]);
    let mut start = open + 1;
    commas.push(close);
    for end in commas {
        expand_braces(&format!("{prefix}{}{suffix}", &pattern[start..end]), out)?;
        if out.len() > MAX_ALTERNATIVES {
            return Err(format!(
                "glob expands to more than {MAX_ALTERNATIVES} alternatives"
            ));
        }
        start = end + 1;
    }
    Ok(())
}

fn match_segment(pattern: &[char], name: &[char], ignore_case: bool) -> bool {
    let (mut p, mut n) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while n < name.len() {
        let step = match pattern.get(p) {
            Some('*') => {
                star = Some((p, n));
                p += 1;
                continue;
            }
            Some('?') => Some(1),
            Some('[') => match_class(&pattern[p..], name[n], ignore_case),
            Some(&c) if matches_range(name[n], c, c, ignore_case) => Some(1),
            _ => None,
        };
        match step {
            Some(used) => {
                p += used;
                n += 1;
            }
            None => match star {
                Some((sp, sn)) => {
                    p = sp + 1;
                    n = sn + 1;
                    star = Some((sp, sn + 1));
                }
                None => return false,
            },
        }
    }
    pattern[p..].iter().all(|&c| c == '*')
}

// Keep `?` and classes one character wide; don't match part of a case expansion.
fn matches_range(c: char, start: char, end: char, ignore_case: bool) -> bool {
    let range = start..=end;
    if range.contains(&c) {
        return true;
    }
    if !ignore_case {
        return false;
    }
    let mut lower = c.to_lowercase();
    let mut upper = c.to_uppercase();
    (lower.next().is_some_and(|v| range.contains(&v)) && lower.next().is_none())
        || (upper.next().is_some_and(|v| range.contains(&v)) && upper.next().is_none())
}

/// Match `[...]` at the start of `pattern` against `c`; returns the pattern
/// length consumed on a match. A malformed class matches nothing.
fn match_class(pattern: &[char], c: char, ignore_case: bool) -> Option<usize> {
    let mut i = 1;
    let negate = matches!(pattern.get(i), Some('!' | '^'));
    if negate {
        i += 1;
    }
    let mut matched = false;
    let mut first = true;
    while let Some(&current) = pattern.get(i) {
        if current == ']' && !first {
            return (matched != negate).then_some(i + 1);
        }
        first = false;
        if pattern.get(i + 1) == Some(&'-') && pattern.get(i + 2).is_some_and(|&e| e != ']') {
            matched |= matches_range(c, current, pattern[i + 2], ignore_case);
            i += 3;
        } else {
            matched |= matches_range(c, current, current, ignore_case);
            i += 1;
        }
    }
    None
}

/// Matches path segments against pattern segments in O(pattern × path): `reach[i]` says the
/// pattern prefix seen so far can end before path segment `i`. Recursing over every `**` skip
/// was exponential in the number of `**` segments on a failing match.
fn match_segments(pattern: &[Vec<char>], path: &[Vec<char>], ignore_case: bool) -> bool {
    let mut reach = vec![false; path.len() + 1];
    reach[0] = true;
    for segment in pattern {
        let mut next = vec![false; path.len() + 1];
        if segment.iter().eq(['*', '*'].iter()) {
            // `**` consumes zero or more whole segments.
            let mut reachable = false;
            for (slot, &here) in next.iter_mut().zip(&reach) {
                reachable |= here;
                *slot = reachable;
            }
        } else {
            for (i, name) in path.iter().enumerate() {
                if reach[i] && match_segment(segment, name, ignore_case) {
                    next[i + 1] = true;
                }
            }
        }
        if !next.contains(&true) {
            return false;
        }
        reach = next;
    }
    reach[path.len()]
}

/// Compiled glob: positive brace alternatives and optional `!` exclusion patterns.
struct Glob {
    alternatives: Vec<Vec<Vec<char>>>,
    excludes: Vec<Vec<Vec<char>>>,
    /// Absolute patterns remain bound to this readable root across all explicit search scopes.
    anchor: Option<PathBuf>,
    /// Common literal directory prefix; an empty prefix leaves the walk unpruned.
    prefix: PathBuf,
    ignore_case: bool,
}

impl Glob {
    fn new(ws: &Workspace, pattern: &str) -> Result<Glob, String> {
        if pattern.trim_start().starts_with('!') || pattern.contains(';') {
            return Self::new_filtered(ws, pattern);
        }
        Self::new_single(ws, pattern)
    }

    fn common_prefix(a: &Path, b: &Path) -> PathBuf {
        let mut common = PathBuf::new();
        for (ca, cb) in a.components().zip(b.components()) {
            if ca == cb {
                common.push(ca.as_os_str());
            } else {
                break;
            }
        }
        common
    }

    fn new_filtered(ws: &Workspace, pattern: &str) -> Result<Glob, String> {
        if pattern.len() > MAX_PATTERN {
            return Err(format!("glob pattern must be 1..={MAX_PATTERN} bytes"));
        }
        let mut positives = Vec::new();
        let mut negatives = Vec::new();
        for part in pattern.split(';') {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            if let Some(neg) = part.strip_prefix('!') {
                let neg = neg.trim();
                if neg.is_empty() {
                    return Err("glob exclusion after `!` must not be empty".into());
                }
                negatives.push(neg);
            } else {
                positives.push(part);
            }
        }
        if positives.is_empty() && negatives.is_empty() {
            return Err(format!("glob pattern must be 1..={MAX_PATTERN} bytes"));
        }
        let mut combined = if positives.is_empty() {
            Self::new_single(ws, "**")?
        } else {
            let mut first = Self::new_single(ws, positives[0])?;
            for extra in &positives[1..] {
                let next = Self::new_single(ws, extra)?;
                if first.anchor != next.anchor {
                    return Err("glob alternatives must share a workspace root".into());
                }
                first.alternatives.extend(next.alternatives);
                first.prefix = Self::common_prefix(&first.prefix, &next.prefix);
            }
            first
        };
        for neg in negatives {
            let ex = Self::new_single(ws, neg)?;
            if ex.anchor.is_some() && ex.anchor != combined.anchor {
                return Err("glob exclusion must share the workspace root of its pattern".into());
            }
            combined.excludes.extend(ex.alternatives);
        }
        if combined.alternatives.len() + combined.excludes.len() > 64 {
            return Err("glob expands to too many patterns (limit 64)".into());
        }
        Ok(combined)
    }

    fn new_single(ws: &Workspace, pattern: &str) -> Result<Glob, String> {
        let path = Path::new(pattern);
        let trailing_separator = pattern.ends_with(std::path::is_separator);
        #[cfg(windows)]
        let windows_path = path.is_absolute().then(|| extended_glob_path(pattern));
        #[cfg(windows)]
        let path = windows_path.as_deref().map_or(path, Path::new);
        let (anchor, suffix) = if path.is_absolute() {
            // Compare the caller's literal root prefix, never canonicalize a wildcard (or
            // erase `..` / follow a symlink). Windows stores canonical roots in extended form.
            let root = ws
                .root_containing(path)
                .ok_or("absolute glob pattern is outside the workspace roots")?;
            let suffix = path
                .strip_prefix(root)
                .expect("containing root")
                .to_str()
                .ok_or("glob pattern is not UTF-8")?;
            (Some(root.to_path_buf()), suffix)
        } else {
            (None, pattern)
        };
        if suffix.len() > MAX_PATTERN
            || suffix.is_empty() && !(anchor.is_some() && trailing_separator)
        {
            return Err(format!("glob pattern must be 1..={MAX_PATTERN} bytes"));
        }
        // Glob syntax uses slash-separated segments; preserve literal backslashes on Unix.
        let mut pattern = native_pattern(suffix);
        if trailing_separator && !pattern.ends_with('/') {
            let ending = if pattern.is_empty() { "**" } else { "/" };
            pattern.to_mut().push_str(ending);
        }
        let mut expanded = Vec::new();
        expand_braces(&pattern, &mut expanded)?;
        let mut alternatives = Vec::new();
        for mut alt in expanded {
            if Path::new(&alt).has_root()
                || matches!(
                    Path::new(&alt).components().next(),
                    Some(std::path::Component::Prefix(_))
                )
            {
                return Err("absolute glob alternatives must share a workspace root prefix".into());
            }
            while let Some(rest) = alt.strip_prefix("./") {
                alt = rest.to_string();
            }
            if alt.split('/').any(|segment| segment == "..") {
                return Err("glob patterns must not contain '..'".to_string());
            }
            if alt.ends_with('/') {
                alt.push_str("**");
            }
            if anchor.is_none() && !alt.contains('/') {
                alt = format!("**/{alt}");
            }
            let mut segments: Vec<Vec<char>> = Vec::new();
            for segment in alt.split('/').filter(|s| !s.is_empty()) {
                let chars: Vec<char> = segment.chars().collect();
                // Adjacent `**` segments are equivalent to one.
                if chars == ['*', '*'] && segments.last().is_some_and(|l| l == &chars) {
                    continue;
                }
                segments.push(chars);
            }
            alternatives.push(segments);
        }
        let mut common = alternatives[0][..alternatives[0].len().saturating_sub(1)]
            .iter()
            .take_while(|segment| !segment.iter().any(|c| matches!(c, '*' | '?' | '[')))
            .cloned()
            .collect::<Vec<_>>();
        for alternative in &alternatives[1..] {
            let shared = common
                .iter()
                .zip(alternative)
                .take_while(|(a, b)| a == b)
                .count();
            common.truncate(shared.min(alternative.len().saturating_sub(1)));
        }
        let prefix = common
            .iter()
            .map(|segment| segment.iter().collect::<String>())
            .collect();
        Ok(Glob {
            alternatives,
            excludes: Vec::new(),
            anchor,
            prefix,
            ignore_case: false,
        })
    }

    fn grep_filter(ws: &Workspace, args: &Value) -> Result<Option<Self>, String> {
        opt_str(args, "glob")?
            .map(|pattern| Self::new(ws, pattern))
            .transpose()
    }

    fn pattern_root<'a>(&'a self, ws: &'a Workspace, scope: &Path) -> &'a Path {
        self.anchor
            .as_deref()
            .unwrap_or_else(|| ws.root_containing(scope).unwrap_or(ws.root()))
    }

    fn matches_path(&self, path: &Path, root: &Path) -> bool {
        path.strip_prefix(root)
            .ok()
            .is_some_and(|relative| self.matches(&native_pattern(&relative.to_string_lossy())))
    }

    fn matches(&self, relative: &str) -> bool {
        let path: Vec<Vec<char>> = relative.split('/').map(|s| s.chars().collect()).collect();
        self.alternatives
            .iter()
            .any(|alt| match_segments(alt, &path, self.ignore_case))
            && !self
                .excludes
                .iter()
                .any(|ex| match_segments(ex, &path, self.ignore_case))
    }
}

/// Filename conventions shared by bounded discovery previews; not proof of test ownership.
pub(in crate::tools) fn conventional_test(path: &std::path::Path) -> bool {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    path.components().any(|part| {
        matches!(
            part.as_os_str().to_str(),
            Some("test" | "tests" | "spec" | "specs")
        )
    }) || stem
        .split(['_', '-', '.'])
        .any(|part| matches!(part, "test" | "tests" | "spec" | "specs"))
        || stem.ends_with("Test")
        || stem.ends_with("Tests")
}

#[cfg(windows)]
fn extended_glob_path(pattern: &str) -> String {
    use std::path::{Component, Prefix};
    let pattern = pattern.replace('/', "\\");
    match Path::new(&pattern).components().next() {
        Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)) => {
            format!(r"\\?\{pattern}")
        }
        Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::UNC(_, _)) => {
            format!(r"\\?\UNC\{}", &pattern[2..])
        }
        _ => pattern,
    }
}

fn native_pattern(input: &str) -> std::borrow::Cow<'_, str> {
    if cfg!(windows) && input.contains('\\') {
        input.replace('\\', "/").into()
    } else {
        input.into()
    }
}

pub(in crate::tools) fn glob_tool(ws: &Workspace, args: &Value) -> Result<String, String> {
    let pattern = req_str(args, "pattern")?;
    let mut glob = Glob::new(ws, pattern)?;
    glob.ignore_case = opt_bool(args, "ignore_case")?;
    if glob.ignore_case {
        // A literal prefix can prune a differently cased directory before matching.
        glob.prefix.clear();
    }
    let entry_type = match opt_str(args, "type")? {
        None | Some("file") => "file",
        Some("dir") => "dir",
        Some("all") => "all",
        Some(other) => {
            return Err(format!(
                "type must be \"file\", \"dir\" or \"all\", not {other:?}"
            ));
        }
    };
    let sort = match opt_str(args, "sort")? {
        None | Some("name") => "name",
        Some("mtime") => "mtime",
        Some(other) => {
            return Err(format!("sort must be \"name\" or \"mtime\", not {other:?}"));
        }
    };
    let Scopes { roots, missing } = resolve_scopes(ws, args, Some(&glob))?;
    let unsearched = Scopes {
        roots: Vec::new(),
        missing,
    }
    .note();
    let (resume, mut skip) = continuation(args, ws)?;
    if resume.as_ref().is_some_and(|(_, consumed)| *consumed != 0) {
        return Err("a glob cursor never has consumed matches; copy next_cursor unchanged".into());
    }
    if sort == "mtime" && resume.is_some() {
        return Err(
            "glob with sort=\"mtime\" pages with a numeric cursor (\"N\"), not a path cursor"
                .into(),
        );
    }
    let limit = opt_u64(args, "limit")?.unwrap_or(MAX_LIST as u64);
    if limit == 0 || limit > MAX_LIST as u64 {
        return Err(format!("limit must be 1..={MAX_LIST}"));
    }
    let preview = opt_bool(args, "preview")?;
    let mut preview_paths = Vec::new();
    let unpaged = skip == 0 && resume.is_none();
    let hidden = bool_default(args, "hidden", true)?;
    let gitignore = bool_default(args, "gitignore", true)?;
    let mut walk = SearchWalk::new(ws, hidden, gitignore, resume.map(|(p, _)| p));
    let mut text = String::new();
    let mut count = 0;
    let mut next = None;
    let mut unrepresentable = 0;
    let mut mtime_cursor: Option<String> = None;
    if sort == "mtime" {
        let mut matched: Vec<(std::time::SystemTime, PathBuf, bool)> = Vec::new();
        for root in roots {
            let pattern_root = glob.pattern_root(ws, &root);
            if entry_type == "file" {
                walk.run_with_prefix(&root, &pattern_root.join(&glob.prefix), &mut |path| {
                    if path.to_str().is_none() {
                        unrepresentable += 1;
                        return true;
                    }
                    if glob.matches_path(path, pattern_root) {
                        let mtime = fs::metadata(path)
                            .and_then(|m| m.modified())
                            .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
                        matched.push((mtime, path.to_path_buf(), false));
                    }
                    true
                });
            } else {
                walk.run_entries(&root, pattern_root, &mut |path, directory| {
                    if (entry_type == "dir" && !directory) || (entry_type == "file" && directory) {
                        return true;
                    }
                    if path.to_str().is_none() {
                        unrepresentable += 1;
                        return true;
                    }
                    if glob.matches_path(path, pattern_root) {
                        let mtime = fs::metadata(path)
                            .and_then(|m| m.modified())
                            .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
                        matched.push((mtime, path.to_path_buf(), directory));
                    }
                    true
                });
            }
            if walk.next.is_some() {
                break;
            }
        }
        let skip_n = usize::try_from(skip).unwrap_or(usize::MAX);
        skip = skip.saturating_sub(matched.len() as u64);
        // Keep the lookahead row for the cursor, but do not sort skipped or later matches.
        type MtimeEntry = (std::time::SystemTime, PathBuf, bool);
        let compare = |a: &MtimeEntry, b: &MtimeEntry| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1));
        let start = skip_n.min(matched.len());
        if start != 0 && start < matched.len() {
            matched.select_nth_unstable_by(start, compare);
        }
        let window = &mut matched[start..];
        let end = (limit as usize + 1).min(window.len());
        if end < window.len() {
            window.select_nth_unstable_by(end, compare);
        }
        window[..end].sort_unstable_by(compare);
        for (offset, (_, path, directory)) in window[..end].iter().enumerate() {
            let idx = start + offset;
            let mut rel = ws.rel(path);
            if *directory {
                rel.push('/');
            }
            let row = format!("{rel}\n");
            if count == limit || text.len() + row.len() > MAX_GREP_OUTPUT {
                mtime_cursor = Some(idx.to_string());
                break;
            }
            text.push_str(&row);
            if preview && !*directory && preview_paths.len() < 16 {
                preview_paths.push(ws.rel(path));
            }
            count += 1;
        }
    } else if entry_type == "file" {
        for root in roots {
            let pattern_root = glob.pattern_root(ws, &root);
            walk.run_with_prefix(&root, &pattern_root.join(&glob.prefix), &mut |path| {
                if path.to_str().is_none() {
                    unrepresentable += 1;
                    return true;
                }
                if !glob.matches_path(path, pattern_root) {
                    return true;
                }
                if skip > 0 {
                    skip -= 1;
                    return true;
                }
                let row = format!("{}\n", ws.rel(path));
                if count == limit || text.len() + row.len() > MAX_GREP_OUTPUT {
                    next = Some((path.to_path_buf(), 0));
                    return false;
                }
                text.push_str(&row);
                if preview && preview_paths.len() < 16 {
                    preview_paths.push(ws.rel(path));
                }
                count += 1;
                true
            });
            if next.is_some() || walk.next.is_some() {
                break;
            }
        }
        next = next.or_else(|| walk.next.clone().map(|p| (p, 0)));
    } else {
        for root in roots {
            let pattern_root = glob.pattern_root(ws, &root);
            walk.run_entries(&root, pattern_root, &mut |path, directory| {
                if entry_type == "dir" && !directory {
                    return true;
                }
                if path.to_str().is_none() {
                    unrepresentable += 1;
                    return true;
                }
                if !glob.matches_path(path, pattern_root) {
                    return true;
                }
                if skip > 0 {
                    skip -= 1;
                    return true;
                }
                let mut rel = ws.rel(path);
                if directory {
                    rel.push('/');
                }
                let row = format!("{rel}\n");
                if count == limit || text.len() + row.len() > MAX_GREP_OUTPUT {
                    next = Some((path.to_path_buf(), 0));
                    return false;
                }
                text.push_str(&row);
                if preview && !directory && preview_paths.len() < 16 {
                    preview_paths.push(ws.rel(path));
                }
                count += 1;
                true
            });
            if next.is_some() || walk.next.is_some() {
                break;
            }
        }
        next = next.or_else(|| walk.next.clone().map(|p| (p, 0)));
    }
    let mut coverage = if unrepresentable == 0 {
        format!("results={count}; {}", walk.coverage())
    } else {
        format!(
            "results={count}; non_utf8_filenames_excluded={unrepresentable}; {}",
            walk.coverage()
        )
    };
    if count == 0 && unpaged && gitignore && !glob.prefix.as_os_str().is_empty() {
        coverage.push_str(&format!(
            "; ignored_hint={prefix} may be excluded by ignore rules or policy; read it explicitly or set path={prefix}. Empty does not prove absence",
            prefix = serde_json::json!(glob.prefix.to_string_lossy())
        ));
    }
    if count == 0 && pattern.contains(char::is_whitespace) {
        coverage.push_str("; pattern_hint=whitespace is literal; use {a,b} for alternatives");
    }
    let footer = if sort == "mtime" && !walk.is_complete() {
        coverage.push_str("; partial mtime ranking: omitted entries may rank higher; narrow path and restart without a cursor");
        format_page_footer(None, "", 0, &coverage)
    } else if let Some(cursor) = mtime_cursor.as_deref() {
        format_page_footer(Some(cursor), "mtime descending", skip, &coverage)
    } else {
        page_footer(ws, next.as_ref(), skip, &coverage)?
    };
    let mut page = text;
    if page.is_empty() {
        page.push_str("no matches\n");
    }
    page.push_str(&footer);
    if preview {
        // Reserve the first bounded excerpt for a conventionally named test when one is
        // already on this page. Keep the sorted path listing and the 16-candidate cap intact.
        if let Some(index) = preview_paths.iter().position(|path| {
            let path = std::path::Path::new(path);
            ast_grep_language::SupportLang::from_path(path).is_some() && conventional_test(path)
        }) {
            preview_paths[..=index].rotate_right(1);
        }
        let hits: Vec<_> = preview_paths
            .iter()
            .map(|path| (path.as_str(), 1, 40, ""))
            .collect();
        // Budget before recording witnesses: never clip an already witnessed excerpt.
        let excerpts = crate::tools::code::navigation::source_section(
            ws,
            &hits,
            MAX_GREP_OUTPUT.saturating_sub(page.len()),
        );
        page.push_str(&excerpts);
    }
    page.push_str(&unsearched);
    Ok(page)
}

/// Restore only source previews admitted by this glob's original scope and pattern.
pub(in crate::tools) fn glob_source_targets(
    ws: &Workspace,
    args: &Value,
    text: &str,
) -> Vec<String> {
    if args["preview"] != true {
        return Vec::new();
    }
    let Ok(glob) = req_str(args, "pattern").and_then(|p| Glob::new(ws, p)) else {
        return Vec::new();
    };
    preview::source_targets(ws, args, Some(&glob), text)
}

fn automatic_numbered_excerpt(args: &Value) -> bool {
    args["preview"].is_null()
        && args["context"].is_null()
        && args["cursor"].is_null()
        && args["invert"] != true
        && args["multiline"] != true
        && args["ast"] != true
        && args["focus_line"].is_null()
}

/// Restore only fresh numbered grep previews, constrained to the original scope and glob.
pub(in crate::tools) fn grep_source_targets(
    ws: &Workspace,
    args: &Value,
    text: &str,
) -> Vec<String> {
    if OutputMode::parse(args) != Ok(OutputMode::Lines)
        || (args["preview"] != true
            && args["focus_line"].is_null()
            && !automatic_numbered_excerpt(args))
    {
        return Vec::new();
    }
    let Ok(glob) = Glob::grep_filter(ws, args) else {
        return Vec::new();
    };
    preview::source_targets(ws, args, glob.as_ref(), text)
}

/// Lead of a pattern that failed to parse; `grep_tool` then searches it as literal text.
const REGEX_SYNTAX_ERROR: &str = "invalid or unsupported Rust regex";

/// Compile once for bounded byte matching, on lines or whole files.
/// `literal` escapes all metacharacters. Anchors work at line boundaries;
/// regex compile memory and per-call input work are bounded separately.
fn build_matcher(
    pattern: &str,
    fixed_string: bool,
    ignore_case: bool,
    word: bool,
) -> Result<Regex, String> {
    let base = if fixed_string {
        regex::escape(pattern)
    } else {
        pattern.to_owned()
    };
    let source = if word {
        format!(r"\b(?:{base})\b")
    } else {
        base
    };
    RegexBuilder::new(&source)
        .case_insensitive(ignore_case)
        .multi_line(true)
        .size_limit(REGEX_SIZE_LIMIT)
        .dfa_size_limit(REGEX_DFA_LIMIT)
        .build()
        .map_err(|e| match e {
            regex::Error::Syntax(_) => format!("{REGEX_SYNTAX_ERROR}: {e}\nLookaround and backreferences are unsupported; simplify the pattern or use `literal: true`."),
            _ => format!("regex is too large to compile within the search budget: {e}\nNarrow the pattern or use `literal: true`."),
        })
}

fn trim_eol(line: &[u8]) -> &[u8] {
    let line = line.strip_suffix(b"\n").unwrap_or(line);
    line.strip_suffix(b"\r").unwrap_or(line)
}

struct FormattedRow {
    text: String,
    complete: bool,
}

/// One output row: `path:N:text` for a match, `path-N-text` for context.
/// The text is bounded to [`MAX_GREP_LINE`] characters.
fn format_row(rel: &str, number: usize, sep: char, lead: &str, line: &[u8]) -> FormattedRow {
    let head = &line[..line.len().min(MAX_GREP_LINE * 4)];
    let text = String::from_utf8_lossy(head);
    let (shown, cut) = match text.char_indices().nth(MAX_GREP_LINE) {
        Some((at, _)) => (&text[..at], true),
        None => (&text[..], head.len() < line.len()),
    };
    FormattedRow {
        text: format!(
            "{rel}{sep}{number}{sep}{lead}{shown}{}\n",
            if cut { " …[truncated]" } else { "" }
        ),
        complete: lead.is_empty() && !cut && std::str::from_utf8(line).is_ok(),
    }
}

fn format_source_row(rel: &str, number: usize, sep: char, raw: &[u8]) -> FormattedRow {
    let mut row = format_row(rel, number, sep, "", trim_eol(raw));
    // Rendering removes bare terminal CR too; edit normalization removes only CRLF.
    row.complete &= !raw.ends_with(b"\r");
    row
}

struct CompleteRow {
    number: usize,
    end: usize,
}

struct GrepFile {
    path: PathBuf,
    source: Option<String>,
    rows: Vec<CompleteRow>,
    header: Option<(usize, usize)>,
}

struct PageMatch {
    file: usize,
    number: usize,
    consumed: usize,
    start: usize,
    end: usize,
}

/// A compact row we can replace after the page and its cursor are fixed.
struct RowUpgrade {
    start: usize,
    end: usize,
    number: usize,
    full: String,
}

/// A paginated page whose edit witnesses and excerpts are not published yet. A page the caller
/// discards must leave no trace: the model may only edit rows it was actually shown.
struct FinishedPage {
    state: GrepState,
    footer: String,
    replacement: Option<(String, RowUpgrade)>,
    /// Pagination or context rows were cut to fit the page.
    truncated: bool,
}

impl FinishedPage {
    /// Upper bound of the published page before `trailing` notes and optional excerpts.
    fn len(&self) -> usize {
        self.state.out.len()
            + self.footer.len()
            + self.replacement.as_ref().map_or(0, |(header, row)| {
                header.len() + row.full.len() - (row.end - row.start)
            })
            + GREP_WITNESS_WARNING.len()
            + if self.state.preview {
                preview::RESERVE
            } else {
                0
            }
    }

    /// Records edit witnesses for exactly the rows this page shows and renders it, with
    /// `trailing` notes last. Also returns the file holding the focused line.
    fn publish(self, ws: &Workspace, trailing: &str) -> (String, Option<GrepFile>) {
        let Self {
            mut state,
            footer,
            replacement,
            ..
        } = self;
        let returned_body = state.out.len();
        if state.out.is_empty() {
            state
                .out
                .push_str(&empty_body(state.oversized, state.unreadable));
        }
        let mut witness_failed = false;
        for file in &state.files {
            let Some(source) = &file.source else { continue };
            let mut numbers: Vec<_> = file
                .rows
                .iter()
                .filter(|row| row.end <= returned_body)
                .map(|row| row.number)
                .collect();
            if numbers.is_empty() {
                continue;
            }
            numbers.sort_unstable();
            numbers.dedup();
            let mut ranges: Vec<(usize, usize)> = Vec::new();
            for number in numbers {
                if let Some(last) = ranges.last_mut().filter(|last| number == last.1 + 1) {
                    last.1 = number;
                } else {
                    ranges.push((number, number));
                }
            }
            if ws
                .record_search_witnesses(&file.path, source, &ranges)
                .is_err()
            {
                witness_failed = true;
            }
        }
        if let Some((header, row)) = replacement {
            state.out.replace_range(row.start..row.end, &row.full);
            state.out.insert_str(0, &header);
        }
        let returned_body = state.out.len();
        if witness_failed {
            state.out.push_str(GREP_WITNESS_WARNING);
        }
        state.out.push_str(&footer);
        if state.preview {
            let excerpts =
                preview::render(ws, &state.files, &state.out, returned_body, trailing.len());
            state.out.push_str(&excerpts);
        }
        state.out.push_str(trailing);
        let focused = state.focus_line.and_then(|line| {
            state
                .page_matches
                .iter()
                .find(|m| m.number == line)
                .map(|m| state.files.swap_remove(m.file))
        });
        (state.out, focused)
    }
}

/// What became of one match: shown on the page, held back (skipped or past its file's cap), or
/// the page must stop and resume at it.
enum Emitted {
    Shown,
    Hidden,
    Stop,
}

struct GrepState {
    single_scope: Option<PathBuf>,
    upgrade: Option<RowUpgrade>,
    matcher: Regex,
    multiline: bool,
    invert: bool,
    context: usize,
    max_matches: usize,
    out: String,
    matches: usize,
    skip: u64,
    resume: Option<(PathBuf, usize)>,
    next: Option<(PathBuf, usize)>,
    scanned: usize,
    unreadable: usize,
    oversized: usize,
    binary: usize,
    bytes: u64,
    /// Search reads, including speculative files not emitted. Excludes witness validation.
    #[cfg(test)]
    read_bytes: u64,
    context_capped: usize,
    line_starts: Vec<usize>,
    files: Vec<GrepFile>,
    file_matches: HashMap<PathBuf, usize>,
    matched_files: HashSet<PathBuf>,
    page_matches: Vec<PageMatch>,
    row_ends: Vec<usize>,
    blocked_row: bool,
    /// Why this page stopped before the scan ended; named in the footer when a continuation exists.
    cap: Option<String>,
    /// The most matching lines one file may add to this page; unbounded when limit is explicit.
    per_file: usize,
    /// Files whose matches were held back by `per_file`, in walk order (one entry per file).
    capped_files: Vec<PathBuf>,
    mode: OutputMode,
    /// Summary modes: matching files counted on this page, and the listed `(path, matches)` rows.
    summary_files: usize,
    summary_rows: Vec<(PathBuf, usize)>,
    preview: bool,
    focus_line: Option<usize>,
}

impl GrepState {
    /// Explicit rendering caps take precedence; otherwise continuation came from admission
    /// of the next file's byte reservation or from the shared walker.
    fn continuation_cap(&self) -> &str {
        match self.cap.as_deref() {
            Some(cap) => cap,
            None if self.bytes + MAX_GREP_FILE > MAX_GREP_BYTES => "byte limit of 64 MiB",
            None => "walk limit",
        }
    }

    fn match_row(&self, rel: &str, number: usize, raw: &[u8]) -> FormattedRow {
        let line = trim_eol(raw);
        match self.matcher.find(line) {
            Some(found) if found.start() >= MAX_GREP_LINE => {
                let mut start = found.start() - MAX_GREP_LINE / 3;
                while start < line.len() && (line[start] & 0xC0) == 0x80 {
                    start += 1;
                }
                format_row(
                    rel,
                    number,
                    ':',
                    &format!("…[{start} bytes skipped] "),
                    &line[start..],
                )
            }
            _ => format_source_row(rel, number, ':', raw),
        }
    }

    /// A match and its preceding context are committed together. Never advance
    /// the result cursor until the matching row itself is visible. A match that is
    /// held back (skipped, or past its file's cap) is `Hidden`: the walk goes on.
    fn emit(
        &mut self,
        path: &Path,
        number: usize,
        consumed: usize,
        matched: &str,
        before: &str,
    ) -> Emitted {
        if self.skip > 0 {
            self.skip -= 1;
            return Emitted::Hidden;
        }
        let file_count = self.file_matches.get(path).copied().unwrap_or(0);
        if file_count >= self.per_file {
            if self.capped_files.last().map(PathBuf::as_path) != Some(path) {
                self.capped_files.push(path.to_path_buf());
            }
            return Emitted::Hidden;
        }
        if self.matches >= self.max_matches
            || self.out.len() + matched.len() > MAX_GREP_OUTPUT
            || (!self.out.is_empty()
                && self.out.len() + before.len() + matched.len() > MAX_GREP_OUTPUT)
        {
            self.blocked_row = self.out.is_empty() && matched.len() > MAX_GREP_OUTPUT;
            self.cap = Some(if self.matches >= self.max_matches {
                format!("match limit of {}", self.max_matches)
            } else {
                "output size limit of 48 KiB".to_string()
            });
            self.next = Some((path.to_path_buf(), consumed));
            return Emitted::Stop;
        }
        *self.file_matches.entry(path.to_path_buf()).or_default() += 1;
        self.matched_files.insert(path.to_path_buf());
        let start = self.out.len();
        if self.out.len() + before.len() + matched.len() <= MAX_GREP_OUTPUT {
            self.out.push_str(before);
        } else {
            self.context_capped += 1;
        }
        self.out.push_str(matched);
        self.matches += 1;
        self.page_matches.push(PageMatch {
            file: self.files.len(),
            number,
            consumed,
            start,
            end: self.out.len(),
        });
        self.row_ends.push(self.out.len());
        Emitted::Shown
    }

    /// True for a file the resumed page already covered: it does nothing, not even count.
    fn before_resume(&self, path: &Path) -> bool {
        self.resume
            .as_ref()
            .is_some_and(|(p, _)| path < p.as_path())
    }

    /// Matches of `path` already consumed by the previous page.
    fn consumed_for(&self, path: &Path) -> usize {
        self.resume
            .as_ref()
            .filter(|(p, _)| p == path)
            .map_or(0, |(_, n)| *n)
    }

    /// Apply the outcome of looking at `path` and say whether its content is to be read. Unreadable
    /// and non-regular files are settled here; a file that would pass the byte budget ends the page.
    fn admit(&mut self, path: &Path, stat: &Stat) -> Option<bool> {
        match stat {
            Stat::Unreadable => {
                self.unreadable += 1;
                None
            }
            Stat::NotFile => None,
            Stat::File { partial } => {
                if self.bytes + MAX_GREP_FILE > MAX_GREP_BYTES {
                    self.next = Some((path.to_path_buf(), self.consumed_for(path)));
                    return None;
                }
                Some(*partial)
            }
        }
    }

    /// Search one file in walk order. `probed` is the worker-thread result for the same file when
    /// the batch ran in parallel; the page accounting is identical either way.
    fn search_file(
        &mut self,
        ws: &Workspace,
        path: &Path,
        bytes: &mut Vec<u8>,
        probed: Option<Probed>,
    ) {
        if self.before_resume(path) {
            return;
        }
        let (stat, read, found) = match probed {
            Some(probed) => {
                *bytes = probed.source;
                (probed.stat, probed.read, probed.found)
            }
            None => (stat_file(ws, path), None, None),
        };
        let Some(partial) = self.admit(path, &stat) else {
            return;
        };
        // Probes own the observation: never reopen matching files to render a different revision.
        let read = read.unwrap_or_else(|| {
            let read = read_file(path, bytes);
            #[cfg(test)]
            {
                self.read_bytes += match &read {
                    Read::Failed(n) | Read::Binary(n) | Read::Text(n) => *n,
                };
            }
            read
        });
        self.absorb(ws, path, partial, read, found, bytes);
    }

    /// Search a batch in walk order, probing it on worker threads when it is large enough to pay
    /// for them. Only reading and matching run concurrently; everything that decides the page
    /// (budgets, skips, caps, cursors, output order) stays sequential.
    fn search_batch(
        &mut self,
        ws: &Workspace,
        batch: &mut Vec<PathBuf>,
        bytes: &mut Vec<u8>,
        mut prepare: Option<&mut ProbeMap<'_>>,
    ) -> Option<usize> {
        let paths = std::mem::take(batch);
        let parallel = prepare.is_some() && paths.len() >= PARALLEL_MIN_FILES;
        let mut index = 0;
        while index < paths.len() {
            // Reserve a full read per admitted file, even if it grows after stat.
            // Settle this microbatch before reserving more. Discarded probes at an
            // output stop are thus bounded by the same remaining search budget.
            let slots = ((MAX_GREP_BYTES - self.bytes) / MAX_GREP_FILE) as usize;
            let count = if parallel {
                slots.min(PREFETCH_FILES)
            } else {
                0
            }
            .min(paths.len() - index);
            let probes = if let Some(prepare) = prepare.as_deref_mut().filter(|_| count > 1) {
                prepare(&paths[index..index + count])
                    .into_iter()
                    .map(Some)
                    .collect::<Vec<_>>()
            } else {
                vec![None]
            };
            #[cfg(test)]
            for probe in probes.iter().flatten() {
                self.read_bytes += match &probe.read {
                    Some(Read::Failed(n) | Read::Binary(n) | Read::Text(n)) => *n,
                    None => 0,
                };
            }
            for probed in probes {
                self.search_file(ws, &paths[index], bytes, probed);
                index += 1;
                if self.next.is_some() {
                    return Some(index - 1);
                }
            }
        }
        None
    }

    /// Account for a file's content (`bytes`) and, when it can contribute, search it.
    /// `found` is the match count a worker already computed: any matches (`lines`) or the total.
    fn absorb(
        &mut self,
        ws: &Workspace,
        path: &Path,
        partial: bool,
        read: Read,
        found: Option<usize>,
        bytes: &mut Vec<u8>,
    ) {
        match read {
            Read::Failed(read) => {
                self.bytes += read;
                self.unreadable += 1;
                return;
            }
            Read::Binary(read) => {
                self.bytes += read;
                self.binary += 1;
                return;
            }
            Read::Text(read) => self.bytes += read,
        }
        if partial {
            self.oversized += 1;
        }
        self.scanned += 1;
        if self.mode != OutputMode::Lines {
            let count = found
                .unwrap_or_else(|| match_count(&self.matcher, self.multiline, self.invert, bytes));
            self.summarize(ws, path, count);
            return;
        }
        if found == Some(0) {
            return;
        }
        let consumed = self.consumed_for(path);
        let rel = ws.rel(path);
        let start = self.out.len();
        let match_start = self.page_matches.len();
        let row_start = self.row_ends.len();
        let mut rows = Vec::new();
        if self.multiline {
            self.search_multiline(path, &rel, bytes, consumed, &mut rows);
        } else {
            self.search_lines(path, &rel, bytes, consumed, &mut rows);
        }
        if self.out.len() > start {
            let mut header_span = None;
            // Move the exact read snapshot, never reconstruct it from rendered rows.
            let focus_matched = self.focus_line.is_some_and(|line| {
                self.page_matches[match_start..]
                    .iter()
                    .any(|m| m.number == line)
            });
            let source = if rows.is_empty() && self.upgrade.is_none() && !focus_matched {
                None
            } else {
                String::from_utf8(std::mem::take(bytes)).ok()
            };
            if let Some(source) = &source
                && !rows.is_empty()
            {
                let normalized = crate::tools::edit::hashline::normalize(source);
                let header = format!(
                    "[{}#{}]\n",
                    rel,
                    crate::tools::edit::hashline::tag_of(&normalized)
                );
                self.out.insert_str(start, &header);
                header_span = Some((start, start + header.len()));
                for matched in &mut self.page_matches[match_start..] {
                    matched.start += header.len();
                    matched.end += header.len();
                }
                for end in &mut self.row_ends[row_start..] {
                    *end += header.len();
                }
                for row in &mut rows {
                    row.end += header.len();
                }
                if let Some(upgrade) = &mut self.upgrade {
                    upgrade.start += header.len();
                    upgrade.end += header.len();
                }
            }
            self.files.push(GrepFile {
                path: path.to_path_buf(),
                source,
                rows,
                header: header_span,
            });
        }
    }

    /// Count one file's matches for a summary page. `skip` and the page limits count files.
    fn summarize(&mut self, ws: &Workspace, path: &Path, count: usize) {
        if count == 0 {
            return;
        }
        if self.skip > 0 {
            self.skip -= 1;
            return;
        }
        if self.mode == OutputMode::Files {
            let row = format!(
                "{} ({count} {})\n",
                ws.rel(path),
                if count == 1 { "match" } else { "matches" }
            );
            let full = self.summary_rows.len() >= self.max_matches;
            if full || self.out.len() + row.len() > MAX_GREP_OUTPUT {
                self.cap = Some(if full {
                    format!("file limit of {}", self.max_matches)
                } else {
                    "output size limit of 48 KiB".to_string()
                });
                self.next = Some((path.to_path_buf(), 0));
                return;
            }
            self.out.push_str(&row);
            self.row_ends.push(self.out.len());
            self.summary_rows.push((path.to_path_buf(), count));
        }
        self.summary_files += 1;
        self.matches += count;
    }

    /// Footer for summary modes: the same coverage, cap and continuation semantics as `lines`,
    /// with files and matches counted instead of rows shown.
    fn finish_summary(
        mut self,
        ws: &Workspace,
        mut next: Option<(PathBuf, usize)>,
        walk_coverage: &str,
        walk_complete: bool,
    ) -> Result<String, String> {
        let too_large =
            || "grep summary and continuation exceed 48 KiB; narrow the scope".to_string();
        loop {
            let limited =
                !walk_complete || next.is_some() || self.unreadable > 0 || self.oversized > 0;
            let omitted = if next.is_some() {
                format!(
                    "; page_capped_by={}; counts are for this page",
                    self.continuation_cap()
                )
            } else {
                String::new()
            };
            let coverage = if limited {
                format!(
                    "files={}; matches={}; scanned_files={}; bytes={}; unreadable_files={}; partial_files={}; binary_files={}; {walk_coverage}{omitted}; coverage incomplete",
                    self.summary_files,
                    self.matches,
                    self.scanned,
                    self.bytes,
                    self.unreadable,
                    self.oversized,
                    self.binary,
                )
            } else {
                format!(
                    "files={}; matches={}{}; {walk_coverage}",
                    self.summary_files,
                    self.matches,
                    binary_note(self.binary),
                )
            };
            let footer = page_footer(ws, next.as_ref(), self.skip, &coverage)?;
            let body = if self.summary_files == 0 {
                empty_body(self.oversized, self.unreadable)
            } else if self.mode == OutputMode::Count {
                format!(
                    "{} {} in {} {}\n",
                    self.matches,
                    if self.matches == 1 {
                        "match"
                    } else {
                        "matches"
                    },
                    self.summary_files,
                    if self.summary_files == 1 {
                        "file"
                    } else {
                        "files"
                    },
                )
            } else {
                std::mem::take(&mut self.out)
            };
            let reserve = if self.preview {
                preview::UNAVAILABLE.len()
            } else {
                0
            };
            if body.len() + footer.len() + reserve <= MAX_GREP_OUTPUT {
                return Ok(body + &footer);
            }
            // Only a files page can shrink: drop its last row and resume at that file.
            self.out = body;
            let Some((path, count)) = self
                .summary_rows
                .pop()
                .filter(|_| self.mode == OutputMode::Files)
            else {
                return Err(too_large());
            };
            self.row_ends.pop();
            self.out
                .truncate(self.row_ends.last().copied().unwrap_or(0));
            self.summary_files -= 1;
            self.matches -= count;
            self.cap = Some("output size limit of 48 KiB".to_string());
            next = Some((path, 0));
        }
    }
    fn search_lines(
        &mut self,
        path: &Path,
        rel: &str,
        bytes: &[u8],
        consumed: usize,
        rows: &mut Vec<CompleteRow>,
    ) {
        if !self.invert
            && can_whole_buffer_reject(&self.matcher, bytes)
            && !self.matcher.is_match(bytes)
        {
            return;
        }
        let mut before: VecDeque<(usize, &[u8])> = VecDeque::with_capacity(self.context);
        let mut last_printed = None;
        let mut after_left = 0;
        let mut seen = 0;
        let mut preceding = String::new();
        let mut preceding_rows = Vec::with_capacity(self.context);
        for (index, raw) in bytes.split_inclusive(|&b| b == b'\n').enumerate() {
            let (number, line) = (index + 1, trim_eol(raw));
            if self.matcher.is_match(line) != self.invert {
                seen += 1;
                if seen <= consumed {
                    if self.context > 0 {
                        if before.len() == self.context {
                            before.pop_front();
                        }
                        before.push_back((number, raw));
                    }
                    continue;
                }
                let first = before.front().map_or(number, |&(n, _)| n);
                let gap = last_printed.map_or(!self.out.is_empty(), |last| first > last + 1);
                preceding.clear();
                preceding_rows.clear();
                if self.context > 0 && gap {
                    preceding.push_str("--\n");
                }
                for &(n, context_line) in &before {
                    let row = format_source_row(rel, n, '-', context_line);
                    preceding.push_str(&row.text);
                    if row.complete {
                        preceding_rows.push((n, preceding.len()));
                    }
                }
                let row = self.match_row(rel, number, raw);
                let start = self.out.len();
                let shown = match self.emit(path, number, seen - 1, &row.text, &preceding) {
                    Emitted::Stop => return,
                    Emitted::Shown => true,
                    Emitted::Hidden => false,
                };
                if shown {
                    if !row.complete
                        && self.upgrade.is_none()
                        && self.single_scope.as_deref() == Some(path)
                        && line.len() <= 4096
                        && !raw.ends_with(b"\r")
                        && let Ok(text) = std::str::from_utf8(line)
                    {
                        self.upgrade = Some(RowUpgrade {
                            start: self.out.len() - row.text.len(),
                            end: self.out.len(),
                            number,
                            full: format!("{rel}:{number}:{text}\n"),
                        });
                    }
                    if self.out.len() - start == preceding.len() + row.text.len() {
                        rows.extend(preceding_rows.iter().map(|&(number, end)| CompleteRow {
                            number,
                            end: start + end,
                        }));
                    }
                    if row.complete {
                        rows.push(CompleteRow {
                            number,
                            end: self.out.len(),
                        });
                    }
                    before.clear();
                    last_printed = Some(number);
                    after_left = self.context;
                } else if self.context > 0 {
                    if before.len() == self.context {
                        before.pop_front();
                    }
                    before.push_back((number, raw));
                }
            } else if after_left > 0 {
                let row = format_source_row(rel, number, '-', raw);
                if self.out.len() + row.text.len() <= MAX_GREP_OUTPUT {
                    self.out.push_str(&row.text);
                    self.row_ends.push(self.out.len());
                    if row.complete {
                        rows.push(CompleteRow {
                            number,
                            end: self.out.len(),
                        });
                    }
                    last_printed = Some(number);
                } else {
                    self.context_capped += 1;
                }
                after_left -= 1;
            } else if self.context > 0 {
                if before.len() == self.context {
                    before.pop_front();
                }
                before.push_back((number, raw));
            }
        }
    }

    fn search_multiline(
        &mut self,
        path: &Path,
        rel: &str,
        bytes: &[u8],
        consumed: usize,
        rows: &mut Vec<CompleteRow>,
    ) {
        self.line_starts.clear();
        self.line_starts.push(0);
        self.line_starts.extend(
            bytes
                .iter()
                .enumerate()
                .filter(|(_, b)| **b == b'\n')
                .map(|(i, _)| i + 1),
        );
        let mut offset = 0;
        let mut seen = 0;
        let mut last_end: Option<usize> = None;
        let mut preceding = String::new();
        let mut preceding_rows = Vec::with_capacity(self.context);
        while let Some(found) = self.matcher.find_at(bytes, offset) {
            let (start, end) = (found.start(), found.end());
            seen += 1;
            let first = self
                .line_starts
                .partition_point(|&at| at <= start)
                .saturating_sub(1);
            let last = self
                .line_starts
                .partition_point(|&at| at <= end.saturating_sub(1).max(start))
                .saturating_sub(1);
            if seen > consumed {
                preceding.clear();
                preceding_rows.clear();
                let from = first.saturating_sub(self.context);
                if self.context > 0 && last_end.map_or(!self.out.is_empty(), |n| from > n + 1) {
                    preceding.push_str("--\n");
                }
                for index in from..first {
                    if last_end.is_some_and(|n| index <= n) {
                        continue;
                    }
                    let to = self
                        .line_starts
                        .get(index + 1)
                        .copied()
                        .unwrap_or(bytes.len());
                    let row =
                        format_source_row(rel, index + 1, '-', &bytes[self.line_starts[index]..to]);
                    preceding.push_str(&row.text);
                    if row.complete && self.line_starts[index] < bytes.len() {
                        preceding_rows.push((index + 1, preceding.len()));
                    }
                }
                // This escaped match-only summary is never complete source evidence,
                // even when its reported inclusive line span covers whole lines.
                let excerpt = &bytes[start..end.min(start.saturating_add(MAX_GREP_LINE * 4))];
                let escaped = String::from_utf8_lossy(excerpt)
                    .replace('\r', "\\r")
                    .replace('\n', "\\n");
                let row = format_row(
                    rel,
                    first + 1,
                    ':',
                    &format!(
                        "{}:{} ",
                        last + 1,
                        if end - start > excerpt.len() {
                            " [match truncated]"
                        } else {
                            ""
                        }
                    ),
                    escaped.as_bytes(),
                );
                let output_start = self.out.len();
                let shown = match self.emit(path, first + 1, seen - 1, &row.text, &preceding) {
                    Emitted::Stop => return,
                    Emitted::Shown => true,
                    Emitted::Hidden => false,
                };
                if shown {
                    if self.out.len() - output_start == preceding.len() + row.text.len() {
                        rows.extend(preceding_rows.iter().map(|&(number, end)| CompleteRow {
                            number,
                            end: output_start + end,
                        }));
                    }
                    last_end = Some(last);
                    for index in last + 1..=(last + self.context).min(self.line_starts.len() - 1) {
                        let to = self
                            .line_starts
                            .get(index + 1)
                            .copied()
                            .unwrap_or(bytes.len());
                        let row = format_source_row(
                            rel,
                            index + 1,
                            '-',
                            &bytes[self.line_starts[index]..to],
                        );
                        if self.out.len() + row.text.len() <= MAX_GREP_OUTPUT {
                            self.out.push_str(&row.text);
                            self.row_ends.push(self.out.len());
                            if row.complete && self.line_starts[index] < bytes.len() {
                                rows.push(CompleteRow {
                                    number: index + 1,
                                    end: self.out.len(),
                                });
                            }
                        } else {
                            self.context_capped += 1;
                        }
                        last_end = Some(index);
                    }
                }
            }
            if end > start {
                offset = end;
            } else if end < bytes.len() {
                offset = end + 1;
            } else {
                break;
            }
        }
    }

    fn finish(
        mut self,
        ws: &Workspace,
        mut next: Option<(PathBuf, usize)>,
        walk_coverage: &str,
        walk_complete: bool,
    ) -> Result<FinishedPage, String> {
        let too_large = || {
            "grep result and continuation exceed 48 KiB; narrow the scope or context".to_string()
        };
        if self.blocked_row {
            return Err(too_large());
        }
        let footer = loop {
            let limited = !walk_complete
                || next.is_some()
                || !self.capped_files.is_empty()
                || self.unreadable > 0
                || self.oversized > 0
                || self.context_capped > 0;
            // Name what the page left out and how to resume. Counts past the cap are not known
            // without scanning on, so the footer says so instead of guessing.
            let mut omitted = if next.is_some() {
                format!(
                    "; page_capped_by={}; page_files_with_matches={}; counts are for this page",
                    self.continuation_cap(),
                    self.matched_files.len(),
                )
            } else {
                String::new()
            };
            if !self.capped_files.is_empty() {
                let listed: Vec<String> = self
                    .capped_files
                    .iter()
                    .take(8)
                    .map(|path| {
                        path.strip_prefix(&ws.root)
                            .unwrap_or(path)
                            .display()
                            .to_string()
                    })
                    .collect();
                let more = self.capped_files.len().saturating_sub(listed.len());
                let more = if more > 0 {
                    format!(" and {more} more")
                } else {
                    String::new()
                };
                omitted.push_str(&format!(
                    "; per_file_cap={} reached in: {}{more}; search that path with explicit limit for remaining matches",
                    self.per_file,
                    listed.join(", "),
                ));
            }
            if next.is_some() || !self.capped_files.is_empty() {
                omitted.push_str(GREP_FILES_HINT);
            }
            let walk_coverage = format!("{walk_coverage}{omitted}");
            let coverage = if limited {
                format!(
                    "results={}; scanned_files={}; bytes={}; unreadable_files={}; partial_files={}; binary_files={}; context_rows_capped={}; {}; coverage incomplete",
                    self.matches,
                    self.scanned,
                    self.bytes,
                    self.unreadable,
                    self.oversized,
                    self.binary,
                    self.context_capped,
                    walk_coverage,
                )
            } else {
                format!(
                    "results={}{}; {walk_coverage}",
                    self.matches,
                    binary_note(self.binary),
                )
            };
            let footer = page_footer(ws, next.as_ref(), self.skip, &coverage)?;
            let budget = MAX_GREP_OUTPUT
                .checked_sub(
                    footer.len()
                        + GREP_WITNESS_WARNING.len()
                        + if self.preview { preview::RESERVE } else { 0 },
                )
                .ok_or_else(too_large)?;
            let body_len = if self.out.is_empty() {
                empty_body(self.oversized, self.unreadable).len()
            } else {
                self.out.len()
            };
            if body_len <= budget {
                break footer;
            }
            while self
                .page_matches
                .last()
                .is_some_and(|matched| matched.end > budget)
            {
                let matched = self.page_matches.pop().unwrap();
                self.cap = Some("output size limit of 48 KiB".to_string());
                next = Some((self.files[matched.file].path.clone(), matched.consumed));
                let cut = match self.files[matched.file].header {
                    Some((at, end)) if end == matched.start => at,
                    _ => matched.start,
                };
                self.out.truncate(cut);
                self.matches -= 1;
                let kept = self.row_ends.partition_point(|&end| end <= matched.start);
                self.context_capped += (self.row_ends.len() - kept).saturating_sub(1);
                self.row_ends.truncate(kept);
            }
            if self.page_matches.is_empty() {
                return Err(too_large());
            }
            if self.out.len() > budget {
                let kept = self.row_ends.partition_point(|&end| end <= budget);
                self.context_capped += self.row_ends.len() - kept;
                let cut = match kept.checked_sub(1) {
                    Some(index) => self.row_ends[index],
                    None => self.page_matches.last().map_or(0, |matched| matched.end),
                };
                self.out.truncate(cut);
                self.row_ends.truncate(kept);
            }
        };
        // Use only spare bytes after pagination. Keep compact-page offsets for witness
        // filtering until publication, so omitted matches never gain edit authority.
        let mut replacement = None;
        if let Some(row) = self.upgrade.take().filter(|r| r.end <= self.out.len())
            && let [file] = self.files.as_mut_slice()
            && let Some(source) = &file.source
        {
            let header = if file.header.is_none() {
                let tag = crate::tools::edit::hashline::tag_of(
                    &crate::tools::edit::hashline::normalize(source),
                );
                format!("[{}#{tag}]\n", ws.rel(&file.path))
            } else {
                String::new()
            };
            let size = self.out.len() - (row.end - row.start)
                + row.full.len()
                + header.len()
                + footer.len()
                + GREP_WITNESS_WARNING.len()
                + if self.preview { preview::RESERVE } else { 0 };
            if size <= MAX_GREP_OUTPUT {
                file.rows.push(CompleteRow {
                    number: row.number,
                    end: row.end,
                });
                replacement = Some((header, row));
            }
        }
        let truncated = next.is_some() || self.context_capped > 0;
        Ok(FinishedPage {
            state: self,
            footer,
            replacement,
            truncated,
        })
    }
}

pub(in crate::tools) fn grep_tool(ws: &Workspace, args: &Value) -> Result<String, String> {
    let workers = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(MAX_GREP_WORKERS);
    let result = match grep_with_workers(ws, args, workers) {
        // A pattern that is not valid regex syntax is almost always meant literally (`foo(`,
        // `a[0]`, `{x}`); search it as text instead of spending a round on the parse error.
        Err(error) if error.starts_with(REGEX_SYNTAX_ERROR) && !opt_bool(args, "literal")? => {
            let mut literal = args.clone();
            literal["literal"] = Value::Bool(true);
            let reason = error
                .lines()
                .rev()
                .map(str::trim)
                .find(|line| line.starts_with("error:"))
                .unwrap_or("parse error");
            let found = grep_with_workers(ws, &literal, workers)?;
            Ok(format!(
                "[pattern is not valid Rust regex syntax ({reason}); it was searched as literal text. Pass `literal: true` for text, or fix the regex (no lookaround or backreferences).]\n{found}"
            ))
        }
        other => other,
    };
    let path_arg = args.get("path").and_then(Value::as_str);
    let glob_arg = args.get("glob").and_then(Value::as_str);
    match result {
        Err(error) if path_arg.is_some_and(|p| p.contains(['*', '?'])) => Err(format!(
            "{error}\nHint: `path` takes a literal file or directory, not a glob pattern; put wildcards in `glob` (for example `path: \"src\"`, `glob: \"*.rs\"`)."
        )),
        Ok(mut text) if text.starts_with("no matches") => {
            if path_arg.is_some_and(|p| p.contains(['*', '?'])) {
                text.push_str(
                    "[hint: `path` takes a literal file or directory, not a glob; pass wildcards in `glob`]\n",
                );
            } else if let (Some(path), Some(glob)) = (path_arg, glob_arg) {
                let dir = path.trim_end_matches('/');
                if !dir.is_empty()
                    && dir != "."
                    && let Some(stripped) = glob.strip_prefix(&format!("{dir}/"))
                {
                    text.push_str(&format!(
                        "[hint: `glob` ({glob:?}) already repeats `path` ({path:?}); try `glob: {:?}`]\n",
                        stripped
                    ));
                }
            }
            Ok(text)
        }
        other => other,
    }
}

/// `grep` with an explicit worker count; one worker is the serial scan.
fn grep_with_workers(ws: &Workspace, args: &Value, workers: usize) -> Result<String, String> {
    let pattern = req_str(args, "pattern")?;
    if pattern.is_empty() || pattern.len() > MAX_PATTERN {
        return Err(format!("pattern must be 1..={MAX_PATTERN} bytes"));
    }
    let preview = opt_bool(args, "preview")?;
    let fixed = opt_bool(args, "literal")?;
    let word = opt_bool(args, "word")?;
    let invert = opt_bool(args, "invert")?;
    let escaped_newline = !fixed
        && pattern.as_bytes().windows(2).enumerate().any(|(i, pair)| {
            pair == b"\\n"
                && pattern.as_bytes()[..i]
                    .iter()
                    .rev()
                    .take_while(|&&b| b == b'\\')
                    .count()
                    % 2
                    == 0
        });
    let multiline = opt_bool(args, "multiline")? || pattern.contains('\n') || escaped_newline;
    if invert && multiline {
        return Err("invert cannot be combined with multiline".into());
    }
    let focus_line = opt_u64(args, "focus_line")?
        .map(|line| {
            usize::try_from(line)
                .ok()
                .filter(|&n| n > 0)
                .ok_or("focus_line must be a positive line number")
        })
        .transpose()?;
    if focus_line.is_some()
        && (preview || invert || multiline || OutputMode::parse(args)? != OutputMode::Lines)
    {
        return Err("focus_line requires positive, single-line matches in lines output, without preview=true".into());
    }
    let matcher = build_matcher(pattern, fixed, opt_bool(args, "ignore_case")?, word)?;
    // One remote or retained text (an ssh:// file or an artifact:// body) is matched line by line.
    let single = match args.get("path").and_then(Value::as_str) {
        Some(path) if crate::tools::integrations::ssh::url::is_ssh_url(path) => {
            Some((path, "ssh://"))
        }
        Some(path) if path.starts_with("artifact://") => Some((path, "artifact://")),
        _ => None,
    };
    if let Some((path, scheme)) = single {
        if focus_line.is_some() {
            return Err("focus_line requires path to name one local code file".into());
        }
        if multiline {
            return Err(format!("multiline grep is unavailable for {scheme} paths"));
        }
        let text = if scheme == "ssh://" {
            let user_dir = crate::tools::integrations::ssh::user_dir()?;
            crate::tools::integrations::ssh::read_url(
                path,
                &user_dir,
                ws.ssh_config(),
                ws.ssh_hosts(),
                &std::sync::atomic::AtomicBool::new(false),
            )
            .expect("ssh:// scheme checked above")?
        } else {
            artifact_text(ws, path)?
        };
        let (resume, skip) = continuation(args, ws)?;
        if resume.is_some() {
            return Err(format!(
                "{path} pages with a numeric cursor from its own capped result, not a workspace next_cursor"
            ));
        }
        let skip = usize::try_from(skip).map_err(|_| "cursor is too large")?;
        let max = opt_u64(args, "limit")?
            .unwrap_or(DEFAULT_GREP_MATCHES as u64)
            .min(MAX_GREP_MATCHES as u64) as usize;
        if max == 0 {
            return Err(format!("limit must be 1..={MAX_GREP_MATCHES}"));
        }
        let context = opt_u64(args, "context")?.map(|n| n.min(MAX_GREP_CONTEXT as u64) as usize);
        let mode = OutputMode::parse(args)?;
        let page = TextPage {
            path,
            matcher: &matcher,
            invert,
            skip,
            max,
        };
        let mut out = if mode == OutputMode::Lines {
            page.lines(&text, context)
        } else {
            page.summary(ws, &text, mode)?
        };
        if preview {
            out.push_str(preview::UNAVAILABLE);
        }
        out.push_str(&clamped_note(args)?);
        return Ok(out);
    }
    let mode = OutputMode::parse(args)?;
    let glob = Glob::grep_filter(ws, args)?;
    let resolved = resolve_scopes(ws, args, glob.as_ref())?;
    let roots = &resolved.roots;
    if focus_line.is_some() {
        let input = req_str(args, "path")?;
        let exact_path = ws.resolve_read(input)?;
        if roots.as_slice() != [exact_path.as_path()]
            || !exact_path.is_file()
            || ast_grep_language::SupportLang::from_path(&exact_path).is_none()
        {
            return Err("focus_line requires path to name one local code file".into());
        }
    }
    let (resume, skip) = continuation(args, ws)?;
    if mode != OutputMode::Lines && resume.as_ref().is_some_and(|(_, consumed)| *consumed != 0) {
        return Err(
            "this cursor resumes inside a file, so it applies only to output=\"lines\"".into(),
        );
    }
    let context = opt_u64(args, "context")?
        .unwrap_or(0)
        .min(MAX_GREP_CONTEXT as u64) as usize;
    let max_matches = opt_u64(args, "limit")?
        .unwrap_or(DEFAULT_GREP_MATCHES as u64)
        .min(MAX_GREP_MATCHES as u64);
    if max_matches == 0 {
        return Err(format!("limit must be 1..={MAX_GREP_MATCHES}"));
    }
    let per_file = if args.get("limit").is_some_and(|value| !value.is_null()) {
        usize::MAX
    } else {
        GREP_PER_FILE
    };
    let hidden = bool_default(args, "hidden", true)?;
    let gitignore = bool_default(args, "gitignore", true)?;
    // Keep coverage at each candidate so a speculative batch does not inflate the footer.
    let batched = workers > 1;
    let mut walk = SearchWalk::new(
        ws,
        hidden,
        gitignore,
        resume.as_ref().map(|(p, _)| p.clone()),
    );
    let mut state = GrepState {
        single_scope: roots.first().filter(|_| roots.len() == 1).cloned(),
        upgrade: None,
        matcher: matcher.clone(),
        multiline,
        invert,
        context,
        max_matches: max_matches as usize,
        out: String::new(),
        matches: 0,
        skip,
        resume: resume.clone(),
        next: None,
        scanned: 0,
        unreadable: 0,
        oversized: 0,
        binary: 0,
        bytes: 0,
        #[cfg(test)]
        read_bytes: 0,
        context_capped: 0,
        line_starts: Vec::new(),
        files: Vec::new(),
        file_matches: HashMap::new(),
        matched_files: HashSet::new(),
        page_matches: Vec::new(),
        row_ends: Vec::new(),
        blocked_row: false,
        cap: None,
        per_file,
        capped_files: Vec::new(),
        mode,
        summary_files: 0,
        summary_rows: Vec::new(),
        preview,
        focus_line,
    };
    let mut bytes = Vec::new();
    let mut batch: Vec<PathBuf> = Vec::new();
    let batch_size = if batched { PARALLEL_BATCH } else { 1 };
    let walk_pattern = |root| {
        let base = glob.as_ref().map_or_else(
            || ws.root_containing(root).unwrap_or(ws.root()),
            |g| g.pattern_root(ws, root),
        );
        (
            base,
            glob.as_ref()
                .map_or_else(|| base.to_owned(), |g| base.join(&g.prefix)),
        )
    };
    with_prober(
        ws,
        workers,
        matcher,
        multiline,
        invert,
        mode,
        |mut prepare| {
            let mut coverage = Vec::new();
            for root in roots {
                let (pattern_root, prefix) = walk_pattern(root);
                let mut stopped_at = None;
                let mut visit = |path: &Path, observed| {
                    if glob
                        .as_ref()
                        .is_none_or(|g| g.matches_path(path, pattern_root))
                        && !state.before_resume(path)
                    {
                        batch.push(path.to_path_buf());
                        if let Some(observed) = observed {
                            coverage.push(observed);
                        }
                        if batch.len() >= batch_size {
                            stopped_at = state.search_batch(
                                ws,
                                &mut batch,
                                &mut bytes,
                                prepare.as_deref_mut(),
                            );
                            if stopped_at.is_none() {
                                coverage.clear();
                            }
                        }
                    }
                    stopped_at.is_none()
                };
                if batched {
                    walk.run_with_file_coverage(root, &prefix, &mut |path, observed| {
                        visit(path, Some(observed))
                    });
                } else {
                    walk.run_with_prefix(root, &prefix, &mut |path| visit(path, None));
                }
                if stopped_at.is_none() {
                    stopped_at =
                        state.search_batch(ws, &mut batch, &mut bytes, prepare.as_deref_mut());
                }
                if let Some(index) = stopped_at {
                    if batched {
                        walk.stop_at_file(coverage.swap_remove(index));
                    }
                    break;
                }
                coverage.clear();
                if walk.next.is_some() {
                    break;
                }
            }
        },
    );
    let next = state
        .next
        .take()
        .or_else(|| walk.next.clone().map(|p| (p, 0)));
    let (coverage, complete) = (walk.coverage(), walk.is_complete());
    let auto_context = args.get("context").is_none_or(Value::is_null)
        && args.get("cursor").is_none_or(Value::is_null)
        && mode == OutputMode::Lines
        && !multiline
        && !invert
        && resume.is_none()
        && next.is_none()
        && (1..=GREP_AUTO_CONTEXT_MATCHES).contains(&state.matches)
        && !state.files.is_empty();
    let declarations = if mode == OutputMode::Lines
        && !multiline
        && !invert
        && focus_line.is_none()
        && args.get("cursor").is_none_or(Value::is_null)
        && roots.iter().all(|root| root.starts_with(ws.root()))
        && let Some(index) = ws.symbols()
    {
        // A small complete result already shows the declarations in the files it lists.
        let listed_all = next.is_none()
            && state.capped_files.is_empty()
            && state.matches <= GREP_AUTO_CONTEXT_MATCHES;
        let shown = if listed_all {
            state
                .matched_files
                .iter()
                .map(|path| ws.rel(path))
                .collect()
        } else {
            Default::default()
        };
        // Optional: the text matches stand alone when the index cannot answer.
        index
            .declared(pattern, &shown, GREP_DECLARATION_BYTES)
            .unwrap_or_default()
    } else {
        String::new()
    };
    let expanded_page = if auto_context {
        // Re-render only the 1..=8 matched files with context instead of walking the workspace
        // a second time. Start with a fresh byte/unreadable counter so a large initial walk
        // never aborts re-rendering and any TOCTOU file change falls back to the original page.
        let mut ctx_state = GrepState {
            single_scope: state.single_scope.clone(),
            upgrade: None,
            matcher: state.matcher.clone(),
            multiline: false,
            invert: false,
            context: GREP_AUTO_CONTEXT,
            max_matches: state.max_matches,
            out: String::new(),
            matches: 0,
            skip: 0,
            resume: None,
            next: None,
            scanned: 0,
            unreadable: 0,
            oversized: 0,
            binary: 0,
            bytes: 0,
            #[cfg(test)]
            read_bytes: state.read_bytes,
            context_capped: 0,
            line_starts: Vec::new(),
            files: Vec::new(),
            file_matches: HashMap::new(),
            matched_files: HashSet::new(),
            page_matches: Vec::new(),
            row_ends: Vec::new(),
            blocked_row: false,
            cap: None,
            per_file: state.per_file,
            capped_files: Vec::new(),
            mode,
            summary_files: 0,
            summary_rows: Vec::new(),
            preview,
            focus_line,
        };
        let mut ctx_batch: Vec<PathBuf> =
            state.files.iter().map(|file| file.path.clone()).collect();
        let mut ctx_bytes = Vec::new();
        let ctx_stopped = ctx_state.search_batch(ws, &mut ctx_batch, &mut ctx_bytes, None);
        let ctx_next = ctx_state.next.take();
        let clean_rerender = ctx_stopped.is_none()
            && ctx_next.is_none()
            && ctx_state.matches == state.matches
            && ctx_state.unreadable == 0
            && ctx_state.oversized == 0
            && ctx_state.binary == 0
            && ctx_state.context_capped == 0;
        if clean_rerender {
            // Preserve the original walk's scan statistics rather than double-counting.
            ctx_state.scanned = state.scanned;
            ctx_state.unreadable = state.unreadable;
            ctx_state.oversized = state.oversized;
            ctx_state.binary = state.binary;
            ctx_state.bytes = state.bytes;
            let trailing = format!(
                "{}{}[context={GREP_AUTO_CONTEXT} added for a small result; pass context=0 for bare lines]\n",
                resolved.note(),
                clamped_note(args)?
            );
            ctx_state
                .finish(ws, None, &coverage, complete)
                .ok()
                .filter(|page| !page.truncated && page.len() + trailing.len() <= MAX_GREP_OUTPUT)
                .map(|page| page.publish(ws, &trailing))
        } else {
            None
        }
    } else {
        None
    };
    let (mut page, focused) = if let Some((mut page, focused)) = expanded_page {
        if automatic_numbered_excerpt(args)
            && complete
            && resolved.missing.is_empty()
            && state.files.len() <= preview::FEW_FILES
            && state.capped_files.is_empty()
            && state.unreadable == 0
            && state.oversized == 0
        {
            preview::append_few(ws, &state.files, &state.matcher, &mut page);
        }
        (page, focused)
    } else {
        let trailing = format!("{}{}", resolved.note(), clamped_note(args)?);
        if mode == OutputMode::Lines {
            state
                .finish(ws, next, &coverage, complete)?
                .publish(ws, &trailing)
        } else {
            let mut page = state.finish_summary(ws, next, &coverage, complete)?;
            if preview {
                page.push_str(preview::UNAVAILABLE);
            }
            page.push_str(&trailing);
            (page, None)
        }
    };
    if let Some(line) = focus_line {
        preview::append_focused(ws, focused.as_ref(), line, &mut page);
    }
    if !declarations.is_empty() && page.len() + declarations.len() < MAX_GREP_OUTPUT {
        if !page.ends_with('\n') {
            page.push('\n');
        }
        page.push_str(&declarations);
    }
    Ok(page)
}

/// Names a `limit` or `context` above its maximum, which grep lowers rather than refuses, so the
/// smaller result is not mistaken for everything that was asked for.
fn clamped_note(args: &Value) -> Result<String, String> {
    let mut note = String::new();
    for (name, max) in [
        ("limit", MAX_GREP_MATCHES as u64),
        ("context", MAX_GREP_CONTEXT as u64),
    ] {
        if let Some(requested) = opt_u64(args, name)?.filter(|requested| *requested > max) {
            note.push_str(&format!(
                "\n[{name}={requested} is above the maximum {max}; used {max}]"
            ));
        }
    }
    Ok(note)
}

/// A search of one retained or remote text, whose body was fetched once by the caller.
struct TextPage<'a> {
    path: &'a str,
    matcher: &'a Regex,
    invert: bool,
    skip: usize,
    max: usize,
}

impl TextPage<'_> {
    /// Matching rows. Like a workspace search, a small complete first page without an explicit
    /// `context` gains a few lines around each match.
    fn lines(&self, text: &str, context: Option<usize>) -> String {
        let (found, matches, capped) = self.render(text, context.unwrap_or(0));
        if context.is_some()
            || self.invert
            || self.skip > 0
            || capped
            || !(1..=GREP_AUTO_CONTEXT_MATCHES).contains(&matches)
        {
            return found;
        }
        let (mut expanded, _, capped) = self.render(text, GREP_AUTO_CONTEXT);
        if capped {
            return found;
        }
        expanded.push_str(&format!(
            "[context={GREP_AUTO_CONTEXT} added for a small result; pass context=0 for bare lines]\n"
        ));
        expanded
    }

    /// `output="files"` or `"count"` for the one resource searched.
    fn summary(&self, ws: &Workspace, text: &str, mode: OutputMode) -> Result<String, String> {
        if self.skip > 0 {
            return Err("cursor does not apply: a summary of one resource is a single page".into());
        }
        let matches = text
            .lines()
            .filter(|line| self.matcher.is_match(line.as_bytes()) != self.invert)
            .count();
        let noun = if matches == 1 { "match" } else { "matches" };
        let body = match mode {
            _ if matches == 0 => "no matches\n".to_owned(),
            OutputMode::Count => format!("{matches} {noun} in 1 file\n"),
            _ => format!("{} ({matches} {noun})\n", self.path),
        };
        let coverage = format!(
            "files={}; matches={matches}; whole resource searched",
            usize::from(matches > 0)
        );
        Ok(body + &page_footer(ws, None, 0, &coverage)?)
    }

    /// Matches are `path:line:text`, context rows `path-line-text`, and `--` separates
    /// non-adjacent groups. Also returns the matches selected and whether any were left out.
    fn render(&self, text: &str, context: usize) -> (String, usize, bool) {
        let path = self.path;
        let lines: Vec<&str> = text.lines().collect();
        let mut hits = lines
            .iter()
            .enumerate()
            .filter(|(_, line)| self.matcher.is_match(line.as_bytes()) != self.invert)
            .map(|(index, _)| index)
            .skip(self.skip);
        let page: Vec<usize> = hits.by_ref().take(self.max).collect();
        let mut capped = hits.next().is_some();
        let mut shown = page.len();
        let mut out = String::new();
        // The last line already written, so overlapping context is never repeated.
        let mut written: Option<usize> = None;
        let context_rows = |out: &mut String, from: usize, to: usize| {
            for (index, line) in lines.iter().enumerate().take(to).skip(from) {
                out.push_str(&format!("{path}-{}-{line}\n", index + 1));
            }
        };
        for (position, &hit) in page.iter().enumerate() {
            let from = hit
                .saturating_sub(context)
                .max(written.map_or(0, |line| line + 1));
            if context > 0 && written.is_some_and(|line| from > line + 1) {
                out.push_str("--\n");
            }
            let before_len = out.len();
            context_rows(&mut out, from, hit);
            out.push_str(&format!("{path}:{}:{}\n", hit + 1, lines[hit]));
            // Context after a match stops before the next match, which is written as its own row.
            let until = (hit + context)
                .min(lines.len() - 1)
                .min(page.get(position + 1).map_or(usize::MAX, |next| next - 1));
            context_rows(&mut out, hit + 1, until + 1);
            written = Some(until.max(hit));
            if out.len() >= MAX_GREP_OUTPUT {
                if before_len > 0 && position > 0 {
                    // Keep all complete rows prior to this match so cursor resumes cleanly on this hit.
                    out.truncate(before_len);
                    shown = position;
                } else {
                    let end = out.floor_char_boundary(MAX_GREP_OUTPUT);
                    let cut = out[..end].rfind('\n').map_or(end, |nl| nl + 1);
                    out.truncate(cut);
                    shown = position + 1;
                }
                out.push_str("[output capped]\n");
                capped = true;
                break;
            }
        }
        if page.is_empty() {
            out.push_str("no matches\n");
        } else if capped {
            out.push_str(&format!(
                "[results capped; continue with cursor=\"{}\"]\n",
                self.skip + shown
            ));
        }
        (out, page.len(), capped)
    }
}

/// Largest retained artifact `grep` loads whole.
const MAX_ARTIFACT_GREP_BYTES: u64 = 32 * 1024 * 1024;

/// The whole body of an `artifact://<hash>` for a line search; selectors are refused because the
/// result lines are numbered from the start of the artifact.
fn artifact_text(ws: &Workspace, input: &str) -> Result<String, String> {
    let store = ws
        .artifacts()
        .ok_or("artifact resources are unavailable in this workspace")?;
    let (uri, _) = crate::tools::integrations::resources::artifact_target(input)?;
    if uri != input {
        return Err(format!(
            "grep searches a whole artifact; use path {uri:?} without a selector, then `read` the matching lines"
        ));
    }
    store
        .read_text(&uri, MAX_ARTIFACT_GREP_BYTES)
        .map_err(|error| format!("{error:#}"))?
        .ok_or_else(|| {
            format!(
                "{uri} is larger than {} MiB; read it in ranges with `read` ({uri}:1+500)",
                MAX_ARTIFACT_GREP_BYTES / (1024 * 1024)
            )
        })
}

#[cfg(test)]
mod tests;
