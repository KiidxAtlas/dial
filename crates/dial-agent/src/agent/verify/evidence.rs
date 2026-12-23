//! Controller-observed check evidence, scoped to the effects it actually covered.
//! History/baselines are diagnostics; only latest-revision observations earn outcome credit.
use super::verification::{CheckStatus, FocusedCheck};
use serde::Serialize;
use std::collections::BTreeMap;

pub(in crate::agent) type Revision = [u64; 3];

/// Model-registered reproductions per turn (`check` `repro`).
pub(in crate::agent) const MAX_REPROS: usize = 4;

/// Call-id prefix of controller-run checks (`run_focused_check`: `check` and the completion gate).
pub(in crate::agent) const FOCUSED_CHECK_CALL: &str = "focused-check:";

#[derive(Clone, Serialize)]
struct Observation {
    call_id: String,
    status: CheckStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    unverified_reason: Option<String>,
    revision: Revision,
    /// Original execution revision never changes on reuse.
    #[serde(skip_serializing_if = "Option::is_none")]
    validated_revision: Option<Revision>,
    invalidated: bool,
    #[serde(skip)]
    inputs: Option<super::inputs::Snapshot>,
    #[serde(skip)]
    input_check: Option<FocusedCheck>,
    behavioral: bool,
    diagnostic: Option<String>,
    #[serde(skip)]
    foreign_paths: Vec<String>,
    /// Canonical immutable manifest for this observation's native captured log, if retained.
    evidence_ref: Option<String>,
}

impl Observation {
    fn current(&self, revision: Revision) -> bool {
        !self.invalidated && self.validated_revision.unwrap_or(self.revision) == revision
    }

    fn syntax_only(&self) -> bool {
        self.call_id
            .strip_prefix(FOCUSED_CHECK_CALL)
            .is_some_and(is_syntax_only_check)
    }
}

/// Controller-run history of one registered reproduction. Model `bash` runs of the same text are
/// ordinary observations, not reproduction evidence.
#[derive(Clone, Copy, Default)]
struct Reproduction {
    last_failed: Option<Revision>,
    /// Status, full evidence revision, and reproduction-excluded change identity.
    last: Option<(CheckStatus, Revision, Revision)>,
}

/// Where a registered reproduction stands at a revision. Only `Fixed` earns behavioral credit;
/// `NotPassing` and `Stale` withhold all behavioral credit, like a failing configured behavioral check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::agent) enum ReproState {
    NotShownToReproduce,
    NotPassing,
    Stale,
    NotShownFixed,
    Fixed,
}

impl ReproState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotShownToReproduce => "not_shown_to_reproduce",
            Self::NotPassing => "not_passing",
            Self::Stale => "stale",
            Self::NotShownFixed => "not_shown_fixed",
            Self::Fixed => "fixed",
        }
    }

    pub fn describe(self) -> &'static str {
        match self {
            Self::NotShownToReproduce => {
                "not shown to reproduce (no code failure observed this turn); no behavioral credit"
            }
            Self::NotPassing => "reproduces the bug; not passing yet",
            Self::Stale => "stale; rerun it after the latest change",
            Self::NotShownFixed => {
                "passed with no change since it last failed; no behavioral credit"
            }
            Self::Fixed => {
                "failed before a change and passes now; behavioral credit at the current edits"
            }
        }
    }
}

/// Identity of one controller-observed code failure, awaiting a later run of its check.
#[derive(Clone, Debug, PartialEq, Eq)]
struct FailureLink {
    call_id: String,
    revision: Revision,
}

/// What separates a failed run from the same check's later run. Revision inequality alone is not
/// an edit: shell and extension effects move their own counters without a checkpointed edit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::agent) enum ChangeLink {
    /// Same revision and passing: the failure did not reproduce. No change is claimed.
    NoLongerReproduced,
    /// The checkpointed edit counter moved. This says the check ran after edits, not which edit fixed it.
    CheckedAfterCheckpointedEdits,
    /// Only uncertain shell or extension effects moved. Not an edit.
    CheckedAfterUncertainEffectsOnly,
}

/// A same-check verdict linked to the failure it reruns, with both run identities and revisions.
/// The first edit revision is not tracked, so no per-edit attribution is claimed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(in crate::agent) struct LinkedVerdict {
    pub command: String,
    pub failed_call_id: String,
    pub failed_revision: Revision,
    pub rerun_call_id: String,
    pub rerun_revision: Revision,
    pub verdict: CheckStatus,
    pub change: ChangeLink,
    pub checkpointed_edits_since_failure: u64,
    pub uncertain_effects_since_failure: u64,
}

