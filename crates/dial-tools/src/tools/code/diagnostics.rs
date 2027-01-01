//! Recognizing compiler, test-runner and interpreter diagnostics in command output, so clipping a
//! long result keeps the lines the model needs to fix the problem instead of only its two ends.
use regex::Regex;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

/// Longest kept line; a diagnostic is a pointer to a problem, not the whole stack frame dump.
const MAX_LINE_CHARS: usize = 300;

static DIAGNOSTIC: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"^\s*(fatal error|error|fatal)(\[[A-Z]*\d+\])?:", // rustc, gcc/clang, tsc summary
        r"|:\d+(:\d+)?:\s*(fatal )?error\b", // file:line[:col]: error (C, mypy, eslint)
        r"|^\s*-->\s+\S+:\d+",               // rustc location under an error
        r"|panicked at\b",                   // Rust panics
        r"|^Traceback \(most recent call last\)", // Python
        r"|^\s*(?:#\s+)?Error(?: \[[A-Z0-9_]+\])?:", // Node exception, plain or TAP
        r"|^\s*[A-Za-z_][\w.]*(Error|Exception)(:|$)", // Python/JS/Java exception lines
        r"|^E {3}",                          // pytest assertion detail
        r"|^(FAIL|FAILED|ERROR)\b|^--- FAIL", // pytest, go test
        r"|\.\.\. FAILED$",                  // cargo test
        r"|^\s*● ",                          // jest failing test header
    ))
    .expect("diagnostic pattern is valid")
});

/// A rustc-style `warning:` header. Locations under it (`--> file:line`) point at warnings, not at
/// the failure, and a build with many warnings would otherwise spend the budget on them.
static WARNING_HEADER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*warning(\[[A-Za-z_:]*\d*\])?:").expect("warning pattern"));

static LOCATION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*-->\s+\S+:\d+").expect("location pattern"));

static SOURCE_LOCATION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"^(?P<path>(?:[A-Za-z]:[\\/])?[^:\r\n]+?):(?P<line>[0-9]+)(?::[0-9]+)?",
        r"(?P<suffix>:?\s*|:\s*(?:(?:fatal )?error\b.*|AssertionError\s*))$",
    ))
    .expect("diagnostic source location pattern")
});

/// Newer Rust toolchains print the thread's id after its name.
static RUST_PANIC: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^thread '.*'(?: \([0-9]+\))? panicked at (?P<at>.+)$").expect("rust panic pattern")
});

/// A name directly followed by an argument list, in a call or a declaration header.
static CALLED_NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(?P<name>[A-Za-z_]\w*)(?:(?:::)?<[^<>()]*>)?\(").expect("called name pattern")
});

static PYTHON_FRAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"^File "(?P<path>[^"\r\n]+)", line (?P<line>[0-9]+)\b"#)
        .expect("python frame pattern")
});

static PYTHON_EXCEPTION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[A-Za-z_][\w.]*(?:Error|Exception)(?::|$)").expect("python exception pattern")
});

/// First location explicitly tied to a recognized error, Rust panic, Python traceback, or pytest assertion.
/// Bare paths, warnings, notes and unrelated stack frames aren't actionable evidence.
pub(crate) fn first_error_location(text: &str) -> Option<(&str, usize, &str)> {
    let mut error_header = None;
    let mut traceback_frame: Option<(&str, usize)> = None;
    for line in text.lines() {
        let line = line.trim();
        if let Some(caps) = PYTHON_FRAME.captures(line)
            && let Ok(number) = caps.name("line")?.as_str().parse::<usize>()
            && (1..=10_000_000).contains(&number)
        {
            traceback_frame = Some((caps.name("path")?.as_str(), number));
            error_header = None;
            continue;
        }
        if let Some((path, number)) = traceback_frame
            && PYTHON_EXCEPTION.is_match(line)
        {
            return Some((path, number, line));
        }
        let (candidate, diagnostic, needs_suffix) = if let Some(path) = line.strip_prefix("--> ") {
            let Some(header) = error_header.take() else {
                continue;
            };
            (path.trim(), header, false)
        } else if let Some(at) = RUST_PANIC.captures(line).and_then(|caps| caps.name("at")) {
            error_header = None;
            (at.as_str(), line, false)
        } else {
            error_header = ["error:", "error[", "fatal error:"]
                .iter()
                .any(|prefix| line.starts_with(prefix))
                .then_some(line);
            (line, line, true)
        };
        if let Some(caps) = SOURCE_LOCATION.captures(candidate)
            && (!needs_suffix || caps.name("suffix")?.as_str().trim().len() > 1)
            && let Ok(number) = caps.name("line")?.as_str().parse::<usize>()
            && (1..=10_000_000).contains(&number)
        {
            return Some((caps.name("path")?.as_str(), number, diagnostic));
        }
    }
    None
}

