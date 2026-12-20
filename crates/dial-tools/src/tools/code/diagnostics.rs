//! Recognizing compiler, test-runner and interpreter diagnostics in command output, so clipping a
//! long result keeps the lines the model needs to fix the problem instead of only its two ends.
use regex::Regex;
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

/// First location explicitly tied to a recognized error, Rust panic, or pytest assertion.
/// Bare paths, warnings, notes and unrelated stack frames aren't actionable evidence.
pub(crate) fn first_error_location(text: &str) -> Option<(&str, usize, &str)> {
    let mut error_header = None;
    for line in text.lines() {
        let line = line.trim();
        let (candidate, diagnostic, needs_suffix) = if let Some(path) = line.strip_prefix("--> ") {
            let Some(header) = error_header.take() else {
                continue;
            };
            (path.trim(), header, false)
        } else if let Some((_, path)) = line
            .strip_prefix("thread '")
            .and_then(|line| line.split_once("' panicked at "))
        {
            error_header = None;
            (path, line, false)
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
    use std::path::{Component, Path};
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

/// One current, guarded source observation. The native reader registers only rendered rows.
pub fn failure_source(
    ws: &crate::tools::Workspace,
    output: &crate::tools::ToolOutput,
    mut allowed: impl FnMut(&str) -> bool,
) -> Option<String> {
    const BUDGET: usize = 1500;
    let pointer = output.data.as_ref()?.get("failure_source")?;
    let candidate = pointer["path"].as_str()?;
    if !allowed(candidate) {
        return None;
    }
    let resolved = ws.resolve_read(candidate).ok()?;
    let absolute = resolved.to_str()?;
    let relative = ws.rel(&resolved);
    if !super::navigation::safe_source_path(&relative.replace('\\', "/"))
        || ws
            .file_tracking_exclusions()
            .any(|root| resolved.starts_with(root))
        || ws.sandbox_hides(&resolved)
        || ws.sandbox_hides(std::path::Path::new(candidate))
        || (candidate != absolute && !allowed(absolute))
    {
        return None;
    }
    let line = usize::try_from(pointer["line"].as_u64()?).ok()?;
    let excerpt =
        crate::tools::edit::hashline::read_navigation(ws, absolute, line, 3, BUDGET).ok()?;
    if !excerpt
        .lines()
        .any(|row| row.starts_with(&format!("{line}:")))
    {
        return None;
    }
    let diagnostic = pointer["diagnostic"].as_str()?;
    Some(format!(
        "[failure source: current workspace excerpt at line {line}]\n{diagnostic}\n{excerpt}"
    ))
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
