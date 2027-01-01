//! Shared turn execution policy. Controllers supply role-specific admission, persistence and UI;
//! recovery decisions and result settlement live here for both parent and worker turns.
use crate::agent::{
    run::turn_recovery, safety::guard, verify::mutation_cycles, workflow::investigation,
    workflow::recovery_checkpoint,
};
use crate::runtime::tool_output::ToolOutput;
use crate::{
    llm::ToolCall,
    tools::{
        Workspace,
        surface::outcome::{self, Effects},
    },
};

/// Opening of the failed-operation retry refusal's model-facing diagnostic.
pub(in crate::agent) const RETRY_BARRIER_LEAD: &str = "Failed-operation retry barrier:";
pub(in crate::agent) const RETRY_BARRIER_NOTICE: &str =
    "\nRetry barrier: this exact call is withheld until its arguments or inputs change.";

/// Error text that usually means the command line itself is wrong (a misspelled program or
/// module, or two arguments run together), which retrying cannot fix.
const MALFORMED_COMMAND_MARKERS: &[&str] = &[
    "No module named",
    "command not found",
    "No such file or directory",
    "unrecognized arguments",
    "invalid option",
    "unknown option",
    "is not recognized as",
];

/// For a refused shell retry whose error points at the command line, names the command so the
/// model corrects it rather than repeating it.
fn malformed_command_hint(call: &ToolCall, error: &str) -> Option<String> {
    let command = call.arguments["command"]
        .as_str()
        .filter(|_| call.name == "bash")?;
    MALFORMED_COMMAND_MARKERS
        .iter()
        .any(|marker| error.contains(marker))
        .then(|| {
            format!(
                " The error points at the command line itself: check the program, module and path names and the spaces between arguments in `{}`, then run the corrected command.",
                crate::agent::window::prompt::truncate_chars(command, 200)
            )
        })
}

/// Reuse operation contracts rather than treating every successful tool receipt as evidence.
/// Scheduling/read-only declarations describe observation eligibility, never authorization.
fn progress_observation(
    call: &ToolCall,
    tool: Option<&dyn crate::tools::integrations::ext::Tool>,
) -> bool {
    use crate::tools::integrations::ext::{Concurrency, Tool};
    if matches!(
        call.name.as_str(),
        "todo" | "finish" | "verify" | "tool_load" | "task" | "message"
    ) {
        return false;
    }
    if call.name == "git" {
        // Git's fixed action vectors already define read-only versus mutating operations.
        return !crate::tools::vcs::git::Git::default().needs_approval(&call.arguments);
    }
    crate::agent::behavior::research::is_observation(call)
        || tool.is_some_and(|tool| {
            tool.name() == call.name
                && (tool.read_only_hint()
                    || tool.concurrency(&call.arguments) == Concurrency::Shared)
        })
}

/// Controller observations and the current operation contract for settling one tool result.
#[derive(Default)]
pub(in crate::agent) struct Settlement<'a> {
    pub check_failed: bool,
    pub task_changed: bool,
    pub disable_probe_advice: bool,
    pub eval_language: crate::config::tools::eval::EvalLanguage,
    /// The controller refused the call against the offered contract before executing it.
    pub contract_failed: bool,
    pub tool: Option<&'a dyn crate::tools::integrations::ext::Tool>,
}

#[derive(Default)]
pub(in crate::agent) struct Engine {
    /// No retry barriers, repeat checkpoints, tool-stall stops or coaching text. The uncertain
    /// effects stop and the bounds on failed model replies stay.
    guards_off: bool,
    checkpoint: recovery_checkpoint::RecoveryCheckpoint,
    /// Failed normalized calls and all of their release dependencies, kept in one atomic table
    /// across continuations and compaction.
    barriers: retry_barriers::RetryBarriers,
    repeats: guard::RepeatGuard,
    investigation: investigation::InvestigationGuard,
    installs: crate::agent::behavior::failure_guidance::InstallAttempts,
    probes: guard::ProbeGuard,
    returned_reads: investigation::ReturnedReads,
    research: crate::agent::behavior::research::Research,
    /// Turn-wide evidence identities survive compaction: bookkeeping cannot make old evidence new.
    progress_observations: std::collections::BTreeSet<u64>,
    progress_checks: std::collections::BTreeSet<String>,
    progress_captures: std::collections::BTreeSet<(String, Option<String>)>,
    round_progress: RoundProgress,
    review_facts: (bool, bool),
    progress: super::turn::progress::ProgressLedger,
    /// One-shot adjacency, not a claim that the error caused the next inference.
    pub(in crate::agent) after_tool_error: bool,
    evidence_stall_limit: u32,
    evidence_this_round: bool,
    /// A file changed since the last round with independent evidence. Until a check verdict or an
    /// independent read grounds it, new shell output may just be the edited program's new output,
    /// so it does not count as evidence.
    mutation_since_evidence: bool,
    failure_this_round: bool,
    convergence_notice: Option<String>,
    authored_paths: std::collections::BTreeSet<std::path::PathBuf>,
    observed_verdict: Option<String>,
    pub recovery: turn_recovery::Recovery,
    uncertain: bool,
    /// Committed-content history and refused loop calls; deliberately not cleared by successful
    /// edits, reads or todos. A cycle steers the model and never ends the turn.
    cycles: mutation_cycles::MutationCycles,
    length_nudges: u32,
    length_stalled: u32,
    // Brent's online cycle detector: constant memory, no recent-history eviction horizon.
    length_anchor: Option<u64>,
    length_power: u64,
    length_distance: u64,
    length_cycle: bool,
    /// Consecutive failures per (tool, recovery kind). Feedback stays compact on repeats;
    /// controller admission and the shared stall budget enforce recovery, not longer prompts.
    /// Kept across continuations and compaction, like the other failure counters.
    failures: std::collections::BTreeMap<(String, &'static str), FailureStreak>,
}

#[derive(Default)]
struct FailureStreak {
    count: u32,
    obstacle: Option<[u8; 32]>,
}

/// Bound on distinct (tool, kind) failure streaks; past it the streaks are cleared and a repeat
/// is simply treated as a first failure again.
const MAX_FAILURE_STREAKS: usize = 64;

/// Aggregate execution progress for one assistant batch, independent of its call count.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::agent) enum RoundProgress {
    #[default]
    Neutral,
    Stalled,
    Productive,
}

