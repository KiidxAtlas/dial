//! Bounded source reads for finalized grep pages; never alter match ordering or coverage.
use super::{GrepFile, MAX_GREP_OUTPUT, Read, read_file, trim_eol};
use crate::tools::{Workspace, code::navigation};
use ast_grep_core::Language as _;

pub(super) const UNAVAILABLE: &str = "[grep preview: unavailable (requires local lines output and a supported enclosing declaration)]\n";
const NOTICE: &str = "[grep preview: bounded to 3 files among the first 16 matching files, 40 lines/file and 6 KiB; unavailable, screened, changed or budget-limited declarations may be omitted; search coverage above is unchanged]\n";
pub(super) const RESERVE: usize = NOTICE.len();
const SINGLE_LINES: usize = 16;
const SINGLE_BYTES: usize = 2 * 1024;
/// Unambiguous single-file matches may return a full enclosing declaration up to `FEW_SPAN_LINES`.
const UNIQUE_FILE_BYTES: usize = 4 * 1024;
/// Matching files a small default page may excerpt, and the widest merged span per file.
pub(super) const FEW_FILES: usize = 3;
const FEW_SPAN_LINES: usize = 40;

fn fresh_source<'a>(ws: &Workspace, file: &'a GrepFile, rel: &str) -> Option<&'a str> {
    let source = file.source.as_deref()?;
    let path = ws.resolve_read(rel).ok()?;
    // Choose a range only from the matching revision. The navigation reader also screens
    // the snapshot it displays and records only its complete numbered rows.
    let mut current = Vec::new();
    (path == file.path
        && matches!(read_file(&path, &mut current), Read::Text(_))
        && current == source.as_bytes())
    .then_some(source)
}

fn declaration(file: &GrepFile, source: &str, number: usize) -> Option<(usize, usize)> {
    navigation::declarations(&file.path, source)
        .into_iter()
        .filter(|(start, end, _)| *start <= number && number <= *end)
        .min_by_key(|(start, end, _)| end - start)
        .map(|(start, end, _)| (start, end))
}

fn span_for(file: &GrepFile, source: &str, number: usize, max_decl_lines: usize) -> (usize, usize) {
    declaration(file, source, number)
        .filter(|&(start, end)| end - start < max_decl_lines)
        .unwrap_or_else(|| {
            (
                number.saturating_sub(3).max(1),
                (number + 3).min(source.lines().count()),
            )
        })
}

fn single_span(file: &GrepFile, source: &str, number: usize) -> (usize, usize) {
    span_for(file, source, number, SINGLE_LINES)
}

/// Excerpt a small page's complete, positive matching rows in supported source files: at most
/// [`FEW_FILES`] files, one merged span per file, so the usual follow-up `read` is not needed.
pub(super) fn append_few(
    ws: &Workspace,
    files: &[GrepFile],
    matcher: &regex::bytes::Regex,
    page: &mut String,
) {
    if files.is_empty() || files.len() > FEW_FILES {
        return;
    }
    let unique_file = files.len() == 1;
    let max_decl_lines = if unique_file {
        FEW_SPAN_LINES
    } else {
        SINGLE_LINES
    };
    let budget = (if unique_file {
        UNIQUE_FILE_BYTES
    } else {
        files.len() * SINGLE_BYTES
    })
    .min(MAX_GREP_OUTPUT.saturating_sub(page.len()));
    if budget < SINGLE_BYTES {
        return;
    }
    let mut targets = Vec::new();
    for file in files {
        if file.rows.is_empty() || ast_grep_language::SupportLang::from_path(&file.path).is_none() {
            continue;
        }
        let rel = ws.rel(&file.path);
        let Some(source) = fresh_source(ws, file, &rel) else {
            continue;
        };
        let lines: Vec<&[u8]> = source.as_bytes().split_inclusive(|&b| b == b'\n').collect();
        let mut span: Option<(usize, usize)> = None;
        for row in &file.rows {
            let positive = lines
                .get(row.number.wrapping_sub(1))
                .is_some_and(|line| matcher.find(trim_eol(line)).is_some_and(|m| !m.is_empty()));
            if !positive {
                continue;
            }
            let (start, end) = span_for(file, source, row.number, max_decl_lines);
            span = Some(match span {
                // Keep later matches only while the merged span stays readable in one window.
                Some((s, e)) if end.max(e) - start.min(s) < FEW_SPAN_LINES => {
                    (start.min(s), end.max(e))
                }
                Some(kept) => kept,
                None => (start, end),
            });
        }
        if let Some((start, end)) = span {
            targets.push((rel, start, end));
        }
    }
    let hits: Vec<_> = targets
        .iter()
        .map(|(path, start, end)| (path.as_str(), *start, *end, ""))
        .collect();
    if hits.is_empty() {
        return;
    }
    let excerpt = navigation::source_section(ws, &hits, budget);
    // The shared renderer can emit a section label even when screening withholds the read.
    if excerpt.contains("\n[Source raw SHA256:") {
        page.push_str(&excerpt);
    }
}

