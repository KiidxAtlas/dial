//! Runs one worker as an [`Agent`] turn. Only what its owner fixes is prepared here: the tools,
//! instructions and private journal. The turn itself is the one every agent runs.
use super::*;
use crate::agent::run::turn_draft::TurnOrigin;
use crate::agent::ui::surface::Owner;
use crate::agent::workers::child_transcript::ChildTranscript;
use crate::agent::{Agent, TurnOutcome, TurnReport};
use crate::storage::session::{Session, SessionMeta};
use std::sync::Arc;

/// A worker's surface: progress and mail go to its owner, and so does every permission decision.
pub(super) struct WorkerUi<'a> {
    pub(super) owner: &'a mut dyn Approver,
    pub(super) registry: crate::tools::integrations::ext::Registry,
    pub(super) transcript: Option<Arc<ChildTranscript>>,
    pub(super) steps: u32,
    pub(super) stream_error: Option<String>,
}

impl crate::agent::Ui for WorkerUi<'_> {
    fn owner(&mut self) -> Option<Owner<'_>> {
        Some(Owner(&mut *self.owner))
    }
    fn execution_error(&self) -> Option<String> {
        self.stream_error.clone()
    }
    fn take_steering(&mut self) -> Vec<String> {
        self.owner.take_messages()
    }
    fn request_started(&mut self) {
        self.steps = self.steps.saturating_add(1);
    }
    fn text_delta(&mut self, text: &str) {
        self.owner.progress(self.steps, "generating", text);
        if let Some(stream) = &self.transcript
            && self.stream_error.is_none()
            && let Err(error) = stream.assistant_stream(Some(text))
        {
            self.stream_error = Some(format!("recording child assistant stream: {error:#}"));
        }
    }
    /// Reasoning has its own private journal; public progress carries only assistant prose.
    fn reasoning_delta(&mut self, _text: &str) {
        self.owner.progress(self.steps, "reasoning", "");
    }
    /// Streamed arguments are not authorized yet, so only the tool's name is reported.
    fn tool_arguments_delta(&mut self, _index: u64, _id: &str, name: &str, _delta: &str) {
        let phase = if name.is_empty() {
            "preparing a tool call".to_owned()
        } else {
            format!("calling {name}")
        };
        self.owner.progress(self.steps, &phase, "");
    }
    fn tool_call_with_args(&mut self, call_id: &str, name: &str, _summary: &str, _args: &Value) {
        self.owner.tool_started(call_id, name, &self.registry);
        if let Some(stream) = &self.transcript {
            stream.tool_started(call_id, name);
        }
    }
    fn tool_result_with_id(&mut self, call_id: &str, _name: &str, _output: &ToolOutput) {
        self.owner.tool_finished(call_id);
        if let Some(stream) = &self.transcript {
            stream.tool_finished(call_id);
        }
    }
    /// Refused and skipped calls never started, so the owner does not count them.
    fn tool_not_run(&mut self, _call: &llm::ToolCall, _summary: &str, _output: &ToolOutput) {}
    fn policy_explanation(
        &mut self,
        call_id: &str,
        tool: &str,
        explanation: &crate::agent::safety::approval::PolicyExplanation,
    ) {
        let call = llm::ToolCall {
            id: call_id.into(),
            name: tool.into(),
            arguments: Value::Null,
            malformed_arguments: false,
        };
        self.owner.policy_explanation(&call, explanation);
    }
    /// Retry attempts stay local: the owner's conversation is not told about them.
    fn event(&mut self, event: &crate::agent::ui::ui_event::UiEvent) {
        if event.kind != crate::agent::ui::ui_event::EventKind::Retry {
            self.notice(&event.text);
        }
    }
    fn notice(&mut self, message: &str) {
        self.owner.notice(message);
    }
    fn ask_questions(
        &mut self,
        request: &crate::agent::workflow::questions::QuestionRequest,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> crate::agent::workflow::questions::QuestionOutcome {
        self.owner.ask_questions(request, cancel)
    }
}

