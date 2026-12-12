//! Run evidence lives in the owning session journal, alongside existing control records.
use super::*;

use crate::runtime::Phase;

const RUN_RECORD_VERSION: u64 = 1;

/// The latest run on this branch. No terminal record means the outcome and effects are unknown;
/// it does not authorize another attempt or imply there is a live process.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct RunReceipt {
    pub run_id: String,
    pub terminal: Option<RunTerminal>,
}

/// Bounded terminal projection; never includes a prompt, reply, diagnostics, or credentials.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct RunTerminal {
    pub outcome: Phase,
    pub effects_unknown: bool,
    pub step_limit: bool,
}

impl RunTerminal {
    /// Project only the bounded status fields of a settled summary.
    pub fn from_summary(summary: &Value) -> Option<Self> {
        let outcome = Phase::parse(summary["outcome"].as_str()?)?;
        (!outcome.is_running()).then_some(Self {
            outcome,
            effects_unknown: summary["effects_unknown"].as_bool()?,
            step_limit: summary["step_limit"].as_bool()?,
        })
    }
}

/// A client-selected ID bound to the normalized request. Only hashes are journaled here.
pub struct RunSubmission {
    key: String,
    digest: String,
}

impl RunSubmission {
    pub fn new(id: &str, params: &Value) -> Result<Self> {
        let mut normalized = params.clone();
        normalized.sort_all_objects();
        Ok(Self {
            key: submission_key(id)?,
            digest: format!("{:x}", Sha256::digest(serde_json::to_vec(&normalized)?)),
        })
    }
}

impl Session {
    /// Record an opaque, connection-independent run before work can begin. Ephemeral sessions
    /// and ordinary turns resuming untrusted history opt out of receipts. This metadata is
    /// neither a request retry key nor a provider message.
    pub fn begin_run(&mut self) -> Result<Option<String>> {
        self.begin_run_with_submission(None)
    }

    /// Atomically claim the submission and create the admission outbox record in one synced append.
    pub fn begin_run_with_submission(
        &mut self,
        submission: Option<&RunSubmission>,
    ) -> Result<Option<String>> {
        self.begin_run_with_submission_using(submission, platform_fs::sync_file_data)
    }

    /// Verify ownership and prior sync state before a new turn prepares or writes any state.
    /// Admission also rechecks this at the durable append so a stale preflight is not authority.
    pub fn check_run_admission(&self) -> Result<()> {
        if self.path.is_none() {
            return Ok(());
        }
        ensure!(
            !self.uncertain_run_sync,
            "last run's journal durability is unknown; reopen the session before admitting new work"
        );
        self.check_journal_writer()
    }

    pub(super) fn begin_run_with_submission_using(
        &mut self,
        submission: Option<&RunSubmission>,
        sync: impl FnOnce(&File) -> io::Result<()>,
    ) -> Result<Option<String>> {
        if self.path.is_none() {
            ensure!(
                submission.is_none(),
                "send_once requires a persisted session"
            );
            return Ok(None);
        }
        self.check_run_admission()?;
        // Ordinary recovery can continue with the surviving transcript and its existing warning,
        // but it cannot establish a durable run receipt. Keyed submissions must fail closed:
        // lookup_submission checks the history before claiming the key or writing anything.
        if self.run_history_untrusted && submission.is_none() {
            return Ok(None);
        }
        let run_id = random_hex(16);
        let mut marker = self.run_marker(&run_id);
        if let Some(submission) = submission {
            ensure!(
                self.lookup_submission(submission)?.is_none(),
                "submission is already recorded"
            );
            marker["submission"] = json!({"key":submission.key,"digest":submission.digest});
        }
        self.append(json!({
            "role":"dial_state", "run_start":marker,
            "patch":{"turn_summary":null,"turn_outcome":null}
        }))?;
        self.sync_journal_boundary(sync)?;
        self.live_run = Some(run_id.clone());
        Ok(Some(run_id))
    }

    /// Look across immutable same-owner history, including branches no longer selected.
    pub fn lookup_submission(&self, submission: &RunSubmission) -> Result<Option<RunReceipt>> {
        self.lookup_submission_key(&submission.key, Some(&submission.digest))
    }

    /// Recover a receipt when only the client ID is known, without reissuing a mutation.
    pub fn submission_status(&self, id: &str) -> Result<Option<RunReceipt>> {
        self.lookup_submission_key(&submission_key(id)?, None)
    }