/// Store a diagnostic pointer, not source bytes. The controller must independently admit
/// the auxiliary read before obtaining an excerpt.
pub(crate) fn failure_source_pointer(
    cwd: &std::path::Path,
    text: &str,
) -> Option<serde_json::Value> {
    use std::path::Component;
    let (reported, line, diagnostic) = first_error_location(text)?;
    let path = Path::new(reported);
    if path.components().any(|part| part == Component::ParentDir)
        || !super::navigation::safe_source_path(&reported.replace('\\', "/"))
    {
        return None;
    }
    let candidate = cwd.join(path);
    Some(
        serde_json::json!({"path":candidate.to_str()?,"line":line,"diagnostic":shorten(diagnostic)}),
    )
}

const FAILURE_SOURCE_BUDGET: usize = 2500;
const FAILURE_DECL_LINES: usize = 24;
const FAILURE_CONTEXT_BEFORE: usize = 4;
const FAILURE_CONTEXT_LINES: usize = 12;
const MAX_DECL_SCAN_BYTES: usize = 256 * 1024;
/// Functions shown next to a failure, and the most of each one.
const RELATED_FUNCTIONS: usize = 2;
const RELATED_LINES: usize = 40;
const RELATED_BUDGET: usize = 2000;

/// A file changed this turn, with the 1-based lines of `text` that are new.
pub struct ChangedFile {
    pub path: PathBuf,
    pub text: String,
    pub lines: BTreeSet<usize>,
}

type Declarations = Vec<(usize, usize, String)>;

fn scanned_declarations(path: &Path, text: &str) -> Declarations {
    if text.len() > MAX_DECL_SCAN_BYTES {
        return Vec::new();
    }
    super::navigation::declarations(path, text)
}

/// The smallest declaration around `line`.
fn enclosing(declarations: &Declarations, line: usize) -> Option<(usize, usize)> {
    declarations
        .iter()
        .filter(|(start, end, _)| (*start..=*end).contains(&line))
        .map(|(start, end, _)| (*start, *end))
        .min_by_key(|(start, end)| end - start)
}

/// `1-3, 7` for a set of lines, at most six runs.
fn line_runs(lines: &BTreeSet<usize>) -> String {
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for &line in lines {
        match runs.last_mut() {
            Some((_, end)) if *end + 1 == line => *end = line,
            _ => runs.push((line, line)),
        }
    }
    let more = if runs.len() > 6 { ", …" } else { "" };
    let shown: Vec<_> = runs
        .iter()
        .take(6)
        .map(|(start, end)| {
            if start == end {
                start.to_string()
            } else {
                format!("{start}-{end}")
            }
        })
        .collect();
    format!("{}{more}", shown.join(", "))
}

struct Related<'a> {
    name: String,
    path: &'a Path,
    start: usize,
    end: usize,
    changed: BTreeSet<usize>,
}