/// State lifetimes are explicit: new instructions release old call restrictions; retries do not.
#[derive(Clone, Copy, Debug, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::agent) enum RecoveryTransition {
    Steering,
    AutomaticContinue,
    DirectedContinue,
}

pub(in crate::agent) enum Tick<R> {
    Again,
    Exhausted,
    Finished(R),
}

/// Like `?` for a fallible tick phase: propagate errors and return an early tick
/// before borrowing the controller for the next phase.
macro_rules! advance {
    ($phase:expr) => {
        match $phase? {
            std::ops::ControlFlow::Continue(value) => value,
            std::ops::ControlFlow::Break(tick) => return Ok(tick),
        }
    };
}
pub(in crate::agent) use advance;

/// A failed attempt blocks the current history. After a tool result changes it,
/// wait for meaningful growth unless the request would overflow.
#[derive(Default)]
pub(in crate::agent) struct CompactionRetry {
    blocked: bool,
    floor: Option<u64>,
}

impl CompactionRetry {
    pub fn with_floor(floor: Option<u64>) -> Self {
        Self {
            blocked: false,
            floor,
        }
    }

    pub fn ready(&self, tokens: u64, prompt_budget: u64) -> bool {
        !self.blocked && (tokens > prompt_budget || self.floor.is_none_or(|floor| tokens >= floor))
    }

    pub fn failed_at(&mut self, tokens: u64) -> u64 {
        let floor = tokens.saturating_add(crate::config::compaction::SPECULATION_LEAD_MIN_TOKENS);
        self.blocked = true;
        self.floor = Some(floor);
        floor
    }

    /// A rollover needs a new result, but no additional growth threshold.
    pub fn after_rollover(&mut self) {
        self.blocked = true;
        self.floor = None;
    }

    pub fn history_changed(&mut self) {
        self.blocked = false;
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

/// Role adapters translate the shared terminal policy into their report type.
pub(in crate::agent) trait Terminal {
    fn prevent_completion(&mut self, reason: &str);
}

/// `Engine::drive` refused an automatic continuation after a tool ended with uncertain effects.
/// Role adapters that can end a turn gracefully downcast it and stop with its message.
#[derive(Debug)]
pub(in crate::agent) struct UncertainRefusal;

impl std::fmt::Display for UncertainRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("automatic continuation refused after uncertain effects")
    }
}

impl std::error::Error for UncertainRefusal {}

#[derive(Debug)]
pub(in crate::agent) struct StalledRefusal(String);

impl std::fmt::Display for StalledRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for StalledRefusal {}

impl Engine {
    pub fn with_guards(enabled: bool) -> Self {
        Self {
            guards_off: !enabled,
            ..Self::default()
        }
    }

    pub fn reusable_reads(&self, visible: impl Fn(&str) -> bool) -> investigation::ReadReuse {
        self.returned_reads.reusable(visible)
    }

    pub fn printed_section(
        &mut self,
        call: &ToolCall,
        text: &str,
        visible: impl Fn(&str) -> bool,
    ) -> Option<String> {
        self.returned_reads.printed_section(call, text, visible)
    }

    pub fn research_cue(&self, capped: bool) -> Option<serde_json::Value> {
        self.research.cue(capped)
    }

    pub fn set_web_mode(&mut self, mode: Option<crate::agent::behavior::research::WebMode>) {
        self.research.set_web_mode(mode);
    }

    pub fn web_cue(&self, available: impl FnOnce() -> bool) -> Option<serde_json::Value> {
        self.research.web_cue(available)
    }

    pub fn note_research_reply(
        &mut self,
        messages: &[serde_json::Value],
        elapsed: std::time::Duration,
    ) {
        self.research.note_reply(messages, elapsed);
    }

    pub fn research_round(&mut self) {
        self.research.round();
    }

    /// Drain raw batch observations once. The parent adjusts admission failures before charging;
    /// the shared driver charges worker batches before another request can begin.
    pub fn take_round_progress(&mut self) -> RoundProgress {
        std::mem::take(&mut self.round_progress)
    }

    pub fn setback(&mut self, kind: super::turn::progress::Setback) -> super::turn::progress::Rung {
        self.progress.setback(kind)
    }

