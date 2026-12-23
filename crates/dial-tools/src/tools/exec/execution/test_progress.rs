//! Running test totals from a command's live output, for progress display only. The lines are
//! child-controlled text, so they never decide a status or earn check credit.

use super::super::output_index::Index;

/// Counts libtest (`cargo test`) results, adding up every test binary announced so far.
#[derive(Default)]
pub(super) struct TestProgress {
    lines: Index,
    total: u64,
    passed: u64,
    failed: u64,
    ignored: u64,
}

impl TestProgress {
    /// The new status line, such as `8 of 12 tests passed, 1 failed`, if these bytes changed it.
    pub(super) fn feed(&mut self, bytes: &[u8]) -> Option<String> {
        let before = (self.total, self.passed + self.failed + self.ignored);
        let Self {
            lines,
            total,
            passed,
            failed,
            ignored,
        } = self;
        lines.feed_with(bytes, |line| {
            if let Some(count) = line
                .strip_prefix("running ")
                .and_then(|rest| rest.strip_suffix(" tests").or(rest.strip_suffix(" test")))
                .and_then(|count| count.parse::<u32>().ok())
            {
                *total += u64::from(count);
            } else if let Some((_, result)) = line
                .strip_prefix("test ")
                .and_then(|rest| rest.rsplit_once(" ... "))
                && *passed + *failed + *ignored < *total
            {
                match result {
                    "ok" => *passed += 1,
                    "FAILED" => *failed += 1,
                    result if result == "ignored" || result.starts_with("ignored, ") => {
                        *ignored += 1
                    }
                    _ => {}
                }
            }
        });
        let done = self.passed + self.failed + self.ignored;
        // Quiet runs announce totals but print results as dots, which would leave "0 of N" stuck.
        if done == 0 || before == (self.total, done) {
            return None;
        }
        let mut status = format!("{} of {} tests passed", self.passed, self.total);
        if self.failed > 0 {
            status.push_str(&format!(", {} failed", self.failed));
        }
        if self.ignored > 0 {
            status.push_str(&format!(", {} skipped", self.ignored));
        }
        Some(status)
    }
}

#[cfg(test)]
mod tests;
