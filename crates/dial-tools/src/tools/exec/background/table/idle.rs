//! Notices a running job that is only waiting: no output, almost no CPU and no process starting
//! or exiting. A deadlocked test looks like this, and so does work happening on another machine,
//! so this is advice for whoever waits and never stops a job.

use crate::platform::tree_usage::TreeUsage;
use std::time::{Duration, Instant};

/// How long a job must be idle before it is first reported.
const REPORT_AFTER: Duration = Duration::from_secs(120);
/// Time between readings, and how long a job must be silent before the first one.
const SAMPLE_EVERY: Duration = Duration::from_secs(10);
/// A job using at least 1/this of one core counts as working.
const BUSY_SHARE: u32 = 50;

pub(in crate::tools::exec) struct Idle {
    pub(in crate::tools::exec) report_after: Duration,
    pub(in crate::tools::exec) sample_every: Duration,
    last: Option<(Instant, TreeUsage)>,
    since: Option<Instant>,
    /// Idle time at which the next report is due. It doubles after each report, so a job that is
    /// legitimately idle interrupts less and less, yet a wait never goes unanswered for good.
    next_report: Duration,
}

/// What a report says about the job.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::tools::exec) struct Stall {
    pub(in crate::tools::exec) idle: Duration,
    pub(in crate::tools::exec) processes: Vec<String>,
    /// The job can still be sent input, so waiting for some is a likely reason.
    pub(in crate::tools::exec) accepts_input: bool,
}

impl Stall {
    /// `no output and almost no CPU use for 2m (cargo, dial_tools)`.
    pub(in crate::tools::exec) fn describe(&self) -> String {
        const MAX_NAMES: usize = 5;
        let mut names = self.processes.clone();
        names.dedup();
        let more = names.len().saturating_sub(MAX_NAMES);
        names.truncate(MAX_NAMES);
        if more > 0 {
            names.push(format!("{more} more"));
        }
        format!(
            "no output and almost no CPU use for {} (processes: {}){}",
            duration(self.idle),
            names.join(", "),
            if self.accepts_input {
                "; it accepts input and may be waiting for some"
            } else {
                ""
            }
        )
    }
}

fn duration(time: Duration) -> String {
    match time.as_secs() {
        secs @ 0..60 => format!("{secs}s"),
        secs => format!("{}m", secs / 60),
    }
}

impl Default for Idle {
    fn default() -> Self {
        Self {
            report_after: REPORT_AFTER,
            sample_every: SAMPLE_EVERY,
            last: None,
            since: None,
            next_report: Duration::ZERO,
        }
    }
}

impl Idle {
    /// Take a reading when one is due. `quiet` is the time since the job last printed.
    pub(in crate::tools::exec) fn observe(
        &mut self,
        now: Instant,
        quiet: Duration,
        read: impl FnOnce() -> Option<TreeUsage>,
    ) {
        if quiet < self.sample_every {
            self.reset();
            return;
        }
        if self
            .last
            .as_ref()
            .is_some_and(|(at, _)| now.duration_since(*at) < self.sample_every)
        {
            return;
        }
        // Unknown usage is not idleness.
        let Some(usage) = read() else {
            self.reset();
            return;
        };
        let previous = self.last.replace((now, usage));
        let (Some((then, before)), Some((_, usage))) = (previous, &self.last) else {
            return;
        };
        let elapsed = now.duration_since(then);
        let idle = usage.processes == before.processes
            && usage.cpu.saturating_sub(before.cpu) < elapsed / BUSY_SHARE
            // Output between the readings is activity even if the job is silent again by now.
            && quiet >= elapsed;
        if idle {
            self.since.get_or_insert(then);
        } else {
            self.since = None;
            self.next_report = Duration::ZERO;
        }
    }

    fn reset(&mut self) {
        self.last = None;
        self.since = None;
        self.next_report = Duration::ZERO;
    }

    /// The current idle stretch once it is long enough to mention, whether or not reported.
    pub(in crate::tools::exec) fn current(&self) -> Option<Stall> {
        let ((at, usage), since) = (self.last.as_ref()?, self.since?);
        let idle = at.duration_since(since);
        (idle >= self.report_after).then(|| Stall {
            idle,
            processes: usage
                .processes
                .iter()
                .map(|(_, name)| name.clone())
                .collect(),
            accepts_input: false,
        })
    }

    /// Processes in the last reading.
    pub(super) fn pids(&self) -> Vec<u32> {
        self.last
            .iter()
            .flat_map(|(_, usage)| usage.processes.iter().map(|(pid, _)| *pid))
            .collect()
    }

    /// Whether a report is due. `slack` holds a second reader back so a wait on this job, which
    /// can say more, reports first.
    pub(super) fn due(&self, slack: Duration) -> Option<Stall> {
        self.current()
            .filter(|stall| stall.idle >= self.next_report.max(self.report_after) + slack)
    }

    pub(super) fn take(&mut self, slack: Duration) -> Option<Stall> {
        let stall = self.due(slack)?;
        self.next_report = stall.idle * 2;
        Some(stall)
    }
}

#[cfg(test)]
mod tests;