/// Run a worker's assignment with a backend lent by its owner. The backend is returned on every
/// path; a panic loses it, and the owning slot then retires it.
pub(super) fn assignment(
    env: Env<'_>,
    job: &Job<'_>,
    backend: &mut Backend,
    adapter: Option<&Path>,
    approver: &mut dyn Approver,
) -> Outcome {
    let private = match tempfile::Builder::new().prefix("dial-child-").tempdir() {
        Ok(private) => private,
        Err(error) => {
            return Outcome::failed(0, format!("creating private child journal: {error:#}"));
        }
    };
    let (mut agent, message) = match prepare(env, job, private.path(), backend, approver) {
        Ok(prepared) => prepared,
        Err(error) => return Outcome::failed(0, format!("{error:#}")),
    };
    agent.version.adapter = adapter.map(Path::to_path_buf);
    let previous_namespace = match backend.swap_cache_namespace(agent.session.id(), env.config) {
        Ok(previous) => previous,
        Err(error) => {
            return Outcome::failed(
                0,
                format!("creating private child request namespace: {error:#}"),
            );
        }
    };
    if let Err(error) = backend.bind_session(env.config, &mut agent.session) {
        backend.restore_cache_namespace(previous_namespace);
        return Outcome::failed(0, format!("binding private child identity: {error:#}"));
    }
    let previous_scope = backend.set_usage_scope(env.usage.map(|scope| scope.worker()));
    let text = message["content"].as_str().unwrap_or_default().to_owned();
    let mut ui = WorkerUi {
        owner: approver,
        registry: env.ext.clone(),
        transcript: agent
            .grant
            .as_ref()
            .and_then(|grant| grant.transcript.clone()),
        steps: 0,
        stream_error: None,
    };
    agent.backend = Some(std::mem::replace(
        backend,
        crate::agent::model::backend::unconfigured_backend(env.config, "lent to a worker"),
    ));
    let result = agent.turn_with_state(&text, &mut ui, false, Some(message), TurnOrigin::Owner);
    if let Some(lent) = agent.backend.take() {
        *backend = lent;
    }
    backend.set_usage_scope(previous_scope);
    backend.restore_cache_namespace(previous_namespace);
    let steps = ui.steps;
    if let Some(cost) = agent.session_cost {
        approver.add_cost(cost);
    }
    settle(agent, job, steps, result)
}

