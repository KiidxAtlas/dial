//! The turn entry points and main step loop.

use crate::agent::run::turn_draft::TurnOrigin;
use crate::agent::*;

mod admission;
pub(in crate::agent) mod companion;
mod context;
mod continuation;
pub(in crate::agent) mod file_changes;
mod settlement;

const COMPANION_NOTICE_LABEL: &str = "Companion status update";

/// The hook-admitted text and its optional model draft have distinct provenance.
struct TurnPrompt<'input> {
    typed: std::borrow::Cow<'input, str>,
    drafted: Option<String>,
}

impl TurnPrompt<'_> {
    /// The typed (or hook-rewritten) text: the turn's authoritative instruction. A draft, when
    /// present, is only attached to the admitted message as an interpretation.
    fn typed(&self) -> &str {
        &self.typed
    }
}

/// Facts prepared before borrowing the backend for the whole execution phase.
struct AdmittedTurn<'input> {
    prompt: TurnPrompt<'input>,
    names: Vec<String>,
    schemas: Vec<Value>,
    max_steps: u32,
    checkpoint_turn: Option<u64>,
}

fn history_label(origin: TurnOrigin, text: &str, max_chars: usize) -> String {
    if origin == TurnOrigin::CompanionNotice {
        COMPANION_NOTICE_LABEL.to_owned()
    } else {
        crate::agent::window::prompt::truncate_chars(text, max_chars)
    }
}

impl<'a> Agent<'a> {
    /// One user message through to a final answer (or interruption / step limit).
    pub fn turn(&mut self, user_text: &str, ui: &mut dyn Ui) -> Result<TurnReport> {
        self.turn_with_goal(user_text, ui)
    }
    /// RPC admission already cleared its interrupt before enqueueing; preserve a subsequent abort.
    pub fn turn_preserving_interrupt(
        &mut self,
        user_text: &str,
        ui: &mut dyn Ui,
    ) -> Result<TurnReport> {
        self.turn_with_state(user_text, ui, false, None, TurnOrigin::User)
    }

    /// Run an interactive prompt without any model tools, including speech and mode controls.
    /// Like other RPC entry points, retain an interrupt received after enqueueing.
    pub fn turn_without_tools_preserving_interrupt(
        &mut self,
        text: &str,
        prepared: Option<Value>,
        ui: &mut dyn Ui,
    ) -> Result<TurnReport> {
        let previous = std::mem::replace(&mut self.turn_no_tools, true);
        let result = match prepared {
            Some(message) => self.turn_prepared_preserving_interrupt(text, message, ui),
            None => self.turn_preserving_interrupt(text, ui),
        };
        self.turn_no_tools = previous;
        result
    }

    /// A status reply to an app-side delegation notice, with the session's normal tools so it
    /// can check real state. Keep its data literal and never let it replace the user's intent.
    /// Store the prompt for the model but keep it out of the user-facing transcript.
    pub fn turn_companion_notice(&mut self, text: &str, ui: &mut dyn Ui) -> Result<TurnReport> {
        self.turn_with_state(
            text,
            ui,
            false,
            Some(json!({"role":"user","content":text,
                (crate::storage::session::COMPANION_NOTICE_KEY):true})),
            TurnOrigin::CompanionNotice,
        )
    }
    /// Set the Type the next turn was written in. The caller clears it once the turn returns.
    pub fn set_type_context(&mut self, context: Option<TypeContext>) {
        self.pending_type = context;
    }
    /// Set transient client UI context (e.g. from Dial Desktop) for the active turn only.
    pub fn set_client_context(&mut self, context: Option<ClientContext>) {
        self.active_client_context = context.filter(|ctx| !ctx.is_empty());
    }
    /// Preserve any UI focus supplied with the turn while adding live reply guidance.
    pub fn set_voice_instructions(&mut self, style: &str) {
        if !style.is_empty() {
            self.active_client_context
                .get_or_insert_with(ClientContext::default)
                .voice_instructions = Some(style.to_owned());
        }
    }
    /// Attach the user-facing session's speaker switch for this turn. No switch means no speech.
    pub fn set_spoken_replies(&mut self, flag: Option<Arc<AtomicBool>>) {
        self.spoken_replies = flag;
    }