    fn lookup_submission_key(&self, key: &str, digest: Option<&str>) -> Result<Option<RunReceipt>> {
        self.check_run_history()?;
        let mut matched = None;
        for message in self.entries.iter().filter_map(run_control) {
            let marker = &message["run_start"];
            if marker["session_id"] != self.id() || marker["submission"]["key"] != key {
                continue;
            }
            let run_id = self
                .run_start_id(message)
                .context("invalid submission claim")?;
            ensure!(
                digest.is_none_or(|digest| marker["submission"]["digest"] == digest),
                "submission_id is already bound to different request parameters"
            );
            ensure!(
                matched.is_none_or(|previous| previous == run_id),
                "ambiguous submission claim"
            );
            matched = Some(run_id);
        }
        matched.map_or(Ok(None), |run_id| self.lookup_run(run_id))
    }

    /// One append adds both the existing settled summary and its correlated terminal evidence.
    /// A second terminal append or an attempt to settle a different run is refused.
    pub fn settle_run(&mut self, summary: Value) -> Result<()> {
        self.settle_run_with(summary, platform_fs::sync_file_data)
    }

    pub(super) fn settle_run_with(
        &mut self,
        mut summary: Value,
        sync: impl FnOnce(&File) -> io::Result<()>,
    ) -> Result<()> {
        ensure!(
            !self.uncertain_run_sync,
            "last run's journal durability is unknown; reopen this session"
        );
        self.check_journal_writer()?;
        ensure!(
            self.live_run.as_deref() == summary["run_id"].as_str()
                && self.latest_run().is_some_and(|run| {
                    run.terminal.is_none()
                        && summary["run_id"].as_str() == Some(run.run_id.as_str())
                })
                && RunTerminal::from_summary(&summary).is_some(),
            "terminal evidence does not identify the latest unsettled run"
        );
        summary["run_receipt_version"] = json!(RUN_RECORD_VERSION);
        self.settle_turn(summary)?;
        self.sync_journal_boundary(sync)?;
        self.live_run = None;
        Ok(())
    }

    pub fn check_run_history(&self) -> Result<()> {
        ensure!(
            !self.run_history_untrusted,
            "run history has an integrity or compatibility issue; cannot trust run evidence"
        );
        if self.owns_journal() {
            self.check_journal_writer()?;
        }
        Ok(())
    }

    pub(super) fn run_record_shapes_supported(&self) -> bool {
        self.entries.iter().filter_map(run_control).all(|message| {
            if let Some(start) = message.get("run_start") {
                if !supported_version(start.get("version"))
                    || !start["session_id"].as_str().is_some_and(valid_id)
                    || !start["run_id"].as_str().is_some_and(valid_run_id)
                {
                    return false;
                }
                if let Some(submission) = start.get("submission")
                    && !["key", "digest"]
                        .iter()
                        .all(|field| submission[field].as_str().is_some_and(|s| valid_hex(s, 64)))
                {
                    return false;
                }
            }
            if let Some(summary) = settled_summary(message)
                && summary.get("run_id").is_some()
            {
                return supported_version(summary.get("run_receipt_version"))
                    && summary["run_id"].as_str().is_some_and(valid_run_id)
                    && RunTerminal::from_summary(summary).is_some();
            }
            true
        })
    }

    /// If a validated in-turn branch transition discards the only active start marker, carry
    /// that marker, not older run outcomes or an unresolved run recovered from another process.
    pub(super) fn carried_run_start(&self, discarded: &[usize]) -> Option<Value> {
        let id = self.live_run.as_deref()?;
        let pending = self.latest_run()?;
        if pending.run_id != id || pending.terminal.is_some() || self.uncertain_run_sync {
            return None;
        }
        discarded
            .iter()
            .any(|&i| {
                run_control(&self.entries[i]).and_then(|message| self.run_start_id(message))
                    == Some(id)
            })
            .then(|| self.run_marker(id))
    }

    /// Read only explicit start and terminal markers on the active branch. Restored control state,
    /// earlier successes, and copied history from a different session are not run receipts.
    pub fn latest_run(&self) -> Option<RunReceipt> {
        self.check_run_history().ok()?;
        let mut terminal = None;
        let mut saw_later_user = false;
        for &i in self.branch().iter().rev() {
            let Kind::Message(message) = &self.entries[i].kind else {
                continue;
            };
            if role_of(message) == "user" && is_original_record(message) {
                saw_later_user = true;
            }
            if role_of(message) != "dial_state" {
                continue;
            }
            if message.get("run_start").is_some() {
                let run_id = self.run_start_id(message)?;
                return Some(RunReceipt {
                    run_id: run_id.to_owned(),
                    terminal: terminal
                        .filter(|(id, _)| *id == run_id && !self.uncertain_run_sync)
                        .map(|(_, receipt)| receipt),
                });
            }
            if terminal.is_none() && message["settled_turn"] == true {
                // An old writer may have resumed this journal without recording a run identity.
                // Its newest work cannot inherit a previous run's terminal status.
                if saw_later_user {
                    return None;
                }
                let summary = control_entry_field(message, "turn_summary")?;
                terminal = Some((
                    summary["run_id"].as_str()?,
                    RunTerminal::from_summary(summary)?,
                ));
            }
        }
        None
    }