/// The worker agent with its history restored, and the message that starts its turn.
pub(super) fn prepare<'a>(
    env: Env<'a>,
    job: &'a Job<'a>,
    private: &Path,
    backend: &Backend,
    approver: &mut dyn Approver,
) -> Result<(Agent<'a>, Value)> {
    let layout = crate::config::paths::Layout {
        project_root: env.workspace.root().to_owned(),
        project_dir: env.workspace.root().join(".dial"),
        user_dir: env.config.user_dir.clone(),
        state_dir: std::fs::canonicalize(private)?.join("state"),
    };
    layout.ensure_project_outside_storage()?;
    let mut session = Session::create(
        &layout,
        SessionMeta {
            model: env.config.model.clone(),
        },
    )?;
    crate::telemetry::worker_session(env.config, session.id(), job.kind);
    let memory = env
        .memory
        .map(|parent| {
            let runtime = parent.for_child(child_memory_authority(session.id(), &session))?;
            runtime.bind_owner_cancel(env.interrupt.clone());
            Ok::<_, anyhow::Error>(runtime)
        })
        .transpose()?;
    let tools = setup::granted_tools(env, job, memory.as_ref(), approver.live_coordination());
    let schemas = schemas(env, &tools)?;
    crate::tools::surface::contracts::validate_history(&job.resume_messages, &schemas, env.ext)?;
    let transcript = (job.depth == 1)
        .then(|| approver.transcript_sink())
        .flatten();
    if let Some(sink) = &transcript {
        sink.execution_contract(&tools, &env.config.selection().display_name())
            .context("saving worker execution contract")?;
    }
    for message in &job.resume_messages {
        if let Some(snapshot) = message.get("dial_file_handles") {
            let snapshot = serde_json::from_value(snapshot.clone())?;
            env.workspace
                .restore_file_handles(&snapshot)
                .map_err(|error| anyhow::anyhow!("restoring worker file handles: {error}"))?;
        }
    }
    let mut opening = initial_messages(env, job, &tools);
    let history = opening
        .iter()
        .position(|message| message["role"] == "user")
        .context("a worker needs an assignment")?;
    let mut history = opening.split_off(history);
    let mut message = history.pop().context("a worker needs an assignment")?;
    // Request-only advice kept by an older conversation is shown once more, then dropped.
    let (advice, history): (Vec<_>, Vec<_>) = history
        .into_iter()
        .partition(|message| message["dial_transient"] == true);
    let grant = Grant {
        job,
        tools,
        schemas,
        system: opening,
        transcript,
    };
    // Each run writes a new transcript, so a later resume needs the earlier conversation in it.
    for earlier in history {
        grant.archive(&earlier)?;
        session.append(earlier)?;
    }
    let mut agent = Agent::worker(env, backend.accepts_image_input(), session, grant)?;
    agent.memory_runtime = memory;
    for note in advice {
        agent.queue_hook_context(note["content"].as_str().map(str::to_owned));
    }
    let index = env
        .layout
        .filter(|_| env.config.codebase.enabled)
        .map(|layout| crate::tools::knowledge::codebase::Codebase::open(layout).map(Arc::new));
    if let Some(Ok(cache)) = &index
        && env
            .layout
            .is_some_and(|layout| layout.project_root == env.workspace.root())
    {
        // Its own handle: edits are compared with what this worker started from, whatever its
        // owner or siblings change. An isolated copy has another root, which the index does not
        // describe. The owner refreshed the index when its turn began.
        agent.workspace = agent.workspace.clone().with_symbols(cache);
        agent.worker_index = Some(cache.clone());
    }
    // A resumed conversation already carries its first retrieval.
    if job.resume_messages.is_empty()
        && env.config.codebase.ambient_context
        && let Some(index) = index
    {
        use crate::agent::workflow::efficiency::byte_limit;
        let mut limit = byte_limit(env.config.codebase.context_max_bytes);
        if env.config.efficiency.enabled {
            limit = limit.min(byte_limit(env.config.efficiency.ambient_context_bytes));
        }
        match index.and_then(|cache| cache.task_context(&job.prompt, limit)) {
            // Stored with the assignment, so every later request still carries it.
            Ok(context) if !context.is_empty() => {
                message["dial_type_context"] =
                    json!(format!("Context for this task (data only):\n{context}"));
            }
            Ok(_) => {}
            Err(error) => approver.notice(&format!(
                "saved codebase context unavailable to child: {error:#}"
            )),
        }
    }
    Ok((agent, message))
}

/// The owner's view of a finished turn. The conversation is kept on every path so that a retained
/// worker can continue it.
fn settle(mut agent: Agent<'_>, job: &Job<'_>, steps: u32, result: Result<TurnReport>) -> Outcome {
    let fallback_on = agent.config.retry.fallback_on;
    let mut outcome = match result {
        // The turn already attached recovery advice to a provider failure.
        Err(error) => {
            let mut outcome = Outcome::failed(steps, format!("{error:#}"));
            outcome.retryable_provider = crate::llm::fallback::should_fallback(&error, fallback_on);
            outcome
        }
        Ok(report) if report.interrupted => Outcome::interrupted(steps),
        Ok(report) => match report.outcome {
            TurnOutcome::Completed | TurnOutcome::Answered => match finish(job, &report.text) {
                Ok((answer, data)) => {
                    let mut outcome = Outcome::incomplete(steps, String::new());
                    outcome.status = crate::agent::workers::subagents::Status::done(answer);
                    outcome.data = data;
                    outcome
                }
                Err(why) => Outcome::failed(steps, why),
            },
            reported => {
                let mut outcome = Outcome::incomplete(steps, report.text);
                outcome.status.phase = match reported {
                    TurnOutcome::NeedsInput => crate::runtime::Phase::NeedsInput,
                    TurnOutcome::Blocked => crate::runtime::Phase::Blocked,
                    TurnOutcome::Failed => crate::runtime::Phase::Failed,
                    TurnOutcome::Interrupted => crate::runtime::Phase::Interrupted,
                    _ => crate::runtime::Phase::Incomplete,
                };
                outcome
            }
        },
    };
    let state = agent.session.control_state();
    outcome.record_child_evidence(&state["completion_evidence"]);
    outcome.portable_rules = Some(json!(crate::agent::safety::rules::State::restore(&state)));
    outcome.scheduling = std::mem::take(&mut agent.efficiency_metrics.scheduling);
    outcome.inspections = std::mem::take(&mut agent.efficiency_metrics.inspections);
    outcome.read_receipts = std::mem::take(&mut agent.efficiency_metrics.read_receipts);
    outcome.conversation = Some(ChildConversation {
        messages: agent.session.messages(),
        tools: agent
            .grant
            .as_ref()
            .map(|grant| grant.tools.clone())
            .unwrap_or_default(),
    });
    outcome
}

