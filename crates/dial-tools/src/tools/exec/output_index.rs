//! Advisory coordinates in the original pipe stream, independent of presentation and cursors.
//! Never infer process status or check credit from child-controlled text.

use super::{bash_interceptor, minimizer};
use crate::tools::{ToolOutput, Workspace};
use regex::Regex;
use serde::Serialize;
use std::{collections::BTreeMap, sync::LazyLock};

const MAX_LINE: usize = 2048;
const MAX_LINES: usize = 100_000;
const MAX_SAMPLES: usize = 6;

#[derive(Default, Clone, Serialize)]
struct Hits {
    count: usize,
    lines: Vec<usize>,
}

#[derive(Default, Clone, Serialize)]
struct Suite {
    line: usize,
    passed: u64,
    failed: u64,
    ignored: u64,
}

#[derive(Default, Clone)]
pub(super) struct Index {
    pending: Vec<u8>,
    report: Report,
}

#[derive(Default, Clone, Serialize)]
pub(super) struct Report {
    scanned_lines: usize,
    partial: bool,
    signals: BTreeMap<&'static str, Hits>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    suites: Vec<Suite>,
}

impl Index {
    pub(super) fn feed(&mut self, bytes: &[u8]) {
        self.feed_with(bytes, |_| {});
    }

    /// Share framing, scan limits and terminal cleanup with live pipe progress.
    pub(super) fn feed_with(&mut self, bytes: &[u8], mut observe: impl FnMut(&str)) {
        for chunk in bytes.split_inclusive(|b| *b == b'\n') {
            if self.report.scanned_lines >= MAX_LINES {
                self.report.partial = true;
                break;
            }
            let body = chunk.strip_suffix(b"\n");
            let part = body.unwrap_or(chunk);
            // One extra byte distinguishes an exactly full line from a truncated one.
            let take = part.len().min(MAX_LINE + 1 - self.pending.len());
            if body.is_some() && self.pending.is_empty() {
                self.report.line(part, &mut observe);
            } else {
                self.pending.extend_from_slice(&part[..take]);
                if body.is_some() {
                    self.report.line(&self.pending, &mut observe);
                    self.pending.clear();
                }
            }
        }
    }

    pub(super) fn finish(mut self, eof: bool) -> Report {
        if !eof {
            self.report.partial = true;
        } else if !self.pending.is_empty() {
            self.report.line(&self.pending, |_| {});
        }
        self.report
    }
}

impl Report {
    fn line(&mut self, bytes: &[u8], observe: impl FnOnce(&str)) {
        self.scanned_lines += 1;
        if bytes.len() > MAX_LINE || bytes.contains(&0) {
            self.partial = true;
            return;
        }
        let Ok(raw) = std::str::from_utf8(bytes) else {
            self.partial = true;
            return;
        };
        let cleaned;
        let line = raw.trim();
        let line = if line.contains(['\x1b', '\r']) {
            cleaned = minimizer::clean_terminal(line);
            cleaned.trim()
        } else {
            line
        };
        if line.is_empty() {
            return;
        }
        observe(line);
        let kind = if let Some(suite) = suite(line, self.scanned_lines) {
            if self.suites.len() < MAX_SAMPLES {
                self.suites.push(suite);
            }
            "test_summary"
        } else if let Some(kind) = classify(line) {
            kind
        } else {
            return;
        };
        let hits = self.signals.entry(kind).or_default();
        hits.count += 1;
        if hits.lines.len() < MAX_SAMPLES {
            hits.lines.push(self.scanned_lines);
        }
    }

    /// Only fixed categories, counts and original line numbers, never child-supplied text.
    pub(super) fn diagnostics(&self) -> Option<String> {
        let mut signals = self
            .signals
            .iter()
            .filter(|(kind, _)| !matches!(**kind, "test_summary" | "warning" | "lock_wait"))
            .collect::<Vec<_>>();
        signals.sort_by_key(|(_, hits)| hits.lines[0]);
        let mut summary = signals
            .iter()
            .take(4)
            .map(|(kind, hits)| {
                format!(
                    "{} ×{} (line {})",
                    kind.replace('_', " "),
                    hits.count,
                    hits.lines[0]
                )
            })
            .collect::<Vec<_>>();
        if let Some(suite) = self.suites.iter().find(|suite| suite.failed > 0) {
            summary.push(format!(
                "{} passed, {} failed, {} ignored (line {})",
                suite.passed, suite.failed, suite.ignored, suite.line
            ));
        }
        if summary.is_empty() {
            return None;
        }
        if self.partial || signals.len() > 4 {
            summary.push("partial".into());
        }
        Some(summary.join("; "))
    }

