//! Advisory phases only. Keep counts, not task names, paths or prompt text.

use super::super::{BlockHint, blocking_hint, plain_terminal};
use crate::tools::exec::execution::test_progress::TestCounts;

const TESTS_FINISHED: &str = "tests finished";
const BUILD_FINISHED: &str = "build finished";

/// Whether `phase` ends a step. A job still running long after one is busy with a later step.
pub(super) fn finished(phase: &str) -> bool {
    matches!(phase, TESTS_FINISHED | BUILD_FINISHED)
}

#[derive(Default)]
pub(super) struct Progress {
    last: Option<Phase>,
    tests: TestCounts,
}

#[derive(Clone, Copy)]
enum Phase {
    Step(&'static str),
    Building(u32, u32),
    /// Counted in [`Progress::tests`].
    Tests,
    Collected(u32),
    Percent(u32),
}

impl Progress {
    pub(super) fn observe(&mut self, line: &str) {
        if self.tests.observe(line) {
            self.last = Some(Phase::Tests);
        } else if let Some(phase) = parse(line) {
            self.last = Some(phase);
        }
    }

    pub(super) fn describe(&self, tail: &[u8], clipped: bool) -> Option<String> {
        // Unlike a phase, a possible block must still be visible on the latest line.
        // Also handle a prompt with no newline or a progress bar redrawn in place.
        let body = tail.strip_suffix(b"\n").unwrap_or(tail);
        let body = body.strip_suffix(b"\r").unwrap_or(body);
        let last = body.rsplit(|b| matches!(b, b'\n' | b'\r')).next()?;
        let mut phase = self.last;
        if (!clipped || last.len() != body.len())
            && !last.contains(&0)
            && let Ok(line) = std::str::from_utf8(last)
        {
            let line = plain_terminal(line);
            let line = line.trim();
            if let Some(hint) = blocking_hint(line) {
                return Some(
                    match hint {
                        BlockHint::BuildLock => "possible build lock",
                        BlockHint::Input => "possible input prompt",
                    }
                    .into(),
                );
            }
            phase = parse(line).or(phase);
        }
        Some(match phase? {
            Phase::Step(label) => label.to_owned(),
            Phase::Building(done, total) => format!("building {done}/{total}"),
            Phase::Tests => self.tests.status().unwrap_or_else(|| "testing".into()),
            Phase::Collected(total) => format!("testing 0/{total}"),
            Phase::Percent(percent) => format!("testing {percent}%"),
        })
    }
}

fn parse(line: &str) -> Option<Phase> {
    let (verb, rest) = line.split_once(' ')?;
    let label = match verb {
        "Compiling" => "compiling",
        "Checking" => "checking",
        "Finished" if rest.starts_with('`') => BUILD_FINISHED,
        "Downloading" | "Downloaded" => "downloading dependencies",
        "Building" if rest.starts_with('[') => {
            let (_, counts) = rest.split_once(']')?;
            let (done, total) = counts
                .split_whitespace()
                .next()?
                .trim_end_matches(':')
                .split_once('/')?;
            let (done, total) = (done.parse().ok()?, total.parse().ok()?);
            return (done <= total && total != 0).then_some(Phase::Building(done, total));
        }
        "collected" => {
            let (total, what) = rest.split_once(' ')?;
            if matches!(what, "item" | "items") {
                return Some(Phase::Collected(total.parse().ok()?));
            }
            return None;
        }
        "test" if rest.starts_with("result: ") => TESTS_FINISHED,
        "npm" if rest.starts_with("http fetch ") => "fetching dependencies",
        "Progress:" if rest.starts_with("resolved ") => "resolving dependencies",
        "PASS" | "FAIL" | "RUNS" | "TAP" => "testing",
        "Test" if rest.starts_with("Suites:") => TESTS_FINISHED,
        "vite" if rest.contains(" building ") => "building",
        _ => {
            let (prefix, percent) = line.strip_suffix("%]")?.rsplit_once('[')?;
            if !prefix.contains(".py") && !prefix.trim().bytes().all(|b| b".FsxXE".contains(&b)) {
                return None;
            }
            let percent = percent.trim().parse().ok()?;
            return (percent <= 100).then_some(Phase::Percent(percent));
        }
    };
    Some(Phase::Step(label))
}

#[cfg(test)]
mod tests;