    pub fn record_progress(&mut self, progress: RoundProgress) -> super::turn::progress::Rung {
        use super::turn::progress::Rung;
        let grounded = std::mem::take(&mut self.evidence_this_round);
        let failed = std::mem::take(&mut self.failure_this_round);
        self.convergence_notice = None;
        if self.guards_off {
            // Unproductive tool rounds are not charged; failed model replies still are.
            if progress == RoundProgress::Productive {
                self.progress.progressed();
            }
            return self.progress.stop_reason().map_or(Rung::Retry, Rung::Stop);
        }
        if self
            .progress
            .repeated_barrier(progress == RoundProgress::Stalled && !grounded)
        {
            return Rung::Stop("Blocked: two consecutive rounds only repeated the same withheld failure. No retry ran. Inspect the original diagnostic and change the arguments or prerequisite before resuming. Completed effects are preserved.".into());
        }
        if grounded {
            self.mutation_since_evidence = false;
        }
        if let rung @ Rung::Stop(_) = self.progress.evidence_round(
            progress != RoundProgress::Neutral,
            grounded,
            self.evidence_stall_limit,
        ) {
            return rung;
        }
        let rung = if let Some(kind) = self.progress.tool_round(progress) {
            self.progress.setback(kind)
        } else {
            self.progress.stop_reason().map_or(Rung::Retry, Rung::Stop)
        };
        // Decide after all siblings settle. Deliver before the next request, not on a later
        // tool result that may be replaced by a read pointer or already show progress.
        if rung == Rung::Retry
            && progress != RoundProgress::Neutral
            && self.progress.hypothesis_due(self.evidence_stall_limit)
        {
            let pivot = if failed {
                "Use the first failing diagnostic to isolate one prerequisite or argument. Test the correction before retrying."
            } else if self.mutation_since_evidence {
                "Pause edits. Compare against the original input and run one focused check that distinguishes competing causes."
            } else {
                "Reuse the observations already returned. Identify one missing fact and inspect a different source that can resolve it."
            };
            self.convergence_notice = Some(format!(
                "<dial-notice kind=\"evidence_stall\">No new independent evidence or changed check verdict. Keep the original objective and acceptance criteria. {pivot} If blocked, report the missing prerequisite.</dial-notice>"
            ));
        }
        rung
    }

    pub fn take_convergence_notice(&mut self) -> Option<String> {
        self.convergence_notice.take()
    }

    pub fn set_evidence_stall_limit(&mut self, rounds: u32) {
        self.evidence_stall_limit = rounds;
    }

    pub fn note_check_verdict(&mut self, verdict: &str) {
        if self.observed_verdict.as_deref() != Some(verdict) {
            self.observed_verdict = Some(verdict.to_owned());
            self.evidence_this_round = true;
        }
    }

    /// Records every identity of one observation and reports whether any was new. Insertion is
    /// not short-circuited, so each row or scope of a find is remembered for later results.
    fn insert_progress_keys(&mut self, keys: Vec<u64>) -> bool {
        keys.into_iter().fold(false, |fresh, key| {
            self.progress_observations.insert(key) | fresh
        })
    }

    /// Settle a worker batch before any subsequent inference or final publication. A second drain
    /// is neutral, so parent settlement and the driver cannot charge the same batch twice.
    pub fn finish_tool_round(&mut self) -> anyhow::Result<()> {
        let progress = self.take_round_progress();
        match self.record_progress(progress) {
            super::turn::progress::Rung::Retry => Ok(()),
            super::turn::progress::Rung::Stop(reason) => Err(StalledRefusal(reason).into()),
        }
    }