    pub(super) fn attach(self, output: &mut ToolOutput, show_lines: bool) {
        if self.signals.is_empty() {
            return;
        }
        if show_lines {
            let locations = self
                .signals
                .iter()
                .filter(|(k, _)| **k != "warning")
                .map(|(kind, hits)| format!("{kind} {:?}", hits.lines))
                .collect::<Vec<_>>();
            if !locations.is_empty() {
                output
                    .text
                    .push_str(&format!("[raw output lines: {}]\n", locations.join("; ")));
            }
        }
        output.data.get_or_insert_with(|| serde_json::json!({}))["output_index"] =
            serde_json::json!(self);
    }

    /// Check fixed project markers only after a matching failure. Do not read scripts or
    /// recommend running untrusted project code automatically.
    pub(super) fn guide(&self, ws: &Workspace, command: &str, output: &mut ToolOutput) {
        let Some(single) = bash_interceptor::sole_command(command) else {
            return;
        };
        let words = crate::runtime::arguments::split_words(&single);
        let Some(program) = words.first() else { return };
        let present = |path: &str| {
            ws.resolve_read(path)
                .is_ok_and(|p| p == ws.root().join(path) && p.is_file())
        };
        let hint = match program.as_str() {
            "cargo"
                if words.get(1).is_some_and(|s| s == "test" || s == "t")
                    && self.signals.contains_key("test_failure")
                    && present("scripts/embedded-host.py")
                    && present("Makefile") =>
            {
                "Project has scripts/embedded-host.py. For shell-dependent tests, check the Makefile's host setup before repeating plain cargo test."
            }
            "npm" | "yarn" | "pnpm"
                if self.signals.contains_key("missing_script") && present("package.json") =>
            {
                "Check cwd and the scripts in the workspace package.json before retrying; a package may have a different target."
            }
            "python" | "python3" | "pytest"
                if self.signals.contains_key("missing_module") && present("pyproject.toml") =>
            {
                "Check the selected interpreter and project dependencies in pyproject.toml before installing anything."
            }
            _ => return,
        };
        output.text.push_str(&format!("[project: {hint}]\n"));
    }
}

fn suite(line: &str, number: usize) -> Option<Suite> {
    static RESULT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^test result: (?:ok|FAILED)\. ([0-9]+) passed; ([0-9]+) failed; ([0-9]+) ignored\b",
        )
        .expect("libtest summary")
    });
    if !line.starts_with("test result: ") {
        return None;
    }
    let fields = RESULT.captures(line)?;
    Some(Suite {
        line: number,
        passed: fields[1].parse().ok()?,
        failed: fields[2].parse().ok()?,
        ignored: fields[3].parse().ok()?,
    })
}

fn classify(line: &str) -> Option<&'static str> {
    Some(
        if line.starts_with("warning:") || line.starts_with("warning[") {
            "warning"
        } else if (line.starts_with("test ") && line.ends_with(" ... FAILED"))
            || line.starts_with("FAILED ")
            || line.starts_with("--- FAIL:")
            || line.starts_with("FAIL ")
        {
            "test_failure"
        } else if line.starts_with("Blocking waiting for file lock on ") {
            "lock_wait"
        } else if line.starts_with("ModuleNotFoundError: ")
            || line.starts_with("Error: Cannot find module ")
        {
            "missing_module"
        } else if line.starts_with("npm error Missing script:")
            || line.starts_with("npm ERR! Missing script:")
        {
            "missing_script"
        } else if line.contains("No space left on device") || line.contains("ENOSPC:") {
            "disk_full"
        } else if line.contains("Address already in use") || line.contains("EADDRINUSE:") {
            "address_in_use"
        } else if line.ends_with(": command not found") {
            "missing_command"
        } else if line.contains(": Permission denied") || line.contains("EACCES:") {
            "permission_denied"
        } else if line.starts_with("make") && line.contains(": *** [") {
            "failed_target"
        } else if line.contains(": error TS") || line.starts_with("error[E") {
            "compiler_error"
        } else if minimizer::failure_line(line)
            || line.starts_with("fatal: ")
            || line.starts_with("curl: (")
            || line.starts_with("Error response from daemon:")
        {
            "error"
        } else {
            return None;
        },
    )
}

#[cfg(test)]
mod tests;