/// Functions the failing code names, declared in the same file or in one changed this turn. A
/// name with several declarations is left out rather than guessed. Changed functions come first.
fn related_functions<'a>(
    names: &BTreeSet<&str>,
    failing: (&Path, usize),
    files: &[(&'a Path, &str, Option<&BTreeSet<usize>>)],
) -> Vec<Related<'a>> {
    let mut found: Vec<Related<'a>> = Vec::new();
    let mut seen = std::collections::BTreeMap::<String, usize>::new();
    for &(path, text, changed) in files {
        if !names.iter().any(|name| text.contains(name)) {
            continue;
        }
        let lines: Vec<&str> = text.lines().collect();
        for (start, end, kind) in scanned_declarations(path, text) {
            if !(kind.contains("function") || kind.contains("method"))
                || (path == failing.0 && (start..=end).contains(&failing.1))
            {
                continue;
            }
            let header = lines.get(start - 1).copied().unwrap_or_default();
            let Some(name) = CALLED_NAME
                .captures_iter(header)
                .filter_map(|caps| caps.name("name"))
                .map(|name| name.as_str())
                .find(|name| names.contains(name))
            else {
                continue;
            };
            *seen.entry(name.to_owned()).or_default() += 1;
            found.push(Related {
                name: name.to_owned(),
                path,
                start,
                end,
                changed: changed
                    .map(|lines| lines.range(start..=end).copied().collect())
                    .unwrap_or_default(),
            });
        }
    }
    found.retain(|item| seen[&item.name] == 1);
    found.sort_by_key(|item| item.changed.is_empty());
    found.truncate(RELATED_FUNCTIONS);
    found
}

fn failure_excerpt_span(declarations: &Declarations, line: usize) -> (usize, usize) {
    match enclosing(declarations, line) {
        Some((start, end)) if end - start < FAILURE_DECL_LINES => (start, (end - start + 1).max(3)),
        _ => (
            line.saturating_sub(FAILURE_CONTEXT_BEFORE).max(1),
            FAILURE_CONTEXT_LINES,
        ),
    }
}

/// Resolve a file for a read the model did not ask for by name. `allowed` answers for the
/// caller's read rules and is asked about both spellings of the path.
pub fn admitted_source(
    ws: &crate::tools::Workspace,
    candidate: &str,
    mut allowed: impl FnMut(&str) -> bool,
) -> Option<std::path::PathBuf> {
    if !allowed(candidate) {
        return None;
    }
    let resolved = ws.resolve_read(candidate).ok()?;
    let absolute = resolved.to_str()?;
    let relative = ws.rel(&resolved);
    (super::navigation::safe_source_path(&relative.replace('\\', "/"))
        && !ws
            .file_tracking_exclusions()
            .any(|root| resolved.starts_with(root))
        && !ws.sandbox_hides(&resolved)
        && !ws.sandbox_hides(std::path::Path::new(candidate))
        && (candidate == absolute || allowed(absolute)))
    .then_some(resolved)
}

/// Largest file compared with a command's output before showing it as a native read.
const PRINTED_SOURCE_MAX: u64 = 4 * 1024 * 1024;

/// Most files or ranges one command's output is split into.
const PRINTED_SOURCES: usize = 16;
/// Room for the header and the footer of each native read.
const PRINTED_VIEW_OVERHEAD: usize = 512;

/// Lines a command printed from one file, checked against that file.
struct PrintedLines {
    path: std::path::PathBuf,
    text: String,
    start: usize,
    count: usize,
}

/// Native reads of the file lines that `command`, run in `base`, just printed, with its `echo`
/// separators between them. `None` unless the command only reads files, every read is admitted
/// and the current files reproduce exactly the `printed` text, so the view never replaces output
/// it does not match. Lines narrowed by `cut -c` are shown whole.
pub fn printed_sources(
    ws: &crate::tools::Workspace,
    base: &Path,
    command: &str,
    printed: &str,
    budget: usize,
    allowed: impl FnMut(&str) -> bool,
) -> Option<String> {
    printed_source_sections(ws, base, command, printed, budget, allowed).map(|(view, _)| view)
}