/// Use spare output bytes only, so the selected excerpt never changes the match page or cursor.
pub(super) fn append_focused(
    ws: &Workspace,
    file: Option<&GrepFile>,
    line: usize,
    page: &mut String,
) {
    // Leave room for a regex-to-literal diagnostic that may be prepended after the page is built.
    let budget = MAX_GREP_OUTPUT
        .saturating_sub(page.len() + 1024)
        .min(SINGLE_BYTES);
    let excerpt = file.filter(|_| budget >= 512).and_then(|file| {
        let source = file.source.as_deref()?;
        navigation::focused_source_section(
            ws,
            (&file.path, source, line),
            single_span(file, source, line),
            budget,
        )
    });
    const UNAVAILABLE_FOCUS: &str = "[grep focus: no editable excerpt for the selected line (not on this page, screened, changed or over budget)]\n";
    if let Some(excerpt) = excerpt {
        page.push_str(&excerpt);
    } else if budget >= UNAVAILABLE_FOCUS.len() {
        page.push_str(UNAVAILABLE_FOCUS);
    }
}

pub(super) fn render(
    ws: &Workspace,
    files: &[GrepFile],
    page: &str,
    returned_body: usize,
    reserved: usize,
) -> String {
    let mut targets = Vec::new();
    for file in files.iter().take(16) {
        if file.source.is_none() {
            continue;
        }
        let rel = ws.rel(&file.path);
        // Only actual matching rows retained by final pagination qualify, not context or
        // candidates discarded by the output cap. Multiline summary rows use the same prefix.
        let Some(number) = page[..returned_body].lines().find_map(|line| {
            let rest = line.strip_prefix(&format!("{rel}:"))?;
            rest.split_once(':')?.0.parse::<usize>().ok()
        }) else {
            continue;
        };
        if ast_grep_language::SupportLang::from_path(&file.path).is_none() {
            continue;
        }
        let Some(source) = fresh_source(ws, file, &rel) else {
            continue;
        };
        if let Some((start, end)) = declaration(file, source, number) {
            targets.push((rel, start, end));
        }
    }
    let hits: Vec<_> = targets
        .iter()
        .map(|(path, start, end)| (path.as_str(), *start, *end, ""))
        .collect();
    let mut out = NOTICE.to_owned();
    // Reserve before the ordinary reader records anything: never clip a witnessed excerpt.
    let budget = MAX_GREP_OUTPUT
        .saturating_sub(page.len() + out.len() + reserved)
        .min(6 * 1024 - out.len());
    out.push_str(&navigation::source_section(ws, &hits, budget));
    out
}

/// Only restore preview paths that execution could match in the original search scope and glob.
pub(super) fn source_targets(
    ws: &Workspace,
    args: &serde_json::Value,
    glob: Option<&super::Glob>,
    text: &str,
) -> Vec<String> {
    let paths = navigation::source_paths(ws, text);
    if paths.is_empty() {
        return paths;
    }
    let Ok(scopes) = super::resolve_scopes(ws, args, glob) else {
        return Vec::new();
    };
    paths
        .into_iter()
        .filter(|path| {
            ws.resolve_read(path).is_ok_and(|resolved| {
                // The walker emits canonical spellings, never a symlink. A retained header
                // must not grant witnesses to a replacement target reached through an alias.
                if ws.rel(&resolved) != *path {
                    return false;
                }
                scopes.roots.iter().any(|scope| {
                    resolved.starts_with(scope)
                        && glob.is_none_or(|g| g.matches_path(&resolved, g.pattern_root(ws, scope)))
                })
            })
        })
        .collect()
}
