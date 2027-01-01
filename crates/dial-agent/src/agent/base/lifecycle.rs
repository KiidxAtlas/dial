//! Agent construction, session lifecycle hooks and system prompt assembly.

use crate::agent::*;

/// System-prompt clauses for judgement the tool descriptions do not carry. A clause is emitted only
/// when its tool is offered or listed as loadable; mechanics (next-round activation, permissions,
/// batching, live runs) stay in each tool's own description.
fn capability_prose(offered: &[String], discoverable: &[(String, String)], direct: bool) -> String {
    let offered = offered.iter().any(|tool| tool == "web_search");
    if !offered && !discoverable.iter().any(|(tool, _)| tool == "web_search") {
        return String::new();
    }
    let step = if offered || direct {
        "use web_search"
    } else {
        "load web_search first"
    };
    format!(
        "\nFor live web research, {step}; cite source URLs and report real search or network failures rather than inventing results."
    )
}
/// The public route that can actually load a skill (not just manage skills or search tools).
#[derive(Clone, Copy)]
enum SkillLoader {
    Direct,
    Deferred,
}

impl SkillLoader {
    fn catalog(self, catalog: &str) -> String {
        let loader = match self {
            Self::Direct => "Load a skill by name with `skill` action=load.",
            Self::Deferred => {
                "To load a skill, first use `tools` action=load with names:[\"skill\"], then use `skill` action=load with the skill name."
            }
        };
        format!("{}\n{loader}\n", catalog.trim_end())
    }
}

impl Agent<'_> {
    /// Observe `session_end` as the agent goes away. Hooks cannot block teardown; their notices
    /// are recorded on the session. Called from the `Drop` impl in `compaction_runtime`, after
    /// compaction cancellation.
    pub(in crate::agent) fn observe_session_end(&self) {
        if !self.session_lifecycle {
            return;
        }
        if !crate::agent::safety::hooks::wanted(self.tool_hooks(), "session_end") {
            return;
        }
        self.observe_session_hook("session_end", self.cur_step, &AtomicBool::new(false));
    }

    fn observe_session_hook(&self, event: &str, step: u32, interrupt: &AtomicBool) {
        let notices = crate::agent::safety::hooks::observe(
            self.tool_hooks(),
            self.workspace.root(),
            event,
            json!({"session_id":self.session.id()}),
            interrupt,
        );
        self.record_hook_notices(event, step, notices);
    }

    fn record_hook_notices(&self, event: &str, step: u32, notices: Vec<String>) {
        for notice in notices {
            let _ = self.record(step, "hook_notice", json!({"event":event,"notice":notice}));
        }
    }

    /// Open the session lifecycle for a session new to this process: fires `session_start` and
    /// arms `session_end` for teardown. A rebuild of the same session uses
    /// `continue_session_lifecycle` instead.
    pub fn begin_session_lifecycle(&mut self) {
        self.initialize_coordination();
        self.session_lifecycle = true;
        self.observe_session_hook("session_start", 0, &self.interrupt);
    }

    /// Queue a bounded `additional_context` note from a lifecycle hook for the next model
    /// request. Notes are transient: delivered once, never written to session history.
    pub(in crate::agent) fn queue_hook_context(&mut self, note: Option<String>) {
        /// Notes held between requests; the oldest are dropped past this.
        const HELD: usize = 8;
        let Some(note) = note.filter(|note| !note.trim().is_empty()) else {
            return;
        };
        if !self.hook_context.contains(&note) {
            self.hook_context.push(note);
        }
        let excess = self.hook_context.len().saturating_sub(HELD);
        self.hook_context.drain(..excess);
    }

    /// The queued hook notes as transient request messages, emptying the queue.
    pub(in crate::agent) fn take_hook_context(&mut self) -> Vec<Value> {
        std::mem::take(&mut self.hook_context)
            .into_iter()
            .map(|note| json!({"role":"user","content":note,"dial_transient":true}))
            .collect()
    }

    /// `after_provider_response`: tell observers about a completed model response. Hooks cannot
    /// change it; their notices are recorded on the session.
    pub(in crate::agent) fn observe_provider_response(
        &self,
        model: &str,
        reply: &crate::llm::Reply,
        latency: std::time::Duration,
    ) {
        let mut notices = Vec::new();
        crate::agent::safety::hooks::provider_response(
            self.tool_hooks(),
            self.workspace.root(),
            model,
            reply,
            latency,
            &mut |notice| notices.push(notice.to_owned()),
        );
        self.record_hook_notices("after_provider_response", self.cur_step, notices);
    }

    /// `assistant_message`: a final assistant reply is complete. The text is already persisted
    /// and is never replaced or blocked here; a hook's `additional_context` is delivered with the
    /// next request (the next turn, since this reply ends the step).
    pub(in crate::agent) fn observe_assistant_message(
        &mut self,
        text: &str,
        step: u32,
        ui: &mut dyn Ui,
    ) {
        if !crate::agent::safety::hooks::wanted(self.tool_hooks(), "assistant_message") {
            return;
        }
        let payload = json!({
            "session_id": self.session.id(),
            "step": step,
            "text": crate::agent::window::prompt::truncate_chars(text, 8000),
        });
        let configured_hooks = self.tool_hooks();
        let root = self.workspace.root();
        let interrupt = self.interrupt.as_ref();
        let outcome = crate::agent::safety::hooks::with_heartbeat(ui, || {
            crate::agent::safety::hooks::fire_with(
                configured_hooks,
                root,
                "assistant_message",
                None,
                payload,
                interrupt,
            )
        });
        for notice in &outcome.notices {
            ui.event(&crate::agent::ui::ui_event::UiEvent::new(
                crate::agent::ui::ui_event::EventKind::Hook,
                notice,
            ));
        }
        // Observe-only: a block or failure never rewrites or withholds the reply.
        let context = outcome.context_note();
        self.queue_hook_context(context);
    }

    /// Run a cancelable `session_before_branch` / `session_before_switch` hook. `Err(reason)`
    /// means a hook refused the change and the caller must leave the session as it is.
    pub fn gate_session_change(&self, event: &str, detail: Value) -> Result<(), String> {
        let mut payload = detail;
        payload["session_id"] = json!(self.session.id());
        let mut notices = Vec::new();
        let result = crate::agent::safety::hooks::gate(
            self.tool_hooks(),
            self.workspace.root(),
            event,
            payload,
            self.interrupt.as_ref(),
            &mut |notice| notices.push(notice.to_owned()),
        );
        self.record_hook_notices(event, self.cur_step, notices);
        result.map_err(|reason| format!("{event} hook refused: {reason}"))
    }

    /// Take over the session lifecycle of the agent this one replaces, without firing
    /// `session_start` again. `session_end` fires when this agent goes away.
    pub fn continue_session_lifecycle(&mut self) {
        self.session_lifecycle = true;
    }

    /// Called before a same-session rebuild drops this agent: the replacement continues the
    /// session, so this agent must not fire `session_end`.
    pub fn hand_off_session_lifecycle(&mut self) {
        self.session_lifecycle = false;
    }

    /// Fire `session_end` while this agent still owns its session. Callers that take the session
    /// out of the agent (to hand it to the next agent) must call this first, or the event reports
    /// the placeholder session.
    pub fn end_session_lifecycle(&mut self) {
        self.observe_session_end();
        self.session_lifecycle = false;
        self.end_local_session();
    }
}