/// Byte ranges isolate native reads from arbitrary `echo` separators. Publish them only
/// after the entire view succeeds, so failed batches never confer visible coverage.
pub fn printed_source_sections(
    ws: &crate::tools::Workspace,
    base: &Path,
    command: &str,
    printed: &str,
    budget: usize,
    mut allowed: impl FnMut(&str) -> bool,
) -> Option<(String, Vec<std::ops::Range<usize>>)> {
    use crate::tools::exec::bash_interceptor::{self, Printed};
    let parts = bash_interceptor::printed(command)?;
    if parts.len() > 2 * PRINTED_SOURCES {
        return None;
    }
    // Rendering marks rows as seen, so everything that can refuse the view comes first.
    let mut rest = printed;
    let mut size = 0;
    let mut sources = Vec::new();
    for (index, part) in parts.iter().enumerate() {
        let (expected, lines) = match part {
            Printed::Text(text) => (text.clone(), None),
            Printed::Source(source) => {
                let (expected, lines) = printed_lines(ws, base, source, &mut allowed)?;
                (expected, Some(lines))
            }
        };
        rest = match rest.strip_prefix(expected.as_str()) {
            // `cut` and some `sed` builds add the newline a file's last line lacks.
            Some(after) if !expected.ends_with('\n') => after.strip_prefix('\n').unwrap_or(after),
            Some(after) => after,
            None if index + 1 == parts.len() && expected.strip_suffix('\n') == Some(rest) => "",
            None => return None,
        };
        size += match &lines {
            Some(lines) => lines.rendered_size(),
            None => expected.len(),
        };
        sources.extend(lines);
    }
    if !rest.is_empty() || sources.len() > PRINTED_SOURCES {
        return None;
    }
    // One plain range may be cut short by the read limit, which then says how to continue. More
    // than that must fit, or the view could lose a part that the shell result still shows.
    let plain = matches!(parts.as_slice(), [Printed::Source(source)] if source.columns.is_none());
    if !plain && size > crate::tools::fs::select::row_budget(budget) {
        return None;
    }
    let mut sources = sources.into_iter();
    let mut view = String::new();
    let mut sections = Vec::new();
    for part in &parts {
        if !view.is_empty() && !view.ends_with('\n') {
            view.push('\n');
        }
        match part {
            Printed::Text(text) => view.push_str(text),
            Printed::Source(_) => {
                let lines = sources.next()?;
                let start = view.len();
                view.push_str(
                    &crate::tools::edit::hashline::read_focused_navigation(
                        ws,
                        lines.path.to_str()?,
                        (&lines.path, &lines.text, lines.start),
                        lines.start,
                        lines.count,
                        budget.checked_sub(view.len())?,
                    )
                    .ok()?,
                );
                sections.push(start..view.len());
            }
        }
    }
    Some((view, sections))
}

impl PrintedLines {
    /// Upper bound of the bytes these lines take as a native read.
    fn rendered_size(&self) -> usize {
        let last = self.start + self.count;
        let row = last.ilog10() as usize + 3; // digits, colon, newline
        PRINTED_VIEW_OVERHEAD
            + self
                .text
                .lines()
                .skip(self.start - 1)
                .take(self.count)
                .map(|line| line.len() + row)
                .sum::<usize>()
    }
}

/// The text `source` should have printed and the lines it came from.
fn printed_lines(
    ws: &crate::tools::Workspace,
    base: &Path,
    source: &crate::tools::exec::bash_interceptor::Source,
    allowed: impl FnMut(&str) -> bool,
) -> Option<(String, PrintedLines)> {
    use crate::tools::exec::bash_interceptor::Span;
    let path = admitted_source(ws, base.join(&source.path).to_str()?, allowed)?;
    // Notebooks are read as a projection of their cells, whose lines are not the file's lines.
    if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("ipynb"))
        || !std::fs::metadata(&path)
            .is_ok_and(|meta| meta.is_file() && meta.len() <= PRINTED_SOURCE_MAX)
    {
        return None;
    }
    let text = std::fs::read_to_string(&path).ok()?;
    if crate::storage::memory::screen(&text).is_err() {
        return None;
    }
    let (first, count) = match source.span {
        Span::Lines(start, end) => (
            start.checked_sub(1)?,
            end.map_or(usize::MAX, |end| {
                end.saturating_add(1).saturating_sub(start)
            }),
        ),
        Span::Last(count) => (
            text.split_inclusive('\n').count().saturating_sub(count),
            count,
        ),
    };
    let lines = text.split_inclusive('\n').skip(first).take(count);
    let mut expected = String::new();
    let mut count = 0;
    for line in lines {
        count += 1;
        if !source.numbered && source.columns.is_none() {
            expected.push_str(line);
            continue;
        }
        let body = line.strip_suffix('\n').unwrap_or(line);
        let number = match source.numbered {
            true => format!("{:>6}\t", first + count),
            false => String::new(),
        };
        expected.extend(
            number
                .chars()
                .chain(body.chars())
                .take(source.columns.unwrap_or(usize::MAX)),
        );
        if line.ends_with('\n') {
            expected.push('\n');
        }
    }
    (count > 0).then(|| {
        let start = first + 1;
        (
            expected,
            PrintedLines {
                path,
                text,
                start,
                count,
            },
        )
    })
}