#[derive(Default)]
pub(in crate::agent) struct Ledger {
    latest: BTreeMap<String, Observation>,
    baseline: BTreeMap<String, Observation>,
    /// Pending code failures awaiting the next run of the same command; unresolved means unknown.
    failure_links: BTreeMap<String, FailureLink>,
    /// Turn-scoped: the ledger is rebuilt with `StepChecks` at every user turn.
    repros: Vec<FocusedCheck>,
    reproductions: BTreeMap<String, Reproduction>,
}

impl Ledger {
    pub fn observe(
        &mut self,
        command: &str,
        call_id: &str,
        status: CheckStatus,
        revision: Revision,
        behavioral: bool,
    ) {
        self.observe_with_fix_revision(command, call_id, status, revision, behavioral, revision);
    }

    /// Link an actual run's verdict to the pending failure of the same command. Reuse never
    /// reaches here. A passing run at the failed revision records non-reproduction. A run after
    /// any revision change records what changed. A non-passing run at the failed revision keeps
    /// the failure pending. Any new code failure becomes the pending identity.
    pub fn link_verdict(
        &mut self,
        command: &str,
        call_id: &str,
        status: CheckStatus,
        revision: Revision,
    ) -> Option<LinkedVerdict> {
        let linked = self.failure_links.get(command).and_then(|prior| {
            let change = if prior.revision == revision {
                (status == CheckStatus::Passed).then_some(ChangeLink::NoLongerReproduced)?
            } else if prior.revision[0] != revision[0] {
                ChangeLink::CheckedAfterCheckpointedEdits
            } else {
                ChangeLink::CheckedAfterUncertainEffectsOnly
            };
            let uncertain = |r: Revision| r[1].saturating_add(r[2]);
            Some(LinkedVerdict {
                command: command.to_owned(),
                failed_call_id: prior.call_id.clone(),
                failed_revision: prior.revision,
                rerun_call_id: call_id.to_owned(),
                rerun_revision: revision,
                verdict: status,
                change,
                checkpointed_edits_since_failure: revision[0].saturating_sub(prior.revision[0]),
                uncertain_effects_since_failure: uncertain(revision)
                    .saturating_sub(uncertain(prior.revision)),
            })
        });
        if status == CheckStatus::CodeFailed {
            self.failure_links.insert(
                command.to_owned(),
                FailureLink {
                    call_id: call_id.to_owned(),
                    revision,
                },
            );
        } else if linked.is_some() {
            self.failure_links.remove(command);
        }
        linked
    }

    /// Reproduction attempts invalidate older evidence, but are not fixes in their own right.
    pub fn observe_with_fix_revision(
        &mut self,
        command: &str,
        call_id: &str,
        status: CheckStatus,
        revision: Revision,
        behavioral: bool,
        fix_revision: Revision,
    ) {
        if call_id.starts_with(FOCUSED_CHECK_CALL) && self.is_repro(command) {
            let entry = self.reproductions.entry(command.to_owned()).or_default();
            entry.last = Some((status, revision, fix_revision));
            if status == CheckStatus::CodeFailed {
                entry.last_failed = Some(fix_revision);
            }
        }
        self.latest.insert(
            command.to_owned(),
            Observation {
                call_id: call_id.to_owned(),
                status,
                unverified_reason: None,
                revision,
                validated_revision: None,
                invalidated: false,
                inputs: None,
                input_check: None,
                behavioral,
                diagnostic: None,
                foreign_paths: Vec::new(),
                evidence_ref: None,
            },
        );
    }

    pub(super) fn bind_evidence_ref(&mut self, command: &str, reference: Option<String>) {
        if let Some(observation) = self.latest.get_mut(command) {
            observation.evidence_ref = reference;
        }
    }

    pub(super) fn evidence_ref(&self, command: &str) -> Option<&str> {
        self.latest.get(command)?.evidence_ref.as_deref()
    }

    pub(super) fn bind_unverified_reason(&mut self, command: &str, reason: Option<String>) {
        if let Some(observation) = self.latest.get_mut(command)
            && observation.status == CheckStatus::Unverified
        {
            observation.unverified_reason = reason;
        }
    }

    pub(super) fn unverified_reason(&self, command: &str) -> Option<&str> {
        self.latest.get(command)?.unverified_reason.as_deref()
    }