/// Mode-specific inputs required before constructing common turn and session state.
struct AgentInit {
    auth_config: Config,
    backend: Backend,
    image_input_supported: bool,
    version: Version,
    legacy_memory_migrated: bool,
    session: Session,
    workspace: Workspace,
    ext: Registry,
    approval: Approval,
    interrupt: Arc<AtomicBool>,
    hermetic: bool,
}

impl<'a> Agent<'a> {
    /// Full interactive/print agent for the project in `layout`.
    pub fn interactive(
        config: &'a Config,
        mut backend: Backend,
        layout: Layout,
        mut session: Session,
        subagent_backend: Option<(String, Backend)>,
        store: Option<&'a Store>,
        interrupt: Arc<AtomicBool>,
    ) -> Result<Self> {
        backend.bind_session(config, &mut session)?;
        let auth_config = session_auth_config(config, &backend, &mut session)?;
        let subagent_backend =
            if auth_config.for_role("small").provider.as_deref() == Some("chatgpt") {
                None
            } else {
                subagent_backend
            };
        let mut version = match store {
            Some(store) => store.active()?,
            None => Version {
                id: 0,
                parent: None,
                kind: "config".into(),
                harness: config.harness.clone(),
                adapter: None,
                status: "active".into(),
            },
        };
        let legacy_memory_migrated =
            crate::config::types::migrate_memory_tools(&mut version.harness);
        config.validate_harness(&version.harness)?;
        version.harness = config.effective_harness(&version.harness)?;
        let memory = if config.memory.backend
            == crate::config::memory_backend::MemoryBackendId::Provenance
        {
            Some(Arc::new(ProvenanceMemory::open(&layout)?))
        } else {
            None
        };
        let memory_runtime = if matches!(
            config.memory.backend,
            crate::config::memory_backend::MemoryBackendId::Off
                | crate::config::memory_backend::MemoryBackendId::Provenance
        ) {
            None
        } else {
            Some(
                crate::storage::memory_backend::MemoryRuntime::open_configured(
                    &layout,
                    config,
                    memory_authority(&session, 0),
                )?,
            )
        };
        if let Some(runtime) = &memory_runtime {
            runtime.bind_owner_cancel(interrupt.clone());
        }
        let codebase = if config.codebase.enabled {
            Some(Arc::new(Codebase::open(&layout)?))
        } else {
            None
        };
        let history = if config.codebase.enabled && config.codebase.history {
            Some(Arc::new(
                crate::tools::knowledge::history::ChangeHistory::open(&layout)?,
            ))
        } else {
            None
        };
        let checkpoints = Arc::new(Checkpoints::new(
            layout.checkpoints_dir().join(session.id()),
            layout.project_root.clone(),
        )?);
        let mode = config.resolved_edit_mode(&version.harness);
        layout.ensure_project_outside_storage()?;
        let workspace = configure(
            Workspace::new(&layout.project_root)?,
            config,
            mode,
            Some(&layout),
            Some(checkpoints.clone()),
        )?
        .with_artifacts(crate::storage::artifact::ArtifactStore::new(
            &layout.state_dir.join("artifacts"),
        )?);
        // Cargo build output is scoped per session so concurrent sessions do not share one target lock.
        let workspace = workspace.with_cargo_session(session.id())?;
        {
            // A new session takes over an idle earlier session's build output (one rename) so its
            // first build is incremental; output that has gone stale is removed in the background.
            crate::tools::exec::cargo_target::adopt_idle(
                workspace.root(),
                session.id(),
                crate::tools::exec::cargo_target::ADOPT_AFTER,
            );
            let root = workspace.root().to_path_buf();
            let keep = session.id().to_owned();
            let _ = std::thread::Builder::new()
                .name("dial-cargo-target-prune".into())
                .spawn(move || {
                    crate::tools::exec::cargo_target::prune_stale(
                        &root,
                        &keep,
                        crate::tools::exec::cargo_target::STALE_AFTER,
                    )
                });
        }
        let skills = skills::discover(&layout);
        let session_date = crate::agent::window::workspace_state::current_date_value();
        let parts = PromptParts {
            soul: crate::agent::window::context::soul(&layout),
            overrides: crate::agent::window::context::system_overrides(&layout),
            context: crate::agent::window::context::discover(
                &layout,
                config.experimental.context_overlap_dedup,
                &config.foreign_sources,
                &config.context_files.extra,
            ),
            workspace_map: crate::agent::window::prompt::compact_workspace_map(workspace.root()),
            date_line: format!("- Date: {session_date}\n"),
            skills: skills::catalog_block(&skills),
            // Standing memory guidance and auto-learn guidance; children receive the same text in `child.rs`.
            memory: [
                crate::storage::memory_backend::memory_guidance(&config.memory),
                crate::storage::memory_backend::autolearn_instructions(&config.memory),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join("\n\n"),
            system_template: None,
            system_template_error: None,
        };
        layout.ensure_project_outside_storage()?;
        let always =
            crate::agent::safety::approval::load(&layout.state_dir.join("permissions.toml"))?;
        let context_rule_catalog = (config.compaction.experimental_context_management
            && config.portable_rules.enabled)
            .then(|| {
                Arc::new(crate::agent::safety::rules::Catalog::discover(
                    &layout,
                    workspace.root(),
                    &config.portable_rules,
                ))
            });
        let image_input_supported = backend.accepts_image_input();
        let session_review =
            crate::agent::behavior::session_review::Review::restore(&session.control_state());
        // The screen replay recorder is process-wide; each full agent build applies its setting.
        crate::computer::replay::reconcile(config);
        let experience = if config.improve.enabled && config.assistance.enabled {
            crate::storage::experience::Experience::open(&layout)
                .ok()
                .map(Arc::new)
        } else {
            None
        };
        let assistance = crate::agent::model::assistance::State::restore(&session.control_state());
        let modes = modes::State::restore(&session.control_state());
        let mut agent = Self::from_init(
            config,
            store,
            AgentInit {
                auth_config,
                backend,
                image_input_supported,
                version,
                legacy_memory_migrated,
                session,
                workspace,
                ext: Registry::standard(config, {
                    let mut native = crate::computer::tools(config);
                    native.extend(crate::weights::tool::tools(config));
                    native
                }),
                approval: config.approval,
                interrupt,
                hermetic: false,
            },
        )?;
        agent.experience = experience;
        agent.assistance = assistance;
        agent.modes = modes;
        agent.layout = Some(layout);
        agent.memory = memory;
        agent.memory_runtime = memory_runtime;
        agent.codebase = codebase;
        agent.history = history;
        agent.checkpoints = Some(checkpoints);
        agent.always = always;
        agent.context_rule_catalog = context_rule_catalog;
        agent.parts = parts;
        agent.subagent_backend = subagent_backend;
        agent.session_date = session_date;
        agent.session_review = session_review;
        if let Some(memory) = &agent.memory {
            agent
                .ext
                .register_native(crate::tools::knowledge::provenance::tool(
                    memory.clone(),
                    agent.session.id().to_owned(),
                ));
        }
        if let Some(cache) = &agent.codebase {
            agent
                .ext
                .register_native(crate::tools::knowledge::codebase::tool(
                    cache.clone(),
                    agent.session.id().to_owned(),
                ));
        }
        if let Some(history) = &agent.history {
            agent
                .ext
                .register_native(crate::tools::knowledge::history::tool(history.clone()));
        }
        agent.restore_control()?;
        agent.record_main_model_route("Main backend initialized for this process from the supplied session selection; earlier launch-selection provenance unavailable (not recorded)");
        agent.initialize_coordination();
        agent.live_tasks.bind(agent.session.runtime());
        agent.rebuild_system();
        Ok(agent)
    }

    /// Hermetic agent for sealed evaluation and self-play: no user memory, skills, context files or
    /// persistence of its own. With a `store` it records trajectories (self-play only).
    pub(in crate::agent) fn hermetic(
        config: &'a Config,
        backend: Backend,
        version: &Version,
        workspace: &Path,
        store: Option<&'a Store>,
        domain: Option<String>,
    ) -> Result<Self> {
        let mut version = version.clone();
        // Bound evaluation cost: a stuck candidate must fail, not run for an hour.
        version.harness.max_steps = version.harness.capped_steps(24);
        let legacy_memory_migrated =
            crate::config::types::migrate_memory_tools(&mut version.harness);
        config.validate_harness(&version.harness)?;
        let mut strict = config.clone();
        strict.sandbox.mode = SandboxMode::Strict;
        // Hermetic evaluation measures the harness itself, without the local-route grammar default.
        let mode = config.base_edit_mode(&version.harness);
        let workspace = configure_strict(Workspace::new(workspace)?, &strict, mode)?;
        let image_input_supported = backend.accepts_image_input();
        let mut agent = Self::from_init(
            config,
            store,
            AgentInit {
                auth_config: config.clone(),
                backend: backend.without_steering(),
                image_input_supported,
                version,
                legacy_memory_migrated,
                session: Session::ephemeral(),
                workspace,
                ext: Registry::new().with_shell_backend(config.shell.backend),
                approval: Approval::Auto,
                interrupt: Arc::new(AtomicBool::new(false)),
                hermetic: true,
            },
        )?;
        agent.domain_override = domain;
        agent.live_tasks.bind(agent.session.runtime());
        agent.rebuild_system();
        Ok(agent)
    }

    /// A worker: the same agent, limited to what its owner granted. It keeps its own `session` and
    /// asks its owner, through `Ui::owner`, before every call that needs permission. The owner
    /// lends a backend for each turn, so none is held here.
    pub(in crate::agent) fn worker(
        env: crate::agent::workers::subagents::Env<'a>,
        image_input_supported: bool,
        session: Session,
        grant: crate::agent::workers::child::Grant<'a>,
    ) -> Result<Self> {
        let mut harness = env.harness.clone();
        harness.max_steps = grant.job.max_steps;
        let backend = crate::agent::model::backend::unconfigured_backend(
            env.config,
            "the worker's owner has not lent a model connection",
        );
        let mut agent = Self::from_init(
            env.config,
            None,
            AgentInit {
                auth_config: env.config.clone(),
                backend,
                image_input_supported,
                version: Version {
                    id: 0,
                    parent: None,
                    kind: "worker".into(),
                    harness,
                    adapter: None,
                    status: "active".into(),
                },
                legacy_memory_migrated: false,
                session,
                workspace: env.workspace.clone(),
                ext: env.ext.clone(),
                approval: env.config.approval,
                interrupt: env.interrupt.clone(),
                hermetic: false,
            },
        )?;
        agent.layout = env.layout.cloned();
        agent.context_cap = env.context_cap;
        agent.plan_mode = env.plan_mode;
        agent.grant = Some(grant);
        agent.session_date = crate::agent::window::workspace_state::current_date_value();
        if let Some(usage) = env.usage {
            agent.usage_scope = usage.worker();
        }
        agent.live_tasks.bind(agent.session.runtime());
        agent.rebuild_system();
        Ok(agent)
    }

    fn from_init(config: &'a Config, store: Option<&'a Store>, init: AgentInit) -> Result<Self> {
        Ok(Self {
            cancellation: Default::default(),
            step_probe: None,
            session_lifecycle: false,
            config,
            auth_config: init.auth_config,
            backend: Some(init.backend),
            experience: None,
            assistance: Default::default(),
            layout: None,
            session: init.session,
            workspace: init.workspace,
            ext: init.ext,
            hook_context: Vec::new(),
            peer_state: Default::default(),
            monitor_state: Default::default(),
            work_wake: Default::default(),
            shared_runs: Default::default(),
            todo: TodoList::default(),
            memory: None,
            codebase: None,
            worker_index: None,
            guardrails: Default::default(),
            history: None,
            memory_runtime: None,
            checkpoints: None,
            store,
            approval: crate::config::types::LiveApproval::new(init.approval),
            always: Vec::new(),
            plan_mode: false,
            session_cost: None,
            pending_plan: None,
            model_override: None,
            plan_model_prior: None,
            latest_plan: None,
            callback_question_results: Vec::new(),
            pending_context_rollover: None,
            exploration: Default::default(),
            modes: modes::State::default(),
            context_notes_reminder_boundary: None,
            active_side_namespace: None,
            context_rule_catalog: None,
            interrupt: init.interrupt,
            wrap_up_thinking: Arc::new(AtomicBool::new(false)),
            omni_runtime: Default::default(),
            hermetic: init.hermetic,
            grant: None,
            domain_override: None,
            trajectory: None,
            last_trajectory: None,
            training_capture: crate::agent::memory::training::Capture::default(),
            logging: true,
            verifications: Vec::new(),
            behavioral_checks: Vec::new(),
            step_checks: StepChecks::default(),
            background: Default::default(),
            steering: Default::default(),
            portable_callback_intercepted: false,
            edit_preview_intercepted: false,
            pending_batch_approvals: Vec::new(),
            ask_before_web: false,
            pending_check: None,
            verify_batch: Default::default(),
            cur_step: 0,
            last_prompt_tokens: 0,
            context_meter: crate::agent::window::context_meter::ContextMeter::default(),
            reported_messages: 0,
            version: init.version,
            workflow_metrics: Default::default(),
            efficiency_metrics: Default::default(),
            session_review: Default::default(),
            prefix_resets: Default::default(),
            workflow_started: Instant::now(),
            request_phase: crate::adaptive::State::begin(
                crate::learn::task_policy::Kind::General,
                "",
            ),
            task_policy: crate::learn::task_policy::Policy::for_prompt(""),
            repair_tracker: Default::default(),
            repair_sequence: 0,
            task_packet: Default::default(),
            system: String::new(),
            system_messages: Vec::new(),
            agents_messages: Vec::new(),
            parts: PromptParts {
                soul: None,
                overrides: (None, None),
                context: Vec::new(),
                workspace_map: String::new(),
                date_line: String::new(),
                skills: String::new(),
                memory: String::new(),
                system_template: None,
                system_template_error: None,
            },
            subagent_backend: None,
            role_backends: BTreeMap::new(),
            context_cap: None,
            memory_ceiling: None,
            route: Default::default(),
            enabled_tools: HashSet::new(),
            tool_routing: Default::default(),
            compaction_retry_carry: None,
            lean_tools: false,
            local_escalation: Default::default(),
            local_session: Default::default(),
            metrics: AgentMetrics::default(),
            usage_scope: llm::usage::Scope::default().next_turn(config.harness.max_steps)?,
            cache_warm: None,
            preparation: Default::default(),
            compaction_runtime:
                crate::agent::compact::compaction_runtime::CompactionRuntime::default(),
            memory_controller: crate::agent::memory::memory_controller::Controller::default(),
            usage_cost_base: 0.0,
            session_cost_warn: None,
            last_auto_thinking: None,
            live_tasks: crate::agent::workers::live_tasks::LiveTasks::default(),
            workflow_contracts: Default::default(),
            side_questions: Default::default(),
            superseded: crate::agent::workflow::evidence::Supersession::default(),
            legacy_memory_migrated: init.legacy_memory_migrated,
            pending_type: None,
            active_client_context: None,
            turn_no_tools: false,
            spoken_replies: None,
            active_identity_context: None,
            identity_read_only_root: None,
            last_vcs_notice: None,
            vcs_probe: None,
            session_date: String::new(),
            last_route_notice: None,
            image_input_supported: init.image_input_supported,
            request_prefix: Default::default(),
            file_snapshot: None,
        })
    }

    fn skill_loader(&self, tools: &[String]) -> Option<SkillLoader> {
        if !self.controller_operation_available("skill") {
            return None;
        }
        if tools.iter().any(|tool| tool == "skill")
            || (self.advertise_direct_calls()
                && self.tool_eligible("skill")
                && !self.tool_routing.is_suppressed("skill"))
        {
            Some(SkillLoader::Direct)
        } else if tools.iter().any(|tool| tool == "tool_search")
            && self.controller_operation_available("tool_load")
        {
            Some(SkillLoader::Deferred)
        } else {
            None
        }
    }

    /// Pointer to up to `self.config.skills.max_hints` enabled skills for the user's message.
    /// Returns `None` when `skillful` is disabled or `skills.max_hints` is `0`.
    /// When decision advice is enabled and a decision model is assigned, iteratively picks up to
    /// `max_hints` skills (with a `none` stop choice) via the single-choice judgment API;
    /// otherwise falls back to deterministic word-overlap matching.
    pub(in crate::agent) fn skill_hint(&self, user_text: &str) -> Option<String> {
        let max_hints = self.config.skills.max_hints;
        if self.modes.skillful == Some(false) || max_hints == 0 {
            return None;
        }
        let layout = self.layout.as_ref()?;
        let loader = self.skill_loader(&self.offered())?;
        let visible: Vec<_> = skills::discover(layout)
            .into_iter()
            .filter(|skill| self.modes.launch.skill_visible(&skill.name))
            .collect();
        let skill_offered = matches!(loader, SkillLoader::Direct);
        if let Some(picked) = self.decision_skill_names(&visible, user_text, max_hints) {
            let names: Vec<&str> = picked.iter().map(String::as_str).collect();
            return skills::format_hint(&names, skill_offered);
        }
        skills::match_hint_limit(&visible, user_text, skill_offered, max_hints)
    }

    fn decision_skill_names(
        &self,
        visible: &[skills::Skill],
        user_text: &str,
        max_hints: usize,
    ) -> Option<Vec<String>> {
        if !self.config.decision_advice
            || self.hermetic
            || self.auth_config.role_selection("decision").is_none()
            || !crate::judgment::eligible_context(user_text)
        {
            return None;
        }
        pick_top_skills(visible, user_text, max_hints, |question| {
            self.decision_advice(question)
        })
    }

    pub(in crate::agent) fn rebuild_system(&mut self) {
        if let Some(grant) = &self.grant {
            self.system = grant
                .system
                .iter()
                .filter_map(|message| message["content"].as_str())
                .collect();
            self.system_messages = grant.system.clone();
            return;
        }
        let offered = self.offered();
        // The interceptor names a dedicated tool only when this request offers it. The small and
        // lean local tiers refuse edits that add parser errors (the edit tool's `allow_syntax_errors`).
        let syntax_block = matches!(
            self.local_tier(),
            Some(
                crate::agent::model::local_profile::Tier::Small
                    | crate::agent::model::local_profile::Tier::Lean
            )
        );
        let interceptor_loadable: Vec<String> = if offered
            .iter()
            .any(|name| matches!(name.as_str(), "tool_search" | "tool_load"))
        {
            self.discoverable_tools(&offered)
                .into_iter()
                .map(|(name, _)| name)
                .collect()
        } else {
            Vec::new()
        };
        let mut bash_interceptor = self.config.bash_interceptor.clone();
        // Unattended runs skip default advisory `[hint]` nudges (which add tool-result noise and
        // never block), while still honoring explicit operator rules or `block` mode.
        if self.modes.launch.unattended && bash_interceptor == Default::default() {
            bash_interceptor.enabled = false;
        }
        self.workspace = self
            .workspace
            .clone()
            .with_bash_interceptor(bash_interceptor, self.interceptor_tools(&offered))
            .with_bash_interceptor_loadable(interceptor_loadable)
            .with_syntax_block(syntax_block);
        let stable = self.stable_tool_offer() && self.parts.system_template.is_none();
        let mut policy_tools = if stable {
            self.stable_core_tools()
        } else {
            offered.clone()
        };
        // Guidance that names a consolidated member stays while its successor is offered.
        let members: Vec<String> = policy_tools
            .iter()
            .flat_map(|name| self.ext.folded_members(name))
            .map(str::to_owned)
            .collect();
        policy_tools.extend(members);
        // In stable mode, derive the loadable-tools list from the fixed core (`policy_tools`)
        // rather than dynamically mutated `offered` so the model knows every specialist exists
        // without churning the cached system-prompt prefix when a tool is loaded mid-session.
        let can_load = policy_tools
            .iter()
            .any(|name| matches!(name.as_str(), "tool_search" | "tool_load"));
        let discoverable = if stable {
            if can_load {
                self.public_discoverable_tools(&policy_tools)
            } else {
                Vec::new()
            }
        } else {
            self.public_discoverable_tools(&offered)
        };
        // A window-overflow fallback needs the lean instructions as well as lean schemas.
        let lean = self.lean_tools || self.lean_local() || self.local_escalated();
        // A restricted profile can opt into minimal guidance without a discovery tool.
        let shell_only = self.compact_task() && policy_tools.as_slice() == ["bash"];
        let simple = self.simple_local()
            || self.minimal_unattended()
            || (shell_only && self.config.efficiency.minimal_unattended);
        let loadable_signatures = if lean && !self.lean_tools && !simple {
            self.loadable_signatures(&discoverable)
        } else {
            Vec::new()
        };
        let mut overrides = self.parts.overrides.clone();
        if self.lean_local()
            && let Some(text) = &self.modes.launch.append_system_prompt_local
        {
            overrides.1 = Some(text.clone());
        }
        if let Some(extra) = self
            .effective_config()
            .active_model_profile()
            .and_then(|profile| profile.system_instructions.as_deref())
        {
            overrides.1 = Some(match overrides.1.take() {
                Some(append) => format!("{}\n\n{}", append.trim(), extra.trim()),
                None => extra.to_owned(),
            });
        }
        let built = crate::agent::window::prompt::system_messages(
            crate::agent::window::prompt::Inputs {
                cwd: self.workspace.root(),
                runtimes: {
                    let mut runtimes = String::new();
                    if !self.hermetic && !self.parts.date_line.is_empty() {
                        runtimes.push_str(&self.parts.date_line);
                    }
                    // Reported whether or not eval is offered: without eval the shell is the only
                    // place helpers can run, and that is when a wrong-language helper costs most.
                    if !self.hermetic && self.tool_eligible("bash") {
                        runtimes.push_str(&format!(
                            "- Sandbox: {}\n",
                            self.workspace.sandbox_summary()
                        ));
                        let shell_languages =
                            tools::exec::shell::interpreter_guidance(&self.workspace);
                        if !lean {
                            // `session_inventory().compact()` already lists exact PATH versions;
                            // keep the shell-language line only when it adds bundled-Python or
                            // missing-python3 notes that PATH alone does not explain.
                            if shell_languages.contains("bundled")
                                || shell_languages.contains("No python3")
                            {
                                runtimes.push_str(&shell_languages);
                            }
                            let inventory = tools::fs::system::session_inventory();
                            if shell_only {
                                runtimes.push_str(&inventory.compact_machine());
                            } else {
                                runtimes.push_str(&inventory.compact());
                            }
                        } else {
                            runtimes.push_str(&shell_languages);
                        }
                    }
                    if self.config.computer_background_only && self.tool_eligible("computer") {
                        runtimes.push_str("- Computer use is background only. Use action=call for inspection, accessibility press/setValue or window act.press/act.fill/act.background with element targets. No scripts, keyboard, pointer, focus, takeover, clipboard, app launches or guest fallback. Stop if unsupported; never bypass via another tool.\n");
                    }
                    if !self.hermetic
                        && crate::computer::replay::enabled(self.config)
                        && self.tool_eligible("read")
                    {
                        runtimes.push_str(
                            "- Screen replay is on: use `read` `sys://screen/last/<secs>` for recent screen activity or captured audio. Match speech with sampled window focus and frames, then use `sys://screen/around/<anchor>` for the lead-up and replies or `sys://screen/at/<anchor>` for frame detail (`sys://screen/ocr/<anchor>` for visible text). Distinguish what the replay shows from inferred references. Never identify a person from an audio source, anonymous speaker label, or visible name alone; only attribute speech with corroborating evidence such as a contemporaneous, unambiguous active-speaker indicator.\n",
                        );
                    }
                    if !self.hermetic && !self.lean_tools && !self.parts.workspace_map.is_empty() {
                        runtimes.push_str(&self.parts.workspace_map);
                    }
                    if !self.hermetic
                        && self.tool_eligible("verify")
                        && let Some(checks) =
                            crate::agent::window::workspace_state::configured_checks_line(
                                self.config,
                            )
                    {
                        runtimes.push_str(&checks);
                    }
                    let eval_in_policy = policy_tools.iter().any(|tool| tool == "eval");
                    // The short local prompt leaves eval's launcher notes to its loaded definition.
                    // A compact task run does the same for an eval it has not loaded.
                    let eval_on_demand = self.compact_task() && !eval_in_policy;
                    if !self.hermetic && !simple && !eval_on_demand && self.tool_eligible("eval") {
                        runtimes.push_str(&tools::exec::eval::runtime_guidance(
                            self.workspace.root(),
                            self.config,
                        ));
                        if eval_in_policy {
                            use crate::config::tools::eval::EvalLanguage;
                            let helpers = if !self.config.eval.portable_helpers {
                                ""
                            } else if self.config.eval.default_language == EvalLanguage::JavaScript
                            {
                                " with `await dial.cases(name, predicate, yes, no)` or `await dial.search(prop, {gen})`"
                            } else {
                                " with `dial.cases(name, predicate, yes, no)` or `dial.search(prop, gen)`"
                            };
                            runtimes.push_str(&format!("- Eval: reuse unchanged inputs; batch cases{helpers} and check saved results.\n"));
                        }
                    }
                    runtimes
                },
                harness: &self.version.harness,
                edit_mode: self.edit_mode(),
                soul: self.parts.soul.clone(),
                overrides,
                context: &self.parts.context,
                skills: if self.parts.skills.trim().is_empty()
                    || ((self.minimal_tools() || lean || self.modes.launch.unattended)
                        && !offered.iter().any(|tool| tool == "skill"))
                {
                    String::new()
                } else {
                    self.skill_loader(&policy_tools)
                        .map(|loader| loader.catalog(&self.parts.skills))
                        .unwrap_or_default()
                },
                // Unattended runs and the short local offer defer `memory`; its guidance waits until
                // the tool is loaded.
                memory: if (self.modes.launch.unattended || simple)
                    && !offered
                        .iter()
                        .any(|tool| tool == crate::storage::memory_backend::TOOL_NAME)
                {
                    String::new()
                } else {
                    self.parts.memory.clone()
                },
                tools: &policy_tools,
                discoverable: &discoverable,
                loadable_signatures: &loadable_signatures,
                template: self.parts.system_template.as_ref(),
                lean,
                context_overflow: self.lean_tools,
                concise_guidance: self.config.efficiency.enabled && !self.hermetic,
                compact_task: self.compact_task(),
                habits: self.config.habits,
                prefer_subagents: self.config.task.prefer_subagents,
                one_call: self.local_one_call(),
                simple,
                worked_example: self.local_one_call(),
                direct_calls: self.advertise_direct_calls(),
                reasoning_strategy: if self.hermetic {
                    Default::default()
                } else {
                    self.config.experimental.reasoning_strategy
                },
                unattended: self.modes.launch.unattended,
            },
        );
        let mut messages = match built {
            Ok(messages) => {
                self.parts.system_template_error = None;
                messages
            }
            // Keep the last good prompt; turns refuse to run until the template renders again.
            Err(error) => {
                self.parts.system_template_error = Some(format!("{error:#}"));
                return;
            }
        };
        let mut system = String::new();
        if !self.hermetic {
            if !stable {
                system.push_str(&capability_prose(
                    &offered,
                    &discoverable,
                    self.advertise_direct_calls(),
                ));
            }
            let has_mcp_tools = offered.iter().any(|name| name.starts_with("mcp__"))
                || discoverable
                    .iter()
                    .any(|(name, _)| name.starts_with("mcp__"));
            if self.catalog().iter().any(|name| name == "mcp_servers")
                && (!self.modes.launch.unattended || has_mcp_tools)
            {
                // Trust and approval boundaries are stated once in the tool policy; this adds
                // only what the MCP catalog index does not: configuration is not a connection.
                system.push_str("\nConfigured MCP servers are not connection evidence; when available, `mcp` action=list reports actual runtime status and registered tools.");
            }
        }
        // Deferred or disallowed servers do not add instructions to unrelated requests. Loading
        // a tool rebuilds this prefix and restores its server's guidance before the next call.
        if let Some(servers) =
            crate::agent::window::prompt::mcp_instructions(self.ext.mcp_instructions_for(&offered))
        {
            messages.push(json!({"role":"system","content":servers}));
        }
        if !system.is_empty() {
            messages.push(json!({"role":"system","content":system}));
        }
        llm::prompt::order(&mut messages);
        self.agents_messages =
            crate::agent::window::prompt::worker_instruction_messages(&self.parts.context);
        if messages == self.system_messages {
            return;
        }
        self.system = messages
            .iter()
            .filter_map(|message| message["content"].as_str())
            .collect();
        self.system_messages = messages;
    }

    /// Session modes that can change between requests: plan mode, the external-thinking
    /// instruction and MCP servers still connecting. They are restated from current state on each
    /// request as a transient tail notice rather than written into the cached system prefix, so a
    /// toggle never rewrites that prefix and replay, resume and compaction need no extra record.
    /// Clear deduplication caches for turn-start orientation notices so compaction/rollover re-emits them.
    pub(in crate::agent) fn reset_ephemeral_orientation(&mut self) {
        self.last_vcs_notice = None;
        self.background.last_notice = None;
        self.last_route_notice = None;
    }

    pub(in crate::agent) fn mode_notice(&self) -> Option<String> {
        let mut lines = Vec::new();
        if self.can_offer_live_speech() {
            lines.push("Spoken replies are enabled: for a longer tool step, make a separate speech tool call (`action: speak`) before starting the work. Say what you're about to do in one short line, then proceed without waiting for playback. Skip quick steps and updates already given. Keep each line to 200 characters and send no more than one every five seconds; skip rate-limited updates rather than retrying or waiting. Put progress in the tool, not in assistant prose. Give the final answer separately without repeating the progress line.".to_owned());
        }
        if self.plan_mode {
            lines.push("Plan mode is on: read-only exploration; no edits or code execution. Submit the full plan with plan action=exit_plan and await approval.".to_owned());
        }
        match self.approval() {
            Approval::Readonly => {
                lines.push(
                    "Readonly approval: edits, shell writes and other mutations are refused."
                        .to_owned(),
                );
            }
            Approval::Ask => {
                lines.push(
                    "Ask approval: edits, writes and shell commands require approval.".to_owned(),
                );
            }
            Approval::Write => {
                lines.push("Write approval: workspace edits and non-destructive shell commands run directly; destructive or outside-workspace actions ask.".to_owned());
            }
            Approval::Auto | Approval::Yolo => {}
        }
        if let Some(instruction) = self.external_thinking_instruction() {
            lines.push(instruction.to_owned());
        }
        if !self.hermetic {
            let rw_roots = self.workspace.additional_roots();
            if !rw_roots.is_empty() {
                let shown: Vec<String> = rw_roots
                    .iter()
                    .take(8)
                    .map(|p| p.display().to_string())
                    .collect();
                let suffix = if rw_roots.len() > 8 {
                    format!(" (+{} more)", rw_roots.len() - 8)
                } else {
                    String::new()
                };
                lines.push(format!(
                    "Additional workspace roots (read/write): {}{suffix}",
                    shown.join(", ")
                ));
            }
            let ro_roots = self.workspace.read_only_roots();
            if !ro_roots.is_empty() {
                let shown: Vec<String> = ro_roots
                    .iter()
                    .take(8)
                    .map(|p| p.display().to_string())
                    .collect();
                let suffix = if ro_roots.len() > 8 {
                    format!(" (+{} more)", ro_roots.len() - 8)
                } else {
                    String::new()
                };
                lines.push(format!(
                    "Additional read-only roots: {}{suffix}",
                    shown.join(", ")
                ));
            }
            if !rw_roots.is_empty() || !ro_roots.is_empty() {
                lines.push(
                    "Workspace scope only, not a new request or approval. Follow the current user task; no acknowledgment needed."
                        .to_owned(),
                );
            }
            if !self.image_input_supported {
                lines.push("Model cannot read image inputs; don't rely on screenshots or image inspection.".to_owned());
            }
            if let Some(servers) = self.ext.mcp_connecting() {
                lines.push(format!(
                    "MCP connecting: {}. Built-in tools are ready now. A capability search with `tools` action=discover and `mcp` action=list wait for this inventory.",
                    servers.join(", ")
                ));
            }
            if let Some(servers) = self.ext.mcp_unavailable() {
                lines.push(format!(
                    "MCP unavailable: {}. Check `mcp` action=list when available before relying on these tools.",
                    servers.join(", ")
                ));
            }
        }
        (!lines.is_empty()).then(|| {
            format!(
                "<dial-notice kind=\"session_mode\">\n{}\n</dial-notice>",
                lines.join("\n")
            )
        })
    }

    /// Load, compile and validate a custom system-prompt template (`--system-prompt-template`).
    /// A template that fails to render leaves the previous prompt in place and is an error.
    pub fn set_system_prompt_template(&mut self, path: &Path) -> Result<()> {
        let template = crate::agent::window::prompt_template::compile(
            &crate::agent::window::prompt_template::load_file(path)?,
        )?;
        let previous = self.parts.system_template.replace(template);
        self.rebuild_system();
        if let Some(error) = self.parts.system_template_error.clone() {
            self.parts.system_template = previous;
            self.rebuild_system();
            anyhow::bail!("{error}");
        }
        Ok(())
    }

    pub(crate) fn system_messages(&self) -> Vec<Value> {
        self.system_messages.clone()
    }

    /// The edit grammar in effect: an escalated local route uses `replace` unless pinned; hermetic
    /// runs ignore the local-route default.
    pub(in crate::agent) fn edit_mode(&self) -> crate::config::types::EditMode {
        if self.hermetic {
            return self.auth_config.base_edit_mode(&self.version.harness);
        }
        self.escalated_edit_mode()
            .unwrap_or_else(|| self.auth_config.resolved_edit_mode(&self.version.harness))
    }

    /// Pick up a version the improvement loop admitted since this session started (between turns only,
    /// so a turn never changes harness mid-flight).
    pub(in crate::agent) fn refresh_version(
        &mut self,
        ui: &mut dyn Ui,
        prompt: &str,
    ) -> Result<()> {
        let Some(store) = self.store else {
            return Ok(());
        };
        if self.hermetic || self.version.id == 0 {
            return Ok(());
        }
        let mut active = crate::learn::profiles::select(store, store.active()?, prompt)?;
        if active.id == self.version.id {
            return Ok(());
        }
        let migrated = crate::config::types::migrate_memory_tools(&mut active.harness);
        if migrated {
            ui.diagnostic("Migrated legacy split memory tool selection to the single memory tool for this runtime; admitted history is unchanged.");
        }
        self.config.validate_harness(&active.harness)?;
        active.harness = self.config.effective_harness(&active.harness)?;
        crate::learn::adapter::verify_adapter(store, &active)?;
        self.version = active;
        self.workspace = self.workspace.clone().with_edit_mode(self.edit_mode());
        self.rebuild_system();
        ui.diagnostic(&format!("now running accepted version v{} (selected for this task from measured evaluation results)", self.version.id));
        Ok(())
    }
}

/// Most characters of each skill description sent as decision criteria.
const SKILL_DECISION_CRITERION_CHARS: usize = 240;

fn skill_criterion(description: &str) -> String {
    let compact: String = description.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = compact.chars();
    let head: String = chars
        .by_ref()
        .take(SKILL_DECISION_CRITERION_CHARS)
        .collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

/// Iteratively select up to `max_picks` relevant skills using the single-choice judgment API.
/// Returns `None` only when the first decision call fails (so callers fall back to word overlap);
/// returns `Some(vec![])` when the decision model explicitly chooses no skill.
fn pick_top_skills(
    visible: &[skills::Skill],
    user_text: &str,
    max_picks: usize,
    mut ask: impl FnMut(&crate::judgment::Question<'_>) -> Option<String>,
) -> Option<Vec<String>> {
    if visible.is_empty() || max_picks == 0 {
        return None;
    }
    let none_choice = if !visible.iter().any(|skill| skill.name == "none") {
        "none"
    } else if !visible.iter().any(|skill| skill.name == "no_skill") {
        "no_skill"
    } else {
        "__none__"
    };
    let mut remaining: Vec<(&str, String)> = visible
        .iter()
        .map(|skill| (skill.name.as_str(), skill_criterion(&skill.description)))
        .collect();
    let mut picked = Vec::with_capacity(max_picks.min(remaining.len()));
    for round in 0..max_picks {
        if remaining.is_empty() {
            break;
        }
        let mut choices: Vec<&str> = remaining.iter().map(|(name, _)| *name).collect();
        choices.push(none_choice);
        let mut criteria: Vec<&str> = remaining.iter().map(|(_, desc)| desc.as_str()).collect();
        criteria.push("No additional skill clearly applies to this request.");
        let question = if round == 0 {
            "Which skill best applies to the user's request? Pick none if no skill clearly helps."
        } else {
            "Which remaining skill also clearly applies to the user's request? Pick none if no additional skill helps."
        };
        let Some(choice) = ask(&crate::judgment::Question {
            question,
            choices: &choices,
            criteria: &criteria,
            context: user_text,
        }) else {
            return if picked.is_empty() {
                None
            } else {
                Some(picked)
            };
        };
        if choice == none_choice {
            break;
        }
        let Some(index) = remaining.iter().position(|(name, _)| *name == choice) else {
            break;
        };
        picked.push(choice);
        remaining.remove(index);
    }
    Some(picked)
}

#[cfg(test)]
mod tests;