    pub fn length(
        &mut self,
        requested: u32,
        window: u32,
        prompt: u64,
        model_max: Option<u32>,
        reply: &crate::llm::Reply,
    ) -> guard::LengthAction {
        let action = guard::recover_from_length(
            requested,
            window,
            prompt,
            model_max,
            reply,
            self.length_nudges,
        );
        if let guard::LengthAction::Nudge { partial, .. } = &action {
            use std::hash::{Hash, Hasher};
            const MAX_STALLED: u32 = 8;
            let advancing = partial.as_ref().is_some_and(|text| {
                let mut hash = std::collections::hash_map::DefaultHasher::new();
                for word in text.split_whitespace() {
                    word.hash(&mut hash);
                }
                let fingerprint = hash.finish();
                if self.length_cycle {
                    return false;
                }
                let Some(anchor) = self.length_anchor else {
                    self.length_anchor = Some(fingerprint);
                    self.length_power = 1;
                    return true;
                };
                self.length_distance = self.length_distance.saturating_add(1);
                if anchor == fingerprint {
                    // Once a recurrence is observed, changing partial fragments cannot hide it.
                    // Require a usable nontruncated reply within the remaining stall allowance.
                    self.length_cycle = true;
                    return false;
                }
                if self.length_distance >= self.length_power {
                    self.length_anchor = Some(fingerprint);
                    self.length_power = self.length_power.saturating_mul(2);
                    self.length_distance = 0;
                }
                true
            });
            if advancing {
                self.length_stalled = 0;
                self.length_nudges = 0;
            } else {
                self.length_stalled += 1;
                if self.length_stalled >= MAX_STALLED {
                    return guard::LengthAction::Incomplete("Stopped with incomplete work: repeated output truncation made no progress after bounded recovery. No partial tool calls were executed; completed effects and the conversation are kept; no completion was recorded.".into());
                }
            }
            self.length_nudges = self.length_nudges.saturating_add(1);
        }
        action
    }
    /// A usable, nontruncated answer or tool call re-arms length recovery. Empty or malformed
    /// replies do not hide an ongoing stall by alternating with truncated generations.
    pub fn length_recovered(&mut self, reply: &crate::llm::Reply) {
        if !reply.dropped_tool_call()
            && (!reply.text.trim().is_empty() || !reply.tool_calls.is_empty())
        {
            self.length_stalled = 0;
            self.length_nudges = 0;
            self.length_anchor = None;
            self.length_power = 0;
            self.length_distance = 0;
            self.length_cycle = false;
        }
    }
    /// The last truncated reply did not advance the output.
    pub fn length_stalling(&self) -> bool {
        self.length_stalled > 0
    }
    /// One lifecycle driver for foreground and worker adapters. Adapters supply admission,
    /// role-specific request preparation and persistence; they never own a second retry loop.
    pub fn drive<R: Terminal>(
        &mut self,
        mut advance: impl FnMut(&mut Self) -> anyhow::Result<Tick<R>>,
    ) -> anyhow::Result<Option<R>> {
        loop {
            // Adapters may publish before returning Finished, so enforce the shared budget before
            // entering them, never by rewriting a success after it was streamed or persisted.
            self.finish_tool_round()?;
            match advance(self)? {
                Tick::Finished(mut result) => {
                    if self.uncertain {
                        result.prevent_completion("Stopped because a tool ended with uncertain effects. Inspect affected state before retrying; completed effects were not rolled back or replayed.");
                    }
                    return Ok(Some(result));
                }
                Tick::Exhausted => return Ok(None),
                Tick::Again => {
                    if self.pending_refusal().is_some() {
                        return Err(UncertainRefusal.into());
                    }
                    self.finish_tool_round()?;
                }
            }
        }
    }
    pub fn pending_refusal(&self) -> Option<&'static str> {
        self.uncertain.then_some("This call was not executed: an earlier tool ended with uncertain effects. Inspect affected state before starting further actions.")
    }
    /// Reset execution-guard state for a turn transition while preserving `uncertain` safety
    /// boundaries across steering/coordination and preserving evidence across continuations.
    pub fn transition(&mut self, reason: RecoveryTransition) {
        self.probes.clear();
        match reason {
            RecoveryTransition::Steering => {
                self.reset_execution_guards_preserving_uncertainty();
            }
            RecoveryTransition::AutomaticContinue | RecoveryTransition::DirectedContinue => {
                // A retry changes the approach, not the evidence or committed-content history.
                self.recovery.reset();
            }
        }
    }

    fn reset_execution_guards_preserving_uncertainty(&mut self) {
        // Even a new instruction cannot turn an uninspected partial effect into permission.
        let uncertain = self.uncertain;
        *self = Self::with_guards(!self.guards_off);
        self.uncertain = uncertain;
    }
    pub fn rejection_at(&mut self, workspace: &Workspace, call: &ToolCall) -> Option<ToolOutput> {
        if self.guards_off {
            return None;
        }
        if !self.barriers.is_empty()
            && let Some(error) = self
                .barriers
                .active_diagnostic(workspace, call, &failed_identity(call))
                .or_else(|| {
                    self.barriers
                        .active_diagnostic(workspace, call, &process_identity(call)?)
                })
        {
            // The full diagnostic is already in the earlier result; quote enough to name the
            // cause, keeping its lines (compiler carets depend on them).
            let original = error
                .as_deref()
                .map(|error| {
                    let error = error.trim();
                    let mut quoted: String = error.chars().take(600).collect();
                    if quoted.len() < error.len() {
                        quoted.push('…');
                    }
                    format!(" Its original error was: {quoted}")
                })
                .unwrap_or_default();
            let hint = error
                .as_deref()
                .and_then(|error| malformed_command_hint(call, error))
                .unwrap_or_default();
            let mut output = ToolOutput::err(format!(
                "{RETRY_BARRIER_LEAD} this unchanged `{}` call already failed and was not executed again.{original}{hint} This is not a permission boundary. Change the arguments to fix that cause, or first change what the call depends on (an edit, an install or a started `jobs` job releases it). Do not resend it unchanged.",
                call.name
            ))
            .with_status(crate::runtime::execution::ToolStatus::Blocked)
            .with_effects(Effects::None);
            output.execution.retry_barrier = true;
            return Some(output);
        }
        if let Some(path) = self.cycles.blocked(&call_identity(call)) {
            return Some(ToolOutput::err(format!(
                "This call was not executed: it is one of the edits that kept returning `{}` to content it already had earlier in this turn. Read the file's current content, decide its final state, then make one different, complete edit (for example, write the full intended content) or continue with the rest of the task.",
                workspace.rel(path)
            ))
            .with_status(crate::runtime::execution::ToolStatus::Blocked)
            .with_effects(Effects::None));
        }
        self.checkpoint.rejection_at(workspace, call).map(|reason| {
            ToolOutput::err(reason)
                .with_status(crate::runtime::execution::ToolStatus::Blocked)
                .with_effects(Effects::None)
        })
    }
    /// Snapshot admission restrictions before experimental early reads can start.
    pub fn failed_calls(&self) -> std::collections::BTreeSet<[u8; 32]> {
        self.barriers.identities()
    }
    pub fn arm(&mut self, call: &ToolCall, advice: &str) {
        self.checkpoint.arm(call, advice);
    }
    pub fn review_facts(&self) -> (bool, bool) {
        self.review_facts
    }

    pub fn withheld_review_observation(&self, call: &ToolCall) -> Option<(bool, bool)> {
        self.checkpoint.withheld_observation(call).then(|| {
            let check = crate::agent::memory::selfplay::is_check_call(call);
            (!check && !environment_changing_shell(call), false)
        })
    }

    /// Observe actual effects before any output clipping or repetition elision. Unknown effects
    /// stop automatic continuation; retry coaching cannot turn uncertainty into permission.
    /// Committed paths are observed even when the tool reports a later error: an error does not
    /// undo a known commit. An edit loop is reported on this result and never ends the turn.
    pub fn settle(
        &mut self,
        workspace: &Workspace,
        call: &ToolCall,
        output: &mut ToolOutput,
        settlement: Settlement<'_>,
        holds_result: impl Fn(&str) -> bool,
    ) -> (Option<String>, Option<String>, Option<String>) {
        let Settlement {
            check_failed,
            task_changed,
            disable_probe_advice,
            eval_language,
            contract_failed,
            tool,
        } = settlement;
        self.review_facts = (false, false);
        let negative_probe = !contract_failed
            && !check_failed
            && output.is_error
            && crate::agent::behavior::failure_guidance::result_kind(call, output, check_failed)
                == crate::agent::behavior::failure_guidance::ResultKind::NegativeDiscovery;
        self.after_tool_error |= output.is_error && !negative_probe;
        self.progress.observe_barrier(
            crate::agent::behavior::failure_guidance::is_retry_barrier(output)
                .then(|| process_identity(call).unwrap_or_else(|| failed_identity(call))),
        );
        let original_diagnostic: String = output.text.chars().take(1600).collect();
        let classified = if negative_probe && !self.guards_off {
            output
                .text
                .push_str("\n[Probe returned false (exit 1); not verification.]");
            None
        } else if self.guards_off {
            None
        } else if contract_failed && outcome::effects(output) != Effects::Unknown {
            Some(
                if crate::agent::behavior::failure_guidance::is_retry_barrier(output) {
                    crate::agent::behavior::failure_guidance::RETRY_BARRIER
                } else {
                    crate::agent::behavior::failure_guidance::CALL_CONTRACT
                },
            )
        } else {
            crate::agent::behavior::failure_guidance::classify(call, output)
        };
        let status = crate::runtime::execution::ToolStatus::from_output(output);
        let shell_tree =
            (status.failed() && !negative_probe && output.execution.preflight_input.is_none())
                .then(|| crate::agent::verify::shared_runs::shell_tree(workspace, call))
                .flatten();
        let obstacle = if matches!(classified, Some(("tool_failure", _)))
            && output.execution.changed_paths.is_empty()
        {
            crate::agent::behavior::failure_guidance::obstacle(workspace.root(), call, output)
        } else {
            None
        };
        if !output.execution.changed_paths.is_empty() {
            // Committed file edits represent forward progress and reset prior failure streaks.
            self.failures.clear();
        }
        match classified {
            Some((kind, advice)) => {
                let verification_code_failure = matches!(
                    kind,
                    "verification_code" | "verification_failed_unclassified"
                );
                if self.failures.len() >= MAX_FAILURE_STREAKS
                    && !self.failures.contains_key(&(call.name.clone(), kind))
                {
                    self.failures.clear();
                }
                let streak = self.failures.entry((call.name.clone(), kind)).or_default();
                // A successful listing ends a streak, but cannot fix a missing program
                // or scratch root. Use the original barrier's lifetime, not adjacency.
                let subject = obstacle.map(|(key, _)| key);
                let prior = subject.as_ref().map_or(0, |key| {
                    self.barriers.prior_obstacles(key, shell_tree.as_deref())
                });
                if streak.obstacle != subject || (subject.is_some() && prior == 0) {
                    streak.count = 0;
                }
                streak.obstacle = subject;
                if verification_code_failure {
                    self.research.failed_check();
                    // Red test runs during normal edit/test iteration do not escalate failure streaks.
                    streak.count = 1;
                } else {
                    streak.count += 1;
                }
                let advice = obstacle
                    .filter(|_| prior == 1)
                    .map_or(advice, |(_, pivot)| pivot);
                let recovery = crate::agent::behavior::failure_guidance::report(
                    call,
                    output,
                    kind,
                    advice,
                    streak.count,
                );
                output.text.push_str(&recovery);
            }
            None => self.failures.retain(|(tool, _), _| *tool != call.name),
        }
        if outcome::effects(output) == Effects::Unknown {
            self.uncertain = true;
            self.round_progress = RoundProgress::Stalled;
            return (
                None,
                None,
                Some(format!(
                    "Stopped: `{}` ended with uncertain effects. Inspect affected state before retrying; completed effects were not rolled back or replayed.",
                    call.name
                )),
            );
        }
        let observation = self.cycles.observe(
            workspace,
            &output.execution.changed_paths,
            &call_identity(call),
        );
        if !self.guards_off
            && let Some((path, refused)) = &observation.cycle
        {
            let file = workspace.rel(path);
            output.text.push_str(&format!(
                "\n\n[Dial: edit loop] This edit returned `{file}` to content it already had at least twice before in this turn: recent edits to it are undoing each other. The change is applied and the turn continues. The {refused} edit call(s) that produced these alternating versions will be refused if repeated. Read `{file}` once, decide its final content, then either leave it as it is or make one different, complete edit, and continue with the rest of the task."
            ));
        }
        // Returning a file to content it already had is not progress and cannot clear recovery.
        let mutated = observation.novel;
        let resolved = !output.is_error
            && task_changed
            && call.name == "todo"
            && matches!(
                crate::agent::workflow::todo::requested_op(&call.arguments),
                Some("done" | "block")
            );
        self.research.observe(call, output, mutated || resolved);
        self.checkpoint.progress(
            call,
            !output.is_error && !check_failed,
            task_changed,
            mutated,
            &output.execution.changed_paths,
        );
        let succeeded = !output.is_error && !check_failed;
        if mutated && succeeded {
            self.barriers
                .release_for_change(&output.execution.changed_paths);
        } else if succeeded && status_is_ok(output) && environment_changing_shell(call) {
            // Installing a package or a header changes state no tracked path records. A failed
            // command with unknown dependencies may then succeed, so its barrier is released;
            // failures tied to known files still wait for those files to change.
            self.barriers.release_for_change(&[]);
        } else if succeeded
            && status_is_ok(output)
            && (starts_background_job(call) || job_lifecycle_change(call, output).is_some())
        {
            // A started or killed background service changes reachable process/network state the
            // same way: a probe or request refused before it changed may now succeed.
            self.barriers.release_for_service_start();
        }
        // Native refusals can themselves return complete source rows. Reuse those witnesses;
        // neither a marker in prose nor a successful read receipt grants retry readiness.
        let native_retry = matches!(call.name.as_str(), "edit" | "write")
            .then_some(output.execution.native_edit_retry.as_ref())
            .flatten();
        let witnessed = status == crate::runtime::execution::ToolStatus::Error
            && native_retry.is_some_and(|retry| {
                crate::tools::edit::hashline::native_edit_retry_ready(workspace, retry)
            });
        if self.guards_off {
            // Nothing is withheld, so there is no barrier to record or release.
        } else if status.failed() && !witnessed && !negative_probe {
            let identity = output
                .execution
                .process
                .as_ref()
                .filter(|p| p.completed_failure())
                .and_then(|_| process_identity(call))
                .unwrap_or_else(|| failed_identity(call));
            let eval = (call.name == "eval"
                && matches!(call.arguments["action"].as_str(), None | Some("eval")))
            .then(|| {
                let namespace = match call.arguments["language"]
                    .as_str()
                    .unwrap_or(eval_language.tag())
                {
                    "js" => Some(crate::runtime::execution::EvalNamespace::JavaScript),
                    "py" => Some(crate::runtime::execution::EvalNamespace::Python),
                    _ => None,
                };
                namespace.map(|namespace| (namespace, call_identity(call)))
            })
            .flatten();
            let job = background_job(call).map(|job| (job, call_identity(call)));
            let native_witness = native_retry
                .filter(|_| status == crate::runtime::execution::ToolStatus::Error)
                .cloned();
            let access_targets = inaccessible_read_targets(workspace, call, &output.text);
            let access =
                (!access_targets.is_empty()).then(|| (call_identity(call), access_targets));
            let browser =
                browser_server(call).map(|server| (server.to_owned(), call_identity(call)));
            output.text.push_str(RETRY_BARRIER_NOTICE);
            let mut targets = recovery_checkpoint::declared_targets(workspace, call);
            targets.extend(output.execution.preflight_input.iter().cloned());
            let file_targets = (!targets.is_empty()).then(|| {
                if call.name != "read" && native_retry.is_some() {
                    output.text.push_str(" Complete native witnesses for every required current source range release this call.");
                }
                let versions = targets
                    .iter()
                    .map(|path| workspace.retry_identity(&workspace.rel(path)))
                    .collect();
                retry_barriers::FileTargets {
                    paths: targets,
                    versions,
                }
            });
            self.barriers.record(
                identity,
                retry_barriers::FailureRecord {
                    diagnostic: Some(original_diagnostic),
                    obstacle: obstacle.map(|(key, _)| key),
                    shell_tree,
                    file_targets,
                    native_witness,
                    access,
                    eval,
                    job,
                    browser,
                },
            );
        } else if status == crate::runtime::execution::ToolStatus::Ok {
            if call.name == "eval"
                && let Some(namespace) = output.execution.namespace_reset
            {
                for key in self.barriers.release_eval_namespace(namespace) {
                    self.checkpoint.release_key(&key);
                }
            }
            if let Some(job) = job_lifecycle_change(call, output) {
                for key in self.barriers.release_job_lifecycle(job.as_deref()) {
                    self.checkpoint.release_key(&key);
                }
            }
            if let Some(server) = browser_server(call) {
                for key in self.barriers.release_browser(server) {
                    self.checkpoint.release_key(&key);
                }
            }
            self.barriers.release_ready_witnesses(workspace);
            if call.name == "request_directory" {
                for key in self.barriers.release_granted_access(workspace) {
                    self.checkpoint.release_key(&key);
                }
            }
        }
        // Duplicate memory may only cite results the model still sees in full.
        self.investigation.retain_visible(&holds_result);
        let (duplicate, repeat, stop) = if self.guards_off {
            (None, None, None)
        } else {
            self.checkpoint.observe_at(
                workspace,
                call,
                output,
                &mut self.investigation,
                &mut self.repeats,
            )
        };
        // An identical re-read is answered with a pointer as its replacement body. The output keeps
        // the real result, so artifacts and evidence still describe what the tool returned, and the
        // pointer is never recorded as an observation of its own.
        let pointer = self
            .returned_reads
            .settle_output(call, output, holds_result);
        let duplicate = pointer.or(duplicate);
        let shell_check = crate::agent::memory::selfplay::is_check_call(call);
        let successful = status == crate::runtime::execution::ToolStatus::Ok
            && !output.is_error
            && !check_failed
            && (!shell_check
                || crate::agent::verify::verification::classify_output(None, output, false)
                    == crate::agent::verify::verification::CheckStatus::Passed);
        self.failure_this_round |= status.failed() || output.is_error || check_failed;
        if mutated {
            self.mutation_since_evidence = true;
            // A new committed version permits real verification of that version, even if a check
            // returns the same success text. A revert/no-op does not reopen the evidence window.
            self.progress_observations.clear();
            self.progress_checks.clear();
        }
        let observation = progress_observation(call, tool);
        let observed = successful
            && output.execution.changed_paths.is_empty()
            && duplicate.is_none()
            && repeat.is_none()
            && observation
            && output.execution.captures.is_empty()
            && self.insert_progress_keys(investigation::progress_keys(
                call,
                &output.text,
                output.data.as_ref(),
            ));
        // Native receipts identify the pixels and target, not changing labels, timestamps or
        // model arguments. A successful input action may also return a genuine new observation.
        let mut captured = false;
        if successful {
            for capture in &output.execution.captures {
                captured |= self
                    .progress_captures
                    .insert((capture.sha256.clone(), capture.target.clone()));
            }
        }
        // Only the focused-check owner's actual passing runs count, not a no-op selection or
        // reused receipt. Changing prediction arguments or prose cannot make the same check new.
        let mut verified = false;
        if successful && call.name == crate::agent::verify::verify_tool::NAME {
            for result in output
                .data
                .as_ref()
                .and_then(|data| data["results"].as_array())
                .into_iter()
                .flatten()
            {
                if result["status"] == "passed"
                    && result["ran"] == true
                    && result["reused"] == false
                    && let Some(command) = result["command"].as_str()
                {
                    verified |= self.progress_checks.insert(command.to_owned());
                }
            }
        }
        self.review_facts = (
            observation && !mutated && !shell_check && !environment_changing_shell(call),
            mutated || observed || verified || captured || resolved,
        );
        if mutated || observed || verified || captured {
            self.round_progress = RoundProgress::Productive;
        } else if self.round_progress != RoundProgress::Productive
            && (!successful
                || duplicate.is_some()
                || repeat.is_some()
                || observation
                || !output.execution.captures.is_empty())
        {
            self.round_progress = RoundProgress::Stalled;
        }
        let authored_read = call.name == "read"
            && call.arguments["path"]
                .as_str()
                .and_then(|path| workspace.resolve(path).ok())
                .is_some_and(|path| self.authored_paths.contains(&path));
        // A read-only shell inspection (no check, no file change, novel output) is independent
        // evidence while nothing has been edited since the last grounded round: investigating
        // a disk image or a process with `od`/`grep` learns something new every round. After an
        // edit, new shell output may only reflect that edit, so it must be grounded first.
        let independent_shell =
            call.name == "bash" && !shell_check && !self.mutation_since_evidence;
        self.evidence_this_round |=
            captured || (observed && (call.name != "bash" || independent_shell) && !authored_read);
        self.authored_paths
            .extend(output.execution.changed_paths.iter().cloned());
        let verdict = if shell_check {
            Some(
                serde_json::to_value(crate::agent::verify::verification::classify_output(
                    None, output, false,
                ))
                .ok()
                .and_then(|value| value.as_str().map(str::to_owned))
                .unwrap_or_else(|| "unverified".into()),
            )
        } else if call.name == crate::agent::verify::verify_tool::NAME {
            output
                .data
                .as_ref()
                .and_then(|data| data["results"].as_array())
                .filter(|results| !results.is_empty())
                .map(|results| {
                    results
                        .iter()
                        .map(|result| result["status"].as_str().unwrap_or("unverified"))
                        .collect::<Vec<_>>()
                        .join(",")
                })
        } else {
            None
        };
        if let Some(verdict) = verdict
            && self.observed_verdict.as_ref() != Some(&verdict)
        {
            self.observed_verdict = Some(verdict);
            self.evidence_this_round = true;
        }
        // Advisory only, after progress accounting: never replace results, withhold calls,
        // manufacture progress or change the retry budget based on this notice.
        let advice = if self.guards_off
            || disable_probe_advice
            || resolved
            || captured
            || contract_failed
            || !output.execution.changed_paths.is_empty()
        {
            self.probes.clear();
            None
        } else {
            self.probes.observe(call, output)
        };
        if let Some(advice) = advice
            && duplicate.is_none()
            && repeat.is_none()
        {
            output.text.push_str(advice);
        }
        if !self.guards_off
            && !contract_failed
            && let Some(hint) = self.installs.observe(call, output)
        {
            output.text.push_str(&hint);
        }
        // Keep duplicate accounting and retry barriers even when coaching would be larger
        // than a successful read's model-visible source, including compact file handles.
        let duplicate = duplicate.filter(|body| {
            if call.name != "read"
                || status != crate::runtime::execution::ToolStatus::Ok
                || output.is_error
            {
                return true;
            }
            let model = crate::agent::window::file_handles::model_result(workspace, call, body);
            let source =
                crate::agent::window::file_handles::model_result(workspace, call, &output.text);
            model.len() < source.len()
        });
        (duplicate, repeat, stop)
    }

    /// Compaction releases duplicate observations and pointers so successful reads can return
    /// their full content again. Failed-operation identities, failure counters and edit-cycle
    /// history remain: shortening history is not a repair.
    pub fn evidence_compacted(&mut self) {
        self.probes.clear();
        self.investigation.forget();
        self.returned_reads = Default::default();
        self.checkpoint.forget_evidence();
    }

    /// Compaction that retains a verbatim recent tail keeps duplicate and read-reuse memory for
    /// results still shown in full, while dropping pointers to summarized or pruned history.
    pub fn evidence_compacted_retaining(&mut self, still_full: impl Fn(&str) -> bool) {
        self.probes.clear();
        self.investigation.compact_retaining(&still_full);
        self.returned_reads.retain_visible(&still_full);
        self.checkpoint.forget_evidence();
    }
}