    pub(in crate::agent) fn spoken_replies_enabled(&self) -> bool {
        !self.hermetic
            && !self.modes.launch.unattended
            && !self.modes.launch.shared_unattended
            && self
                .spoken_replies
                .as_ref()
                .is_some_and(|flag| flag.load(Ordering::SeqCst))
    }
    /// Set the active Identity persona for the active turn only, temporarily mounting its
    /// resource directory (if any) read-only for native file tools (`read`, `grep`, `glob`).
    pub fn set_identity_context(&mut self, context: Option<IdentityContext>) {
        if let Some(prev) = self.identity_read_only_root.take() {
            self.workspace.remove_read_only_root(&prev);
        }
        if let Some(dir) = context
            .as_ref()
            .and_then(|ctx| ctx.resources_dir.as_deref())
            .filter(|dir| dir.is_dir())
            && let Ok(true) = self.workspace.add_read_only_root(dir)
        {
            self.identity_read_only_root = Some(dir.to_path_buf());
        }
        self.active_identity_context = context;
    }
    /// ACP has already resolved explicit content blocks. Do not interpret resource bodies as
    /// terminal @file syntax: a referenced document must not attach other local files implicitly.
    pub fn turn_prepared_preserving_interrupt(
        &mut self,
        user_text: &str,
        message: Value,
        ui: &mut dyn Ui,
    ) -> Result<TurnReport> {
        ensure!(
            message["role"] == "user" && message["content"].as_str() == Some(user_text),
            "invalid prepared user message"
        );
        self.turn_with_state(user_text, ui, false, Some(message), TurnOrigin::User)
    }
    /// A native keyed send passes a validated submission through ordinary turn admission.
    pub fn turn_submitted_preserving_interrupt(
        &mut self,
        user_text: &str,
        prepared: Option<Value>,
        submission: &crate::storage::session::RunSubmission,
        ui: &mut dyn Ui,
    ) -> Result<TurnReport> {
        ensure!(
            prepared.as_ref().is_none_or(|message| {
                message["role"] == "user" && message["content"].as_str() == Some(user_text)
            }),
            "invalid prepared user message"
        );
        self.turn_with_submission(
            user_text,
            ui,
            false,
            prepared,
            TurnOrigin::User,
            Some(submission),
        )
    }

    pub(in crate::agent) fn turn_with_state(
        &mut self,
        user_text: &str,
        ui: &mut dyn Ui,
        reset_interrupt: bool,
        prepared: Option<Value>,
        origin: TurnOrigin,
    ) -> Result<TurnReport> {
        self.turn_with_submission(user_text, ui, reset_interrupt, prepared, origin, None)
    }