    /// Exact immutable run evidence from this session, including archived branches. A terminal
    /// requires its own matching start on the terminal entry's ancestry, not just a matching ID.
    pub fn lookup_run(&self, run_id: &str) -> Result<Option<RunReceipt>> {
        self.check_run_history()?;
        ensure!(
            valid_run_id(run_id),
            "run_id must be 32 lowercase hexadecimal digits"
        );
        let controls = || {
            self.entries
                .iter()
                .rev()
                .filter_map(|e| run_control(e).map(|m| (e, m)))
        };
        if !controls().any(|(_, message)| self.run_start_id(message) == Some(run_id)) {
            return Ok(None);
        }
        let terminal = (!self.uncertain_run_sync)
            .then(|| {
                let (entry, summary) = controls().find_map(|(entry, message)| {
                    let summary = settled_summary(message)?;
                    (summary["run_id"] == run_id).then_some((entry, summary))
                })?;
                let start = self
                    .ancestry(entry.parent.as_deref())
                    .into_iter()
                    .rev()
                    .filter_map(|index| run_control(&self.entries[index]))
                    .find(|message| message.get("run_start").is_some())?;
                (self.run_start_id(start) == Some(run_id))
                    .then(|| RunTerminal::from_summary(summary))
                    .flatten()
            })
            .flatten();
        Ok(Some(RunReceipt {
            run_id: run_id.to_owned(),
            terminal,
        }))
    }

    /// Replay only the stable metadata represented by the same records as run state.
    /// The cursor is per run (admission=1, terminal=2), independent of connection sequence.
    pub fn run_outbox(&self, run_id: &str, after: u64) -> Result<Vec<Value>> {
        self.check_run_history()?;
        ensure!(after <= 2, "after_event must be an integer in 0..=2");
        let run = self.lookup_run(run_id)?.context("run not found")?;
        let mut events = Vec::new();
        if self.uncertain_run_sync || !self.owns_journal() {
            return Ok(events);
        }
        if after < 1 {
            events.push(json!({"ordinal":1,"event":"run_started","session_id":self.id(),"run_id":run.run_id}));
        }
        if after < 2
            && let Some(terminal) = run.terminal
        {
            events.push(json!({"ordinal":2,"event":"run_terminal","session_id":self.id(),"run_id":run.run_id,"terminal":terminal}));
        }
        Ok(events)
    }

    /// An owning reopen may serve archived admission and terminal records alike.
    pub(super) fn has_run_evidence(&self) -> bool {
        self.entries
            .iter()
            .rev()
            .filter_map(run_control)
            .any(|message| self.run_start_id(message).is_some())
    }

    fn run_marker(&self, run_id: &str) -> Value {
        json!({"version":RUN_RECORD_VERSION,"session_id":self.id(),"run_id":run_id})
    }

    fn run_start_id<'m>(&self, message: &'m Value) -> Option<&'m str> {
        let marker = &message["run_start"];
        (marker["session_id"] == self.id())
            .then(|| marker["run_id"].as_str())
            .flatten()
            .filter(|id| valid_run_id(id))
    }
}

fn run_control(entry: &Entry) -> Option<&Value> {
    let Kind::Message(message) = &entry.kind else {
        return None;
    };
    (role_of(message) == "dial_state").then_some(message)
}

fn settled_summary(message: &Value) -> Option<&Value> {
    (message["settled_turn"] == true)
        .then(|| control_entry_field(message, "turn_summary"))
        .flatten()
}

fn valid_run_id(id: &str) -> bool {
    valid_hex(id, 32)
}

fn valid_hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn supported_version(version: Option<&Value>) -> bool {
    version.is_none_or(|version| version.as_u64() == Some(RUN_RECORD_VERSION))
}

fn submission_key(id: &str) -> Result<String> {
    ensure!(
        (1..=128).contains(&id.len())
            && id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte)),
        "submission_id must contain 1–128 ASCII letters, digits, underscores or hyphens"
    );
    Ok(format!("{:x}", Sha256::digest(id.as_bytes())))
}