/// Capture only read paths whose actual failure was a workspace access boundary. The error is
/// produced by workspace resolution, not inferred from arbitrary tool output or grant text.
fn inaccessible_read_targets(workspace: &Workspace, call: &ToolCall, text: &str) -> Vec<String> {
    if call.name != "read" {
        return Vec::new();
    }
    let paths = call.arguments["path"].as_str().into_iter().chain(
        call.arguments["paths"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str()),
    );
    let mut targets = Vec::new();
    for path in paths {
        let mut candidate = path;
        loop {
            if let Err(error) = workspace.resolve(candidate)
                && (error.contains(Workspace::OUTSIDE_WORKSPACE_ASK_HINT)
                    || error.contains(Workspace::PROTECTED_STORAGE_REFUSAL))
                && text.contains(&error)
            {
                targets.push(candidate.to_owned());
                break;
            }
            let Some((prefix, _)) = candidate.rsplit_once(':') else {
                break;
            };
            candidate = prefix;
        }
    }
    targets
}

/// Normalized identity shared with the recovery checkpoint, so equivalent retries match.
fn call_identity(call: &ToolCall) -> String {
    format!("{}\0{}", call.name, guard::normalized_arguments(call))
}

/// Keep identities, not potentially large scripts, for every failed call in this turn.
pub(in crate::agent) fn failed_identity(call: &ToolCall) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    Sha256::digest(call_identity(call).as_bytes()).into()
}