    pub(super) fn bind_inputs(&mut self, check: &FocusedCheck, inputs: super::inputs::Snapshot) {
        if let Some(observation) = self.latest.get_mut(&check.command)
            && observation.status == CheckStatus::Passed
        {
            observation.inputs = Some(inputs);
            observation.input_check = Some(check.clone());
        }
    }

    pub(super) fn has_inputs(&self, command: &str) -> bool {
        self.latest
            .get(command)
            .is_some_and(|o| o.inputs.is_some() && !o.invalidated)
    }

    pub(super) fn invalidate_inputs(&mut self) {
        for observation in self.latest.values_mut().filter(|o| o.inputs.is_some()) {
            observation.invalidated = true;
        }
    }

    pub(super) fn observed_revision(&self, command: &str) -> Option<Revision> {
        self.latest.get(command).map(|o| o.revision)
    }

    pub(super) fn input_checks(&self) -> Vec<FocusedCheck> {
        self.latest
            .values()
            .filter_map(|observation| observation.input_check.clone())
            .collect()
    }

    /// A failed/unknown revalidation is sticky until a real execution supplies new evidence.
    /// Returns whether the observation is invalid, including a prior failed revalidation.
    pub(super) fn validate_inputs(
        &mut self,
        command: &str,
        inputs: Option<&super::inputs::Snapshot>,
        revision: Revision,
    ) -> bool {
        let Some(observation) = self.latest.get_mut(command) else {
            return false;
        };
        let valid = inputs.is_some()
            && observation.inputs.as_ref() == inputs
            && observation.revision[1..] == revision[1..];
        observation.invalidated |= !valid;
        observation.invalidated
    }

    pub(super) fn reuse_inputs(
        &mut self,
        command: &str,
        inputs: &super::inputs::Snapshot,
        revision: Revision,
    ) -> bool {
        if self.is_repro(command) {
            return false;
        }
        self.validate_inputs(command, Some(inputs), revision);
        let Some(observation) = self.latest.get_mut(command) else {
            return false;
        };
        if observation.invalidated
            || observation.status != CheckStatus::Passed
            || observation.inputs.as_ref() != Some(inputs)
        {
            return false;
        }
        observation.validated_revision = Some(revision);
        true
    }

    /// Keep a bounded, exact diagnostic identity rather than comparing exit status alone.
    /// Oversized/empty output is not enough evidence to suppress a potentially new failure.
    pub fn diagnose(&mut self, command: &str, output: &str) {
        if let Some(observation) = self.latest.get_mut(command) {
            observation.diagnostic = (!output.trim().is_empty() && output.len() <= 65_536)
                .then(|| dial_core::sha256_hex(output.as_bytes()));
        }
    }

    pub(super) fn bind_foreign_paths(&mut self, command: &str, paths: Vec<String>) {
        if let Some(observation) = self.latest.get_mut(command) {
            observation.foreign_paths = paths;
        }
    }

    pub(super) fn foreign_paths(&self, command: &str, revision: Revision) -> Option<&[String]> {
        let observation = self.latest.get(command)?;
        (observation.current(revision) && !observation.foreign_paths.is_empty())
            .then_some(&observation.foreign_paths)
    }

    /// Baselines stay visible, but unchanged failures outside declared behavioral/repro scope
    /// must not manufacture unrelated repair assignments. Unknown or changed diagnostics remain
    /// conservative: they can never be suppressed merely because the baseline also failed.
    pub fn unchanged_unrelated_failure(&self, command: &str) -> bool {
        let (Some(before), Some(now)) = (self.baseline.get(command), self.latest.get(command))
        else {
            return false;
        };
        !now.behavioral
            && !self.is_repro(command)
            && before.status == CheckStatus::CodeFailed
            && now.status == CheckStatus::CodeFailed
            && before.diagnostic.is_some()
            && before.diagnostic == now.diagnostic
    }

    /// Check subprocesses may themselves advance an uncheckpointed-effect epoch. Bind their
    /// observation after the owner settles that same call, never after some unrelated mutation.
    pub fn settle_call(&mut self, call_id: &str, revision: Revision) {
        for observation in self.latest.values_mut().filter(|o| o.call_id == call_id) {
            observation.revision = revision;
        }
    }

    pub fn capture_baseline(&mut self) {
        self.baseline = self.latest.clone();
    }

    /// The lazy form of [`Self::capture_baseline`] for one command, called before a new
    /// observation replaces the latest one: a latest observation made before any effect of the
    /// instruction (revision zero) becomes the baseline, even without `automatic_checks`. A run is
    /// never its own baseline, and later observations never replace one, so a turn's own failure
    /// cannot become "pre-existing".
    pub fn capture_baseline_of(&mut self, command: &str) {
        if !self.baseline.contains_key(command)
            && let Some(observation) = self.latest.get(command)
            && observation.revision == [0; 3]
        {
            self.baseline
                .insert(command.to_owned(), observation.clone());
        }
    }