/// The source at a failure and the functions it names, with nothing known about recent changes.
#[cfg(test)]
pub(crate) fn failure_source(
    ws: &crate::tools::Workspace,
    output: &crate::tools::ToolOutput,
    allowed: impl FnMut(&str) -> bool,
) -> Option<String> {
    failure_packet(ws, output, &[], allowed)
}

/// The source at a failure and the functions it names, preferring those in `changed`. Every file
/// is admitted before it is shown, and the native reader registers only rendered rows.
pub fn failure_packet(
    ws: &crate::tools::Workspace,
    output: &crate::tools::ToolOutput,
    changed: &[ChangedFile],
    mut allowed: impl FnMut(&str) -> bool,
) -> Option<String> {
    let pointer = output.data.as_ref()?.get("failure_source")?;
    let resolved = admitted_source(ws, pointer["path"].as_str()?, &mut allowed)?;
    let absolute = resolved.to_str()?;
    let line = usize::try_from(pointer["line"].as_u64()?).ok()?;
    let needle = format!("{line}:");
    let has_line = |excerpt: &str| excerpt.lines().any(|row| row.starts_with(&needle));
    let current = std::fs::metadata(&resolved)
        .is_ok_and(|meta| meta.len() <= MAX_DECL_SCAN_BYTES as u64)
        .then(|| std::fs::read_to_string(&resolved).ok())
        .flatten()
        .unwrap_or_default();
    let declarations = scanned_declarations(&resolved, &current);
    let (decl_start, decl_limit) = failure_excerpt_span(&declarations, line);
    let centered = (
        line.saturating_sub(FAILURE_CONTEXT_BEFORE).max(1),
        FAILURE_CONTEXT_LINES,
    );
    let excerpt = [(decl_start, decl_limit), centered, (line, 3)]
        .into_iter()
        .find_map(|(start, limit)| {
            crate::tools::edit::hashline::read_navigation(
                ws,
                absolute,
                start,
                limit,
                FAILURE_SOURCE_BUDGET,
            )
            .ok()
            .filter(|text| has_line(text))
        })?;
    let diagnostic = pointer["diagnostic"].as_str()?;
    let mut shown = format!(
        "[failure source: current workspace excerpt at line {line}]\n{diagnostic}\n{excerpt}"
    );
    let Some((start, end)) = enclosing(&declarations, line) else {
        return Some(shown);
    };
    let body: Vec<&str> = current
        .lines()
        .skip(start - 1)
        .take(end + 1 - start)
        .collect();
    let names: BTreeSet<&str> = body
        .iter()
        .flat_map(|row| CALLED_NAME.captures_iter(row))
        .filter_map(|caps| caps.name("name"))
        .map(|name| name.as_str())
        .collect();
    let same = |file: &&ChangedFile| file.path.canonicalize().is_ok_and(|path| path == resolved);
    let own_changes = changed.iter().find(same).map(|file| &file.lines);
    let mut files = vec![(resolved.as_path(), current.as_str(), own_changes)];
    files.extend(
        changed
            .iter()
            .filter(|file| !same(file))
            .map(|file| (file.path.as_path(), file.text.as_str(), Some(&file.lines))),
    );
    for item in related_functions(&names, (&resolved, line), &files) {
        let first = match item.changed.first() {
            Some(first) if item.end - item.start >= RELATED_LINES => {
                first.saturating_sub(FAILURE_CONTEXT_BEFORE).max(item.start)
            }
            _ => item.start,
        };
        let limit = (item.end + 1 - first).min(RELATED_LINES);
        let source = item
            .path
            .to_str()
            .and_then(|path| admitted_source(ws, path, &mut allowed))
            .and_then(|path| {
                let path = path.to_str()?;
                crate::tools::edit::hashline::read_navigation(
                    ws,
                    path,
                    first,
                    limit,
                    RELATED_BUDGET,
                )
                .ok()
            });
        if let Some(source) = source {
            let edited = if item.changed.is_empty() {
                String::new()
            } else {
                format!("; changed this turn at {}", line_runs(&item.changed))
            };
            shown.push_str(&format!(
                "\n[`{}`, named in the failing code{edited}]\n{source}",
                item.name
            ));
        }
    }
    Some(shown)
}