/// Only a completed nonzero exit proves output focus could not be the
/// failure. Never merge a rejected focus specification with a corrected one.
fn process_identity(call: &ToolCall) -> Option<[u8; 32]> {
    use sha2::{Digest, Sha256};
    if call.name != "bash" {
        return None;
    }
    let mut args = guard::normalized_arguments(call);
    args.as_object_mut()?.remove("output");
    if let Some(command) = args["command"].as_str()
        && let Some(chain) = crate::agent::safety::approval::literal_chain(command)
    {
        args["command"] = serde_json::json!(chain);
    }
    Some(Sha256::digest(format!("failed-process\0{args}")).into())
}
/// A successful `bash` command that is not a plain inspection may change environment state
/// (installed packages, headers, services) that no tracked path records.
fn environment_changing_shell(call: &ToolCall) -> bool {
    call.name == "bash"
        && call.arguments["command"]
            .as_str()
            .is_some_and(crate::agent::safety::approval::opaque_shell_effect)
}

/// The MCP server prefix of a browser tool call, such as `mcp__playwright`.
fn browser_server(call: &ToolCall) -> Option<&str> {
    let (server, tool) = call.name.rsplit_once("__")?;
    (server.starts_with("mcp__") && tool.starts_with("browser_")).then_some(server)
}