impl Grant<'_> {
    /// Saves one history message to the worker's transcript, when it has one.
    pub(in crate::agent) fn archive(&self, message: &Value) -> Result<()> {
        match &self.transcript {
            Some(sink) if crate::storage::transcript::is_history(message) => sink
                .record(message)
                .context("saving the worker's conversation"),
            _ => Ok(()),
        }
    }
}

impl Agent<'_> {
    /// Waits for this provider's request slot. `None` means the prepared request is obsolete: the
    /// worker was interrupted, or mail arrived that the next request must include.
    pub(in crate::agent) fn worker_request_slot(
        &mut self,
        ui: &mut dyn crate::agent::Ui,
    ) -> Option<crate::agent::model::provider_slots::Slot> {
        use crate::agent::model::provider_slots;
        let ui = std::cell::RefCell::new(ui);
        let config = self.auth_config.clone();
        provider_slots::acquire_checked(
            &config,
            || {
                self.worker_request_current(&mut **ui.borrow_mut())
                    .then_some(())
                    .ok_or(())
            },
            || ui.borrow_mut().notice(provider_slots::QUEUED_NOTICE),
        )
        .ok()
    }

    /// Whether a prepared request may still be sent. Mail taken here waits for the next request.
    pub(in crate::agent) fn worker_request_current(
        &mut self,
        ui: &mut dyn crate::agent::Ui,
    ) -> bool {
        self.steering.pending_tool = self.drain_steering(ui);
        self.steering.pending_tool.is_empty() && !self.interrupt.load(Ordering::SeqCst)
    }

    /// Applies settings its owner queued for this worker, before its next request. Returns whether
    /// the backend changed; after a failure the worker keeps the one it had.
    pub(in crate::agent) fn apply_worker_settings(
        &mut self,
        backend: &mut Backend,
        ui: &mut dyn crate::agent::Ui,
    ) -> bool {
        let Some(settings) = ui
            .owner()
            .and_then(|Owner(owner)| owner.take_worker_settings())
        else {
            return false;
        };
        let switched = self.switch_worker_backend(backend, &settings);
        if let Err(error) = &switched {
            ui.notice(&format!("worker settings not applied: {error:#}"));
        }
        if let Some(Owner(owner)) = ui.owner() {
            match &switched {
                Ok(()) => owner.worker_settings_applied(&settings, &self.auth_config),
                Err(error) => owner.worker_settings_failed(&format!("{error:#}")),
            }
        }
        switched.is_ok()
    }

    /// Every step that can fail runs before the swap.
    fn switch_worker_backend(
        &mut self,
        backend: &mut Backend,
        settings: &crate::agent::workers::live_tasks::control::WorkerSettings,
    ) -> Result<()> {
        let next =
            crate::agent::workers::live_tasks::control::apply_settings(self.config, settings)?;
        let mut fresh =
            crate::agent::make_backend(&next)?.with_cache_namespace(self.session.id(), &next)?;
        fresh.set_usage_scope(Some(self.usage_scope.clone()));
        let transcript = self
            .grant
            .as_ref()
            .and_then(|grant| grant.transcript.clone());
        let bound = fresh
            .bind_session(&next, &mut self.session)
            .and_then(|()| transcript.map_or(Ok(()), |sink| sink.worker_settings(settings)));
        if let Err(error) = bound {
            // The session must name the backend that stays active.
            return Err(
                match backend.bind_session(&self.auth_config, &mut self.session) {
                    Ok(()) => error,
                    Err(restore) => error.context(format!(
                        "the previous backend could not rebind: {restore:#}"
                    )),
                },
            );
        }
        std::mem::replace(backend, fresh).release();
        self.reset_local_route_state();
        self.route.reset();
        // The owner's context cap still applies; only what was learned about the old model goes.
        self.memory_ceiling = None;
        self.auth_config = next.clone();
        self.model_override = Some(next);
        Ok(())
    }

    /// Whether this is a worker whose assignment may not change anything. It cannot ask its owner
    /// for more: a call that needs approval is refused before the owner sees it.
    pub(in crate::agent) fn read_only_worker(&self) -> bool {
        self.grant
            .as_ref()
            .is_some_and(|grant| !grant.job.spec.mutates)
    }

    /// Names the worker in a summary its owner will be asked about.
    pub(in crate::agent) fn worker_summary(&self, summary: &str) -> String {
        match &self.grant {
            Some(grant) => format!("[{}] {summary}", grant.job.label),
            None => summary.to_owned(),
        }
    }

    /// Why a worker may not run `name`; `None` for a granted tool or an agent that is no worker.
    pub(in crate::agent) fn outside_worker_grant(&self, name: &str) -> Option<String> {
        let grant = self.grant.as_ref()?;
        (!grant.tools.iter().any(|granted| granted == name))
            .then(|| format!("invalid tool call: unknown or unavailable tool: {name}"))
    }

    /// A worker delegates through its own assignment, which bounds the depth, roles and tools of
    /// its descendants; its owner answers their approvals.
    pub(in crate::agent) fn worker_task(
        &mut self,
        backend: &mut Backend,
        args: &Value,
        ui: &mut dyn crate::agent::Ui,
    ) -> ToolOutput {
        let (Some(grant), Some(Owner(owner))) = (self.grant.as_ref(), ui.owner()) else {
            return ToolOutput::err("this worker has no owner to delegate through");
        };
        backend.release();
        let env = Env {
            config: &self.auth_config,
            workspace: &self.workspace,
            ext: &self.ext,
            layout: self.layout.as_ref(),
            harness: &self.version.harness,
            interrupt: &self.interrupt,
            usage: Some(&self.usage_scope),
            context_cap: Some(self.context_window()),
            agents_messages: &self.agents_messages,
            plan_mode: self.plan_mode,
            memory: self.memory_runtime.as_ref(),
        };
        crate::agent::workers::subagents::nested(env, grant.job, args, &grant.tools, owner)
    }

    /// Checks an answer against the assignment's `output_schema`; `None` when it has none.
    pub(in crate::agent) fn worker_schema_answer(&self, text: &str) -> Option<Result<(), String>> {
        let job = self.grant.as_ref()?.job;
        job.schema.as_ref()?;
        Some(finish(job, text).map(|_| ()))
    }

    /// Whether a worker only announced its next action. Its owner needs the report itself, for an
    /// investigation as much as for a change.
    pub(in crate::agent) fn worker_owes_report(&self, text: &str) -> bool {
        self.grant.is_some() && crate::agent::safety::stream_guards::announces_unexpected_stop(text)
    }

    /// A worker's last written text, kept when it stops without a report.
    pub(in crate::agent) fn worker_findings(&self) -> Option<String> {
        self.grant.as_ref()?;
        let messages = self.session.messages();
        last_written_findings(&messages).map(|text| {
            format!(
                "Last findings (unverified):\n{}",
                crate::agent::safety::guard::clip_evidence(text, 4096)
            )
        })
    }
}

/// Sends a worker's message or draft through its owner, which holds the team's mailbox.
pub(in crate::agent) fn worker_message(args: &Value, ui: &mut dyn crate::agent::Ui) -> ToolOutput {
    use crate::agent::workers::live_tasks;
    let Some(Owner(owner)) = ui.owner() else {
        return ToolOutput::err("this worker has no owner to message");
    };
    live_tasks::output(if args.get("output").is_some() {
        live_tasks::output_action(args).and_then(|args| owner.peer_output(args))
    } else {
        owner.peer_message(args)
    })
}