    /// The status recorded for `command` before this instruction's first effect, if one was.
    pub fn baseline_status(&self, command: &str) -> Option<CheckStatus> {
        self.baseline
            .get(command)
            .map(|observation| observation.status)
    }

    /// Commands that passed at baseline (before the turn's first effect) and are no longer
    /// passing at `revision`, paired with their current status label (`"stale"`, `"failed"`, etc.).
    pub fn baseline_passing_regressions(&self, revision: Revision) -> Vec<(String, &'static str)> {
        self.baseline
            .iter()
            .filter(|(_, obs)| obs.status == CheckStatus::Passed)
            .filter_map(|(command, _)| {
                let status = self.current_status(command, revision);
                (status != "passed").then(|| (command.clone(), status))
            })
            .collect()
    }

    /// All distinct check commands observed at baseline or during the turn, sorted deterministically.
    pub fn observed_commands(&self) -> Vec<String> {
        let mut set = std::collections::BTreeSet::new();
        for key in self.baseline.keys().chain(self.latest.keys()) {
            set.insert(key.clone());
        }
        set.into_iter().collect()
    }

    /// Register or replace (same name) a reproduction. A replacement starts with no history, so
    /// a corrected command must fail again before it can earn credit. Returns the replaced check.
    pub fn register_repro(&mut self, check: FocusedCheck) -> Result<Option<FocusedCheck>, String> {
        if let Some(existing) = self.repros.iter_mut().find(|r| r.name == check.name) {
            let old = std::mem::replace(existing, check);
            self.reproductions.remove(&old.command);
            // A withdrawn command is no longer evidence of anything; do not leave it as stale.
            self.latest.remove(&old.command);
            return Ok(Some(old));
        }
        if self.repros.len() >= MAX_REPROS {
            return Err(format!(
                "at most {MAX_REPROS} reproductions per turn; reuse a name to replace one"
            ));
        }
        self.repros.push(check);
        Ok(None)
    }

    /// Withdraw a reproduction entirely: no registration, history or latest evidence remains.
    pub fn withdraw_repro(&mut self, command: &str) {
        self.repros.retain(|check| check.command != command);
        self.reproductions.remove(command);
        self.latest.remove(command);
    }

    pub fn repros(&self) -> &[FocusedCheck] {
        &self.repros
    }

    pub fn is_repro(&self, command: &str) -> bool {
        self.repros.iter().any(|check| check.command == command)
    }

    /// A shell observation can replace `latest`, but cannot settle a failed reproduction.
    pub(super) fn needs_failure_rerun(&self, command: &str) -> bool {
        self.latest_status(command) == Some(CheckStatus::CodeFailed)
            || matches!(
                self.reproductions.get(command).and_then(|repro| repro.last),
                Some((CheckStatus::CodeFailed, _, _))
            )
    }

    /// Credit needs a controller-observed code failure before an outside change and a
    /// controller-observed pass at `revision`. Reproduction effects alone are not a fix.
    pub fn repro_state(&self, command: &str, revision: Revision) -> ReproState {
        let history = self.reproductions.get(command).copied().unwrap_or_default();
        let Some(failed) = history.last_failed else {
            return ReproState::NotShownToReproduce;
        };
        match history.last {
            None => ReproState::Stale,
            Some((_, observed, _)) if observed != revision => ReproState::Stale,
            Some((status, _, _)) if status != CheckStatus::Passed => ReproState::NotPassing,
            Some((_, _, fixed)) if failed == fixed => ReproState::NotShownFixed,
            Some(_) => ReproState::Fixed,
        }
    }

    /// Every configured behavioral check and every reproduction shown to fail must pass at
    /// `revision`; each reproduction fixed across a change adds one.
    pub fn passing_behavioral(&self, revision: Revision) -> usize {
        let behavioral: Vec<_> = self
            .latest
            .iter()
            .filter(|(command, o)| o.behavioral && !self.is_repro(command))
            .map(|(_, o)| o)
            .collect();
        if behavioral
            .iter()
            .any(|o| !o.current(revision) || o.status != CheckStatus::Passed)
        {
            return 0;
        }
        let mut fixed = 0;
        for check in &self.repros {
            match self.repro_state(&check.command, revision) {
                ReproState::Fixed => fixed += 1,
                ReproState::NotShownToReproduce | ReproState::NotShownFixed => {}
                ReproState::NotPassing | ReproState::Stale => return 0,
            }
        }
        behavioral.len() + fixed
    }