    fn turn_with_submission(
        &mut self,
        user_text: &str,
        ui: &mut dyn Ui,
        reset_interrupt: bool,
        prepared: Option<Value>,
        origin: TurnOrigin,
        submission: Option<&crate::storage::session::RunSubmission>,
    ) -> Result<TurnReport> {
        self.session.check_run_admission()?;
        // A previous turn may have stopped on a full disk. Retry only its journal writer,
        // before admitting new work; never replay the failed model request or tool effects.
        if let Some(journal) = self.session.runtime().stream_writer() {
            journal.retry_failed_write()?;
        }
        self.training_capture.clear();
        self.coordination_turn_started(origin);
        self.monitor_turn_started(origin);
        self.work_wake_turn_started(origin);
        // The turn owns the assertion, not the session: idle prompts must allow sleep.
        // Hermetic evaluation must not change host power state.
        let _idle_sleep = if self.hermetic {
            None
        } else {
            match crate::platform::power::IdleSleepGuard::acquire_reporting_once() {
                Ok(guard) => guard,
                Err(error) => {
                    ui.notice(&format!(
                        "Could not prevent automatic sleep during this turn (not repeated for later turns or workers): {error:#}"
                    ));
                    None
                }
            }
        };
        // Hermetic evaluation must not spend money on background replays.
        let stops = if self.hermetic {
            Vec::new()
        } else {
            model::cache_warm::CacheWarm::sync(&mut self.cache_warm, &self.auth_config)?
        };
        for stop in stops {
            ui.notice(&format!(
                "Cache warming stopped: {}",
                model::cache_warm::describe(stop)
            ));
        }
        // Dropped on every exit path, so the warmer learns when the run ends.
        let _cache_warm_run = self.cache_warm.as_ref().map(|warm| warm.run_guard());
        // Reset current-turn evidence before any admission step can fail. Historical receipts
        // remain separately labelled and must still pass freshness checks before reuse.
        self.drain_background_check(ui, true);
        self.step_checks = StepChecks::default();
        self.route.begin_turn();
        self.verifications.clear();
        self.behavioral_checks.clear();
        let mut control = self.session.control_state();
        let previous_receipts = control["reliability"]["verification_receipts"]
            .as_array()
            .cloned();
        control["completion_evidence"] = Value::Null;
        control["turn_summary"] = Value::Null;
        control["turn_outcome"] = Value::Null;
        control["reliability"] = json!({
            "stats":crate::reliability::Stats::default(),
            "verification":"no checks recorded this turn",
            "interface":"standard",
            "automatic_passing_checks":0,
            "automatic_failing_checks":0,
            "edit_loop":self.step_checks.status()
        });
        if let Some(receipts) =
            previous_receipts.filter(|_| self.config.experimental.verification_receipts)
        {
            control["reliability"]["verification_receipts"] = json!(receipts);
        }
        self.session.set_control_state(control.clone())?;
        if !self.hermetic {
            ui.request_policy(&control);
        }
        if let Some(error) = &self.parts.system_template_error {
            anyhow::bail!("{error}");
        }
        self.note_compaction_input();
        // A worker's requests count against the turn of the owner that started it.
        if self.grant.is_none() {
            self.usage_scope = self.usage_scope.next_turn(self.config.harness.max_steps)?;
        }
        if let Some(backend) = &mut self.backend {
            backend.set_usage_scope(Some(self.usage_scope.clone()));
        }
        for backend in self.role_backends.values_mut() {
            backend.set_usage_scope(Some(self.usage_scope.clone()));
        }
        let run_id = self.session.begin_run_with_submission(submission)?;
        if let Some(run_id) = &run_id {
            ui.run_started(run_id);
        }
        let mut observed = crate::agent::ui::state_ui::StateUi::with_registry(
            ui,
            self.session.runtime(),
            None,
            self.ext.clone(),
        );
        self.live_tasks.bind(self.session.runtime());
        let turn_clock = Instant::now();
        self.coordination_phase("working", Some(user_text));
        let turn_started = std::time::SystemTime::now();
        let last_turn = self.file_snapshot.take();
        self.file_snapshot = Some(file_changes::Baseline::start(&self.workspace, last_turn));
        // Hooks are arbitrary commands and may run at any point from admission on.
        if !self.tool_hooks().is_empty() {
            self.settle_file_baseline();
        }
        if !self.hermetic {
            self.start_vcs_probe();
        }
        let background_before = self.background_work_since_last_look();
        self.monitor_turn_admitted(origin);
        let result = self.turn_inner(user_text, &mut observed, reset_interrupt, prepared, origin);
        self.coordination_phase("idle", None);
        if let Err(error) = self.flush_local_evidence() {
            observed.diagnostic(&format!("Local model evidence not saved: {error:#}"));
        }
        if result.is_ok()
            && let Some(notice) = crate::agent::verify::obligations::Obligations::collect(
                &self.todo,
                &self.session.control_state(),
            )
            .outstanding_notice()
        {
            observed.notice(&notice);
        }
        // Observe after the final control append: it changes the branch revision that the
        // observation is bound to, so an earlier capture would be discarded as stale.
        if let Some(memory) = &self.memory_runtime {
            let authority = memory_authority(&self.session, 0);
            memory.resume(authority.clone());
            let messages = self.session.archived_user_assistant_messages();
            if let Err(error) = memory.observe_owned(&authority, messages) {
                observed.notice(&format!(
                    "Selected memory backend did not record this conversation revision: {error:#}"
                ));
            }
        }
        self.clear_context_rollover();
        self.note_compaction_input();
        // Background shell work may have written after its command returned.
        self.record_shell_changes(&mut observed);
        let state = self.session.control_state();
        let changed_files = self
            .step_checks
            .turn
            .and_then(|turn| {
                self.checkpoints
                    .as_ref()
                    .map(|checkpoints| checkpoints.changed_files(turn))
            })
            .unwrap_or_default();
        let before_files = match self.file_snapshot.take() {
            Some(baseline) => baseline.settle(),
            None => file_changes::Snapshot::capture(&self.workspace, None),
        };
        // With a checkpoint, only this session's files are reported. When it wrote none and ran
        // nothing unobserved, a closing scan could only find other people's changes, all of
        // which are left out below, so the turn does not wait for one.
        let nothing_of_ours = self.checkpoints.is_some()
            && self.step_checks.turn.is_some()
            && changed_files.is_empty()
            && !background_before
            && !self.step_checks.effects.unobserved_work;
        let after_files = (!nothing_of_ours)
            .then(|| file_changes::Snapshot::capture(&self.workspace, Some(&before_files)));
        if let (Some(cp), Some(turn)) = (&self.checkpoints, self.step_checks.turn)
            && let Err(error) = cp.seal_review(turn)
        {
            observed.diagnostic(&format!("Checkpoint review not sealed: {error:#}"));
        }
        let mut versions = Vec::new();
        if let (Some(checkpoints), Some(turn)) = (&self.checkpoints, self.step_checks.turn)
            && !changed_files.is_empty()
        {
            if let Some(history) = &self.history {
                let recorded = checkpoints.turn_versions(turn).and_then(|saved| {
                    versions = saved;
                    let branch =
                        crate::tools::knowledge::history::current_branch(self.workspace.root());
                    history.record(
                        self.session.id(),
                        turn,
                        &history_label(origin, user_text, 200),
                        branch.as_deref(),
                        &versions,
                    )
                });
                if let Err(error) = recorded {
                    observed.diagnostic(&format!("Code history not recorded: {error:#}"));
                }
            } else {
                versions = checkpoints
                    .turn_versions_bounded(
                        turn,
                        file_changes::MAX_REPORTED_PATHS,
                        file_changes::CACHE_BYTES,
                    )
                    .unwrap_or_default();
            }
        }
        let checkpoints = self.checkpoints.clone();
        let effects = &self.step_checks.effects;
        let (turn, unobserved_work, all_compared) = (
            self.step_checks.turn,
            background_before || effects.unobserved_work,
            !background_before && !effects.uncompared_work,
        );
        // The scans see everyone's changes; without a checkpoint nothing tells whose they are.
        let not_own = |paths: &[String]| match (&checkpoints, turn) {
            (Some(checkpoints), Some(turn)) if unobserved_work => {
                checkpoints.changed_by_others(turn, turn_started, all_compared, paths)
            }
            (Some(_), Some(_)) => {
                let own: std::collections::BTreeSet<&Path> =
                    changed_files.iter().map(Path::new).collect();
                paths
                    .iter()
                    .filter(|path| !own.contains(Path::new(path)))
                    .cloned()
                    .collect()
            }
            _ => Default::default(),
        };
        let file_changes = before_files.changes(
            after_files.as_ref().unwrap_or(&before_files),
            self.workspace.root(),
            &changed_files,
            &versions,
            &not_own,
        );
        drop(versions);
        self.file_snapshot = Some(file_changes::Baseline::Ready(
            after_files.unwrap_or(before_files),
        ));
        observed.finish(!result.as_ref().is_ok_and(|turn| !turn.interrupted));
        let result = match (result, self.session.flush_runtime()) {
            (Err(error), Err(journal)) => {
                Err(error.context(format!("execution journal also failed: {journal:#}")))
            }
            (result, Ok(())) => result,
            (Ok(_), Err(journal)) => Err(journal),
        };
        let (outcome, steps) = match &result {
            Ok(report) => (
                serde_json::to_value(report.outcome)
                    .unwrap_or(Value::Null)
                    .as_str()
                    .unwrap_or("failed")
                    .to_owned(),
                report.steps,
            ),
            Err(_) => ("failed".to_string(), 0),
        };
        // A failed turn keeps its cause in the journal; the transcript alone loses it on resume.
        let (error, error_class) = match &result {
            Err(error) => (
                Value::from(failure_cause(error)),
                Value::from(crate::llm::errors::classify(error).label()),
            ),
            Ok(report) if report.outcome == TurnOutcome::Incomplete => self
                .step_checks
                .provider_pause
                .as_ref()
                .map_or((Value::Null, Value::Null), |(cause, class)| {
                    (Value::from(cause.clone()), Value::from(*class))
                }),
            Ok(_) => (Value::Null, Value::Null),
        };
        crate::telemetry::turn(
            self.config,
            self.hermetic,
            self.session.id(),
            crate::telemetry::TurnEnd {
                outcome: &outcome,
                steps: u64::from(steps),
                elapsed: turn_clock.elapsed(),
                interrupted: result.as_ref().is_ok_and(|report| report.interrupted),
                error_class: error_class.as_str(),
                changed_files: changed_files.len(),
            },
        );
        let edit = self.step_checks.status();
        // Shell commands run as checks (`bash` with `check`) are checks too; each command keeps its
        // latest result, which is current only if nothing changed after it ran.
        let mut recorded_checks = state["reliability"]["verification_results"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let revision = self.step_checks.revision();
        let mut shell_checks: Vec<(&str, bool, bool)> = Vec::new();
        for (command, passed, at) in &self.step_checks.shell_check_runs {
            shell_checks.retain(|(seen, _, _)| seen != command);
            shell_checks.push((command, *passed, *at == revision));
        }
        for (command, passed, _) in &shell_checks {
            recorded_checks.push(json!({
                "name": command,
                "status": if *passed { "passed" } else { "failed" },
                "kind": "shell",
            }));
        }
        let checks_current = (self.step_checks.checks_current()
            || (state["reliability"]["verification_results"]
                .as_array()
                .is_none_or(Vec::is_empty)
                && !shell_checks.is_empty()))
            && shell_checks.iter().all(|(_, _, current)| *current);
        let recorded_checks = if recorded_checks.is_empty() {
            Value::Null
        } else {
            json!(recorded_checks)
        };
        let review_files = self
            .step_checks
            .turn
            .and_then(|turn| {
                self.checkpoints
                    .as_ref()
                    .and_then(|cp| cp.review_turn(turn).ok())
                    .map(|review| review.files)
            })
            .unwrap_or_default();
        let abs_changed: Vec<std::path::PathBuf> = changed_files
            .iter()
            .map(|rel| self.workspace.root().join(rel))
            .collect();
        let contract_required = self.contract_required_checks(&abs_changed);
        let focused_checks = self.current_focused_checks();
        let reused_commands: Vec<&str> = state["reliability"]["verification_results"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|check| check["reused"] == true)
            .filter_map(|check| check["command"].as_str())
            .collect();
        let changeset = crate::agent::verify::changeset::build_turn_changeset(
            crate::agent::verify::changeset::BuildChangesetInput {
                checkpoint_turn: self.step_checks.turn,
                outcome: &outcome,
                changed_files: &changed_files,
                review_files: &review_files,
                contract: &self.config.contract,
                contract_required: &contract_required,
                focused_checks: &focused_checks,
                evidence: &self.step_checks.evidence,
                revision,
                shell_checks: &shell_checks,
                reused_commands: &reused_commands,
                uncheckpointed_shell_commands: edit["uncheckpointed_shell_commands"]
                    .as_u64()
                    .unwrap_or(0),
                uncheckpointed_extension_calls: edit["uncheckpointed_extension_calls"]
                    .as_u64()
                    .unwrap_or(0),
            },
        );
        let mut summary = json!({"outcome":outcome,"steps":steps,"error":error,"error_class":error_class,"checkpoint_turn":self.step_checks.turn,"changed_files":changed_files,"open_tasks":self.todo.open_tasks().count(),"recorded_checks":recorded_checks,"checks_current":checks_current,"effects_unknown":self.step_checks.effects.effects_unknown,"evidence":state["completion_evidence"],"uncheckpointed_shell_commands":edit["uncheckpointed_shell_commands"],"uncheckpointed_extension_calls":edit["uncheckpointed_extension_calls"],"review":"/review files","undo":"/undo"});
        if origin == TurnOrigin::CompanionNotice {
            summary[crate::storage::session::COMPANION_NOTICE_KEY] = json!(true);
        }
        summary["file_changes"] = json!(file_changes);
        summary["changeset"] = json!(changeset);
        summary["main_request_receipt"] = self.route.turn_receipt(self.session.path().is_some());
        summary["step_limit"] = json!(
            result
                .as_ref()
                .is_ok_and(|r| r.reached_step_limit(self.config.harness.max_steps))
        );
        let saved = if let Some(run_id) = run_id.as_deref() {
            summary["run_id"] = json!(run_id);
            // An interrupted or failed turn may lack a result for effects it already started.
            // The between-call boundary explicitly reconciles every admitted call before returning.
            if !result.as_ref().is_ok_and(|report| {
                !report.interrupted || self.step_checks.interrupted_batch_settled
            }) {
                summary["effects_unknown"] = json!(true);
            }
            self.session.settle_run(summary.clone())
        } else {
            self.session.settle_turn(summary.clone())
        };
        let result = match saved {
            Ok(()) => {
                observed.completion(&summary);
                // The run receipt, not this optional presentation node, is terminal authority.
                if let Err(error) = self.session.flush_runtime() {
                    observed.diagnostic(&format!("Turn outcome presentation not saved: {error:#}"));
                }
                result
            }
            Err(error) => {
                observed.diagnostic(&format!("Turn summary not saved: {error:#}"));
                Err(match result {
                    Err(turn_error) => {
                        turn_error.context(format!("terminal evidence not confirmed: {error:#}"))
                    }
                    Ok(_) => error.context("terminal evidence not confirmed"),
                })
            }
        };
        if let Ok(report) = &result {
            self.retain_training_turn(report, user_text, &mut observed);
        }
        if result
            .as_ref()
            .is_ok_and(|report| report.outcome == TurnOutcome::Completed && !report.interrupted)
        {
            self.metrics.turns_completed += 1;
        }
        self.seal_pending_memory_capture(
            result.as_ref().is_ok_and(|report| {
                report.outcome == TurnOutcome::Completed && !report.interrupted
            }),
        );
        if !self.hermetic && self.config.weights.knowledge {
            let observation = crate::weights::knowledge::Observation {
                outcome: &outcome,
                steps: u64::from(steps),
                elapsed: turn_clock.elapsed(),
            };
            if let Err(error) =
                crate::weights::knowledge::observe(self.config, observation, &self.interrupt)
            {
                observed.diagnostic(&format!("Model knowledge not updated: {error:#}"));
            }
        }
        self.monitor_turn_settled(origin, &result);
        self.work_wake_turn_settled(origin, &result);
        if let Err(error) = self.extend_job_ledger() {
            ui.diagnostic(&format!("Running jobs not recorded: {error:#}"));
        }
        result
    }
    pub(in crate::agent) fn turn_inner(
        &mut self,
        user_text: &str,
        ui: &mut dyn Ui,
        reset_interrupt: bool,
        prepared: Option<Value>,
        origin: TurnOrigin,
    ) -> Result<TurnReport> {
        let storage_before = self.session.io_metrics();
        let capture_start = (self.config.memory.autolearn
            && self.config.memory.autolearn_auto_continue)
            .then(|| self.session.branch_leaf().map(str::to_owned));
        let admitted = self.admit_turn(user_text, ui, reset_interrupt, prepared, origin)?;
        let checkpoint_turn = admitted.checkpoint_turn;
        let mut backend = self.backend.take().context("backend is already in use")?;
        // The execution phase borrows the backend: all its failures become a result, so
        // ownership is restored before any fallible final persistence or learning work.
        let result = self.run_admitted_turn(admitted, &mut backend, ui);
        self.backend = Some(backend);
        self.settle_turn(result, checkpoint_turn, capture_start, storage_before, ui)
    }

    /// Persists at most three findings. The write runs on a scoped thread only to keep the UI
    /// heartbeat alive while the cache is busy; the call itself waits for it.
    pub(in crate::agent) fn save_investigation_findings(&self, ui: &mut dyn Ui) {
        if !self.config.improve.enabled {
            return;
        }
        let Some(cache) = self.codebase.clone() else {
            return;
        };
        let findings: Vec<_> = self
            .todo
            .tasks()
            .iter()
            .filter(|task| {
                task.investigation && task.status == crate::agent::workflow::todo::Status::Completed
            })
            .filter_map(|task| {
                Some((
                    task.content.clone(),
                    task.finding.clone()?,
                    task.evidence.clone(),
                ))
            })
            .rev()
            .take(3)
            .collect();
        if findings.is_empty() {
            return;
        }
        let session = self.session.id().to_owned();
        thread::scope(|scope| {
            let (tx, rx) = mpsc::sync_channel(1);
            scope.spawn(move || {
                let saved = findings
                    .iter()
                    .filter(|(question, finding, refs)| {
                        cache
                            .remember_investigation(question, finding, refs, &session)
                            .unwrap_or(false)
                    })
                    .count();
                let _ = tx.send(saved);
            });
            loop {
                match rx.recv_timeout(Duration::from_millis(50)) {
                    Ok(count) => {
                        if count > 0 {
                            ui.diagnostic(&format!("Saved {count} source-linked investigation findings for future sessions."));
                        }
                        break;
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => ui.heartbeat(),
                    Err(_) => break,
                }
            }
        });
    }

    /// Retain observations, not self-assigned rewards. A model-selected shell command can spoof a
    /// successful test invocation; only a separate verifier or user verdict supplies training labels.
    pub(in crate::agent) fn persist_turn(&self, store: &Store, trajectory: i64) -> Result<()> {
        store.save_messages(trajectory, &self.training_capture.payload())
    }
}

/// Keep the work visible without presenting a rejected candidate as an accepted completion.
fn unsettled_report(summary: &str, diagnostic: &str) -> String {
    let summary = summary.trim();
    if summary.is_empty() || summary == diagnostic {
        diagnostic.to_owned()
    } else {
        format!("{diagnostic}\n\nCandidate work summary (completion not accepted):\n{summary}")
    }
}

/// One finite `max_steps` per user turn. The initial run, verification repairs and stop-hook
/// continuations all charge it; zero is the operator's unlimited choice and never runs out.
#[derive(Clone, Copy, Debug)]
struct TurnSteps {
    max: u32,
    spent: u32,
    attempts: u32,
}

impl TurnSteps {
    fn new(max: u32) -> Self {
        Self {
            max,
            spent: 0,
            attempts: 0,
        }
    }

    /// Steps the next round may spend (0 = unlimited); `None` once the shared budget is spent.
    fn remaining(self) -> Option<u32> {
        match self.max {
            0 => Some(0),
            max => max.checked_sub(self.spent).filter(|left| *left > 0),
        }
    }

    /// Budget consumed work separately while preserving raw attempts in public reports.
    fn charge(&mut self, run_attempts: u32, consumed: u32) -> u32 {
        self.spent = self.spent.saturating_add(consumed);
        self.attempts = self.attempts.saturating_add(run_attempts);
        self.attempts
    }
}

/// Characters of a failed turn's cause kept in its saved summary.
const FAILURE_CAUSE_CHARS: usize = 600;

/// The diagnostic chain of a failed turn, without the generic recovery advice every provider
/// failure carries, bounded so the saved summary stays small.
pub(in crate::agent) fn failure_cause(error: &anyhow::Error) -> String {
    crate::agent::window::prompt::truncate_chars(
        &crate::agent::behavior::failure_guidance::user_failure_text(error),
        FAILURE_CAUSE_CHARS,
    )
}

#[cfg(test)]
mod admission_tests;
#[cfg(test)]
mod repair_progress_tests;
#[cfg(test)]
mod turn_steps_tests;