/// The managed job a `bg` call names, other than a listing.
fn background_job(call: &ToolCall) -> Option<String> {
    if call.name != "bg" || call.arguments["action"] == "list" {
        return None;
    }
    call.arguments["name"]
        .as_str()
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
}

/// A successful `bg` call that changed a job's lifecycle: `Some(Some(name))` for a start or kill
/// of one job, `Some(None)` for `kill all`. Observations change no job state.
fn job_lifecycle_change(call: &ToolCall, output: &ToolOutput) -> Option<Option<String>> {
    if call.name != "bg" || output.is_error {
        return None;
    }
    match call.arguments["action"].as_str()? {
        "kill" if call.arguments["all"] == true => Some(None),
        "start" => output
            .data
            .as_ref()
            .and_then(|data| data["job"]["name"].as_str())
            .map(str::to_owned)
            .or_else(|| background_job(call))
            .map(Some),
        "kill" => background_job(call).map(Some),
        _ => None,
    }
}
/// A `bg` call that starts a job (success is checked by the caller).
fn starts_background_job(call: &ToolCall) -> bool {
    call.name == "bg" && call.arguments["action"] == "start"
}
fn status_is_ok(output: &ToolOutput) -> bool {
    crate::runtime::execution::ToolStatus::from_output(output)
        == crate::runtime::execution::ToolStatus::Ok
}

mod retry_barriers;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod evidence_tests;

#[cfg(test)]
mod length_tests;

#[cfg(test)]
mod research_tests;
