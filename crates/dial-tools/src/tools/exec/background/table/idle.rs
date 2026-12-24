//! Notices a running job that is only waiting: nothing new printed, almost no CPU and no process
//! starting or exiting other than the `sleep` of a polling loop. A deadlocked test looks like
//! this, and so does work happening on another machine, so this is advice for whoever waits and
//! never stops a job.

use crate::platform::tree_usage::TreeUsage;
use std::time::{Duration, Instant};

/// How long a job must be idle before it is first reported.
const REPORT_AFTER: Duration = Duration::from_secs(120);
/// The same for a command that follows a CI run, which is silent for minutes when all is well.
const REPORT_REMOTE_AFTER: Duration = Duration::from_secs(600);
/// Time between readings, and how long a job must be silent before the first one.
const SAMPLE_EVERY: Duration = Duration::from_secs(10);
/// A job using at least 1/this of one core counts as working.
const BUSY_SHARE: u32 = 50;

pub(in crate::tools::exec) struct Idle {
    pub(in crate::tools::exec) report_after: Duration,
    pub(in crate::tools::exec) sample_every: Duration,
    last: Option<(Instant, TreeUsage)>,
    since: Option<Instant>,
    /// `sleep` processes came and went during the current idle stretch.
    polling: bool,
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
    /// The job keeps starting `sleep`, as a loop checking a condition does.
    pub(in crate::tools::exec) polling: bool,
    /// The job did print meanwhile, but only lines it had printed before.
    pub(in crate::tools::exec) repeating: bool,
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
            "{} and almost no CPU use for {} (processes: {}){}{}",
            if self.repeating {
                "only repeated output"
            } else {
                "no output"
            },
            duration(self.idle),
            names.join(", "),
            if self.polling {
                "; it looks like a polling loop, so check whether what it waits for can still happen"
            } else {
                ""
            },
            if self.accepts_input {
                "; it accepts input and may be waiting for some"
            } else {
                ""
            }
        )
    }
}

/// Programs a polling loop starts between checks. Their coming and going is not work.
fn is_sleep(name: &str) -> bool {
    matches!(name, "sleep" | "sleep.exe" | "timeout.exe")
}

/// The processes that are (`true`) or are not (`false`) such a pause.
fn split(usage: &TreeUsage, sleeps: bool) -> impl Iterator<Item = &(u32, String)> {
    usage
        .processes
        .iter()
        .filter(move |(_, name)| is_sleep(name) == sleeps)
}

pub(super) fn duration(time: Duration) -> String {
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
            polling: false,
            next_report: Duration::ZERO,
        }
    }
}

/// Whether `script` follows work on a CI server, such as `gh run watch`.
fn follows_ci(script: &str) -> bool {
    crate::tools::exec::git_guard::invocations(script)
        .iter()
        .any(|words| {
            let has = |word: &str| words.iter().any(|w| w == word);
            match words
                .first()
                .and_then(|program| program.rsplit(['/', '\\']).next())
            {
                Some("gh" | "gh.exe") => {
                    (has("run") && has("watch")) || (has("checks") && has("--watch"))
                }
                Some("glab" | "glab.exe") => has("ci") && has("--live"),
                _ => false,
            }
        })
}

impl Idle {
    pub(super) fn for_command(script: &str) -> Self {
        let mut idle = Self::default();
        if follows_ci(script) {
            idle.report_after = REPORT_REMOTE_AFTER;
        }
        idle
    }

    /// Take a reading when one is due. `quiet` is the time since the job last printed anything new.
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
        let idle = split(usage, false).eq(split(&before, false))
            && usage.cpu.saturating_sub(before.cpu) < elapsed / BUSY_SHARE
            // Output between the readings is activity even if the job is silent again by now.
            && quiet >= elapsed;
        if idle {
            self.since.get_or_insert(then);
            self.polling |= !split(usage, true).eq(split(&before, true));
        } else {
            self.since = None;
            self.polling = false;
            self.next_report = Duration::ZERO;
        }
    }

    fn reset(&mut self) {
        self.last = None;
        self.since = None;
        self.polling = false;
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
            polling: self.polling,
            repeating: false,
        })
    }

    /// Names of the programs doing the work in the last reading, without the shells, pauses and
    /// output filters around them.
    pub(super) fn programs(&self) -> Vec<&str> {
        const MAX: usize = 3;
        let mut names = Vec::new();
        for (_, name) in self.last.iter().flat_map(|(_, usage)| &usage.processes) {
            let name = name.as_str();
            let around = is_sleep(name)
                || matches!(
                    name.strip_suffix(".exe").unwrap_or(name),
                    "dial"
                        | "sh"
                        | "bash"
                        | "dash"
                        | "zsh"
                        | "pwsh"
                        | "powershell"
                        | "cmd"
                        | "tail"
                        | "head"
                        | "grep"
                        | "sed"
                        | "tee"
                        | "cat"
                );
            if !around && !names.contains(&name) && names.len() < MAX {
                names.push(name);
            }
        }
        names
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
