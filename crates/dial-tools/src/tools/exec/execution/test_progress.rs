//! Running test totals from a command's live output, for progress display only. The lines are
//! child-controlled text, so they never decide a status or earn check credit.

use super::super::output_index::Index;

/// Counts results in raw output, for a command whose bytes arrive here first.
#[derive(Default)]
pub(super) struct TestProgress {
    lines: Index,
    counts: TestCounts,
}

impl TestProgress {
    /// The new status line, such as `8 of 12 tests passed, 1 failed`, if these bytes changed it.
    pub(super) fn feed(&mut self, bytes: &[u8]) -> Option<String> {
        let Self { lines, counts } = self;
        let mut changed = false;
        lines.feed_with(bytes, |line| changed |= counts.observe(line));
        if changed { counts.status() } else { None }
    }
}

/// Adds up libtest (`cargo test`) results over every test binary announced so far, and results
/// from Node's test runner, which announces no total.
#[derive(Default)]
pub(in crate::tools::exec) struct TestCounts {
    passed: u64,
    failed: u64,
    skipped: u64,
    /// Announced tests without a result yet; `None` when the runner announces no total.
    pending: Option<u64>,
    /// Inside Node's closing list, which prints every failure a second time.
    repeating: bool,
}

impl TestCounts {
    /// Whether this cleaned output line announced tests or reported a result.
    pub(in crate::tools::exec) fn observe(&mut self, line: &str) -> bool {
        if let Some(count) = line
            .strip_prefix("running ")
            .and_then(|rest| rest.strip_suffix(" tests").or(rest.strip_suffix(" test")))
            .and_then(|count| count.parse::<u32>().ok())
        {
            self.pending = Some(self.pending.unwrap_or(0) + u64::from(count));
            return true;
        }
        if let Some((_, result)) = line
            .strip_prefix("test ")
            .and_then(|rest| rest.rsplit_once(" ... "))
        {
            let Some(pending) = self.pending.as_mut().filter(|pending| **pending > 0) else {
                return false;
            };
            match result {
                "ok" => self.passed += 1,
                "FAILED" => self.failed += 1,
                _ if result == "ignored" || result.starts_with("ignored, ") => self.skipped += 1,
                _ => return false,
            }
            *pending -= 1;
            return true;
        }
        self.observe_node(line)
    }

    fn observe_node(&mut self, line: &str) -> bool {
        let Some((mark @ ("✔" | "✖" | "﹣"), rest)) = line.split_once(' ') else {
            return false;
        };
        if line == "✖ failing tests:" {
            self.repeating = true;
            return false;
        }
        // Many tools print these marks; only the runner ends the line with a duration.
        let (rest, skipped) = match rest.rsplit_once(" # SKIP") {
            Some((rest, _)) => (rest, true),
            None => (rest, false),
        };
        let timed = rest
            .strip_suffix("ms)")
            .and_then(|rest| rest.rsplit_once(" ("))
            .is_some_and(|(_, time)| time.parse::<f64>().is_ok());
        if !timed || (self.repeating && mark == "✖") {
            return false;
        }
        self.repeating = false;
        self.pending = None;
        match mark {
            _ if skipped => self.skipped += 1,
            "✔" => self.passed += 1,
            "✖" => self.failed += 1,
            _ => self.skipped += 1,
        }
        true
    }

    /// `None` until a result arrives: quiet runs announce totals but print results as dots, which
    /// would leave "0 of N" stuck.
    pub(in crate::tools::exec) fn status(&self) -> Option<String> {
        let done = self.passed + self.failed + self.skipped;
        if done == 0 {
            return None;
        }
        let mut status = match self.pending {
            Some(pending) => format!("{} of {} tests passed", self.passed, done + pending),
            None => format!(
                "{} test{} passed",
                self.passed,
                if self.passed == 1 { "" } else { "s" }
            ),
        };
        if self.failed > 0 {
            status.push_str(&format!(", {} failed", self.failed));
        }
        if self.skipped > 0 {
            status.push_str(&format!(", {} skipped", self.skipped));
        }
        Some(status)
    }
}

#[cfg(test)]
mod tests;