    /// The most recent status recorded for `command` at any revision (`check failed_only`).
    pub fn latest_status(&self, command: &str) -> Option<CheckStatus> {
        self.latest
            .get(command)
            .map(|observation| observation.status)
    }

    /// Missing and old observations are not interchangeable with a current passing result.
    pub fn current_status(&self, command: &str, revision: Revision) -> &'static str {
        match self.latest.get(command) {
            None => "not_observed",
            Some(observation) if !observation.current(revision) => "stale",
            Some(observation) => match observation.status {
                CheckStatus::Passed => "passed",
                CheckStatus::CodeFailed => "code_failed",
                CheckStatus::FailedUnknownCause => "failed_unknown_cause",
                CheckStatus::EnvironmentUnavailable => "environment_unavailable",
                CheckStatus::PermissionDenied => "permission_denied",
                CheckStatus::Cancelled => "cancelled",
                CheckStatus::TimedOut => "timed_out",
                CheckStatus::Unverified => "unverified",
            },
        }
    }

    pub fn status_detail(&self, command: &str, revision: Revision) -> String {
        let status = self.current_status(command, revision);
        if status != "stale" {
            return status.to_owned();
        }
        let reason = if self.latest.get(command).is_some_and(|o| o.invalidated) {
            "declared inputs could not be revalidated unchanged"
        } else {
            "recorded before later effects"
        };
        format!("{status}: {reason}")
    }

    /// Controller-run checks (including acceptance and reproduction) passing on the current
    /// revision, other than parse- or compile-only checks (`python AST:`, `cargo check:`), which
    /// show the file loads, not that it does what was asked. Direct shell calls have their own
    /// declared-check receipt; conventional runner names alone can inform diagnostics but cannot
    /// satisfy unattended verification.
    pub fn current_focused_behavior_pass(&self, revision: Revision) -> bool {
        self.latest.values().any(|o| {
            o.call_id.starts_with(FOCUSED_CHECK_CALL)
                && !o.syntax_only()
                && o.current(revision)
                && o.status == CheckStatus::Passed
        })
    }
    /// Commands the model attached to its own edits (`acceptance`) that pass at `revision`. When
    /// these are the only focused passes, nothing the project wrote has judged the result.
    pub fn only_acceptance_passes(&self, revision: Revision) -> Option<Vec<&str>> {
        self.latest
            .iter()
            .filter(|(_, o)| {
                o.call_id.starts_with(FOCUSED_CHECK_CALL)
                    && !o.syntax_only()
                    && o.current(revision)
                    && o.status == CheckStatus::Passed
            })
            .map(|(command, o)| {
                o.call_id[FOCUSED_CHECK_CALL.len()..]
                    .starts_with(super::verify_tool::ACCEPTANCE_PREFIX)
                    .then_some(command.as_str())
            })
            .collect()
    }
    pub fn snapshot(&self, revision: Revision) -> serde_json::Value {
        let current: Vec<_> = self
            .latest
            .values()
            .filter(|o| o.current(revision))
            .collect();
        let reproductions: Vec<_> = self
            .repros
            .iter()
            .map(|check| {
                serde_json::json!({
                    "name": check.name,
                    "command": check.command,
                    "state": self.repro_state(&check.command, revision).as_str(),
                })
            })
            .collect();
        let mut snapshot = serde_json::json!({
            "revision": revision,
            "current_checks": current.len(),
            "passing_checks": current.iter().filter(|o| o.status == CheckStatus::Passed).count(),
            "passing_syntax_only_checks": current.iter().filter(|o| o.status == CheckStatus::Passed && o.syntax_only()).count(),
            "stale_checks": self.latest.len() - current.len(),
            "passing_behavioral_checks": self.passing_behavioral(revision),
            "reproductions": reproductions,
            "latest": self.latest,
            "baseline": self.baseline,
        });
        // Keep the observed verdict intact, but don't make consumers reconstruct
        // freshness from revisions, reuse and invalidation flags.
        for (command, observation) in &self.latest {
            snapshot["latest"][command]["current"] = observation.current(revision).into();
        }
        snapshot
    }
}

/// Automatic focused checks that only parse or compile the changed files.
fn is_syntax_only_check(name: &str) -> bool {
    ["python AST:", "cargo check:"]
        .iter()
        .any(|prefix| name.starts_with(prefix))
}

#[cfg(test)]
mod tests;