pub(crate) fn attach_failure_source(
    output: &mut crate::tools::ToolOutput,
    source: Option<serde_json::Value>,
) {
    if let Some(source) = source {
        output.data.get_or_insert_with(|| serde_json::json!({}))["failure_source"] = source;
    }
}

/// Whether one output line reports a failure worth keeping when its surroundings are clipped.
pub fn is_diagnostic(line: &str) -> bool {
    // Vite's stack metadata looks like an exception class but carries no diagnosis.
    DIAGNOSTIC.is_match(line) && line.trim() != "runnerError: Error: RunnerError"
}

/// A kept diagnostic line, shortened to `MAX_LINE_CHARS`.
pub fn shorten(line: &str) -> String {
    dial_core::text::truncate_chars(line.trim_end_matches('\r'), MAX_LINE_CHARS)
}

/// Collects diagnostic lines from a byte stream that is otherwise being discarded, within `budget`
/// bytes. Lines may arrive split across chunks.
pub struct Collector {
    pending: Vec<u8>,
    kept: String,
    budget: usize,
    lines: usize,
    overflow: usize,
    under_warning: bool,
}

impl Collector {
    pub fn new(budget: usize) -> Self {
        Collector {
            pending: Vec::new(),
            kept: String::new(),
            budget,
            lines: 0,
            overflow: 0,
            under_warning: false,
        }
    }

    pub fn feed(&mut self, mut bytes: &[u8]) {
        while let Some(newline) = bytes.iter().position(|&b| b == b'\n') {
            self.extend_pending(&bytes[..newline]);
            let line = std::mem::take(&mut self.pending);
            self.line(&line);
            bytes = &bytes[newline + 1..];
        }
        self.extend_pending(bytes);
    }

    /// Flush a trailing partial line.
    pub fn finish(&mut self) {
        if !self.pending.is_empty() {
            let line = std::mem::take(&mut self.pending);
            self.line(&line);
        }
    }

    /// The kept lines, newline-terminated, and how many matching lines did not fit.
    pub fn kept(&self) -> (&str, usize, usize) {
        (&self.kept, self.lines, self.overflow)
    }

    fn extend_pending(&mut self, bytes: &[u8]) {
        // Enough of an over-long line to recognize it; the rest is never kept anyway.
        let room = (MAX_LINE_CHARS * 4).saturating_sub(self.pending.len());
        self.pending
            .extend_from_slice(&bytes[..bytes.len().min(room)]);
    }

    fn line(&mut self, raw: &[u8]) {
        let text = String::from_utf8_lossy(raw);
        if WARNING_HEADER.is_match(&text) {
            self.under_warning = true;
            return;
        }
        if !is_diagnostic(&text) {
            return;
        }
        if LOCATION.is_match(&text) {
            if self.under_warning {
                return;
            }
        } else {
            self.under_warning = false;
        }
        let line = shorten(&text);
        if self.kept.len() + line.len() + 1 > self.budget {
            self.overflow += 1;
            return;
        }
        self.kept.push_str(&line);
        self.kept.push('\n');
        self.lines += 1;
    }
}

#[cfg(test)]
mod tests;
