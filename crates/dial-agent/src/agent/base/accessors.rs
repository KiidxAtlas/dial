//! Agent accessors and session-level settings: session binding, tool registration, plan mode and permission rules.
use crate::config;

use crate::agent::*;

fn projected_names(schemas: Vec<Value>) -> Vec<String> {
    schemas
        .iter()
        .filter_map(|schema| {
            schema
                .pointer("/function/name")?
                .as_str()
                .map(str::to_owned)
        })
        .collect()
}

/// Validated incoming directory capabilities and checkpoint observer, prepared before teardown.
pub struct SessionWorkspace {
    session_id: String,
    workspace: Workspace,
    checkpoints: Option<Arc<Checkpoints>>,
}

impl std::fmt::Debug for SessionWorkspace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionWorkspace")
            .field("session_id", &self.session_id)
            .finish_non_exhaustive()
    }
}

impl<'a> Agent<'a> {
    pub fn session(&self) -> &Session {
        &self.session
    }

    /// Record an explicit user verdict on this session's finished turns in the stats ledger.
    pub fn record_feedback(&self, kind: crate::telemetry::FeedbackKind, turns: u64) {
        crate::telemetry::feedback(self.config, self.hermetic, self.session.id(), kind, turns);
    }
    /// The project this agent is working in; `/move` re-roots it, so callers must not use startup layout.
    pub fn layout(&self) -> Option<&Layout> {
        self.layout.as_ref()
    }
    /// Model in force for this session (the `/switch` override when set).
    pub fn model(&self) -> &str {
        &self.effective_config().model
    }
    pub fn session_mut(&mut self) -> &mut Session {
        self.reset_context_lifecycle();
        &mut self.session
    }

    /// Switch conversation branches in place. As on resume, the destination owns the task
    /// ledger, modes and file handles. Session-wide permissions, budget and checkpoints stay put.
    pub fn navigate_tree(&mut self, target: &str) -> Result<crate::storage::session::Navigation> {
        self.cancel_background_compaction();
        let navigation = self.session.navigate_to(target)?;
        if navigation.moved {
            self.reset_context_lifecycle();
            self.session_review = crate::agent::behavior::session_review::Review::restore(
                &self.session.control_state(),
            );
            self.restore_branch_runtime();
            self.rebuild_system();
        }
        Ok(navigation)
    }

    // Once the leaf or writer has changed, quarantine a failed restore on the backend
    // rather than reporting that an already committed move was refused.
    fn restore_branch_runtime(&mut self) {
        self.last_prompt_tokens = 0;
        self.pending_plan = None;
        self.latest_plan = None;
        self.cache_warm = None;
        self.context_meter = crate::agent::window::context_meter::ContextMeter::default();
        self.reported_messages = 0;
        if let Err(error) = self.restore_control()
            && let Some(backend) = &mut self.backend
        {
            backend.remember_session_error(error);
        }
    }

    /// Admit an operator shell command outside a provider tool round, without changing the
    /// provider's conversation. Authorization still belongs to the calling controller.
    pub fn begin_user_shell_intent(&mut self, condition: bool) -> Result<Option<String>> {
        let owner = if condition {
            "loop_condition"
        } else {
            "user_shell"
        };
        self.session.begin_nested_tool(owner, "bash")
    }

    pub fn settle_user_shell_intent(
        &mut self,
        intent: Option<String>,
        output: &ToolOutput,
    ) -> Result<()> {
        self.session.settle_nested_tool(
            intent,
            crate::tools::ToolStatus::from_output(output),
            output.execution.effects,
        )
    }

    /// The exact live subscription store and account used by this session, not the
    /// saved default or a project-supplied endpoint. Used only by local pin owners.
    pub fn chatgpt_pin_context(&self) -> Result<(&Path, &str)> {
        let config = self.effective_config();
        let (dir, account) = self
            .backend
            .as_ref()
            .and_then(Backend::chatgpt_account_binding)
            .context("The session has no live ChatGPT subscription binding")?;
        anyhow::ensure!(
            config.selection().provider == crate::llm::chatgpt::PROVIDER
                && config::paths::subscription_auth_dir(&config.user_dir)? == dir
                && self.session.control_state()["provider_identity"]["selection"]["account_id"]
                    == account,
            "Cannot prove the active ChatGPT subscription store"
        );
        Ok((dir, account))
    }

    /// Stage the complete replacement before committing one private journal change.
    /// Runtime model overrides and the existing private operator policy still apply.
    pub fn pin_chatgpt_account(&mut self, account: &str) -> Result<bool> {
        anyhow::ensure!(
            !self.maintenance_has_live_work(),
            "Wait for session work to finish before pinning an account"
        );
        let (dir, current) = self.chatgpt_pin_context()?;
        let config = self.effective_config();
        anyhow::ensure!(
            config
                .chatgpt_allowed_accounts
                .as_ref()
                .is_none_or(|ids| ids.contains(account)),
            "ChatGPT account is restricted by private global policy"
        );
        if current == account {
            crate::llm::chatgpt::resolve_account(dir, Some(account))?;
            return Ok(false);
        }
        anyhow::ensure!(
            !self
                .session
                .messages()
                .iter()
                .any(|message| message["dial_provider_content"]
                    .as_array()
                    .is_some_and(|items| items
                        .iter()
                        .any(|item| item["type"] == "dial_response_item"))),
            "ChatGPT account changed with native replay history; start a clean chat"
        );
        let mut scoped = config.with_account_id(account);
        scoped.chatgpt_pinned_accounts.insert(account.to_owned());
        let mut backend = make_backend(&scoped)?;
        anyhow::ensure!(
            backend.chatgpt_account_binding() == Some((dir, account)),
            "Could not isolate the requested ChatGPT account"
        );
        if self.hermetic {
            backend = backend.without_steering();
        }
        let mut state = self.session.control_state();
        if !state["provider_identity"]["selection"].is_object() {
            anyhow::bail!("The current session has no validated provider identity");
        }
        state["provider_identity"]["selection"]["account_id"] = json!(account);
        backend.bind_session_control(&scoped, &self.session, &mut state)?;
        let auth = session_auth_control(&scoped, &backend, self.session.id(), &mut state)?;
        self.session.set_control_state(state)?;
        self.backend = Some(backend);
        self.auth_config = auth;
        self.route.reset();
        self.cache_warm = None;
        self.role_backends.clear();
        self.subagent_backend = None;
        Ok(true)
    }
    pub fn version(&self) -> &Version {
        &self.version
    }
    pub fn steering_runtime(&self) -> serde_json::Value {
        self.backend
            .as_ref()
            .map(Backend::steering_runtime)
            .unwrap_or_else(|| serde_json::json!({"state":"unconfirmed"}))
    }

    pub fn adapter_monitor(&self) -> Option<crate::llm::provider::AdapterMonitor> {
        self.backend.as_ref().map(Backend::adapter_monitor)
    }

    /// Called between turns: unload resident models only after all child workers have finished.
    /// Keep backends and session history so the next turn can lazily reload the accepted version.
    pub fn release_idle_models(&mut self) -> bool {
        if self.backend.is_none() {
            return false;
        }
        let Ok(jobs) = self.live_tasks.status(None) else {
            return false;
        };
        if jobs
            .as_array()
            .is_none_or(|jobs| jobs.iter().any(|job| job["status"] == "running"))
        {
            return false;
        }
        if let Some(backend) = &mut self.backend {
            backend.release();
        }
        if let Some((_, backend)) = &mut self.subagent_backend {
            backend.release();
        }
        for backend in self.role_backends.values_mut() {
            backend.release();
        }
        true
    }
    /// Whether a Dial-managed local server is currently loaded in memory for this agent.
    pub fn local_model_resident(&self) -> bool {
        self.backend
            .as_ref()
            .is_some_and(Backend::has_resident_server)
    }
    /// A shared compute lease cannot be surrendered while another role still owns a server.
    pub fn any_local_model_resident(&self) -> bool {
        self.local_model_resident()
            || self
                .subagent_backend
                .as_ref()
                .is_some_and(|(_, backend)| backend.has_resident_server())
            || self
                .role_backends
                .values()
                .any(Backend::has_resident_server)
    }

    pub fn local_preload_available(&self) -> bool {
        self.backend
            .as_ref()
            .is_some_and(|backend| backend.is_managed_local() && backend.local_prefix_available())
    }

    /// Apply the same per-server expiry in terminal and RPC idle loops. A missing main
    /// backend means it may be borrowed by maintenance; never unlock compute then.
    pub fn expire_idle_local_models(&mut self) -> bool {
        let seconds = self.effective_config().preparation.local_idle_secs;
        seconds != 0
            && self.backend.is_some()
            && !self.compaction_runtime.has_live_worker()
            && self.any_local_model_resident()
            && self.release_idle_local_models(std::time::Duration::from_secs(seconds))
    }

    /// Share an external `wrap_up_thinking` signal so RPC clients can steer mid-thought streams.
    pub fn set_wrap_up_flag(&mut self, flag: Arc<AtomicBool>) {
        self.wrap_up_thinking = flag;
    }

    /// Pre-warm a Dial-managed local server ahead of Turn 1. No-op (`Ok(false)`) for hosted routes.
    pub fn warm_local_model(&mut self) -> Result<bool> {
        let interrupt = self.interrupt.clone();
        let Some(backend) = &mut self.backend else {
            return Ok(false);
        };
        backend.warm_local_server(interrupt)
    }

    /// Open the next hosted request's connection in the background; see
    /// [`crate::llm::provider::Backend::warm_connection`].
    pub fn warm_connection(&self) {
        if let Some(backend) = &self.backend {
            backend.warm_connection();
        }
    }

    /// Unload any Dial-managed local server that has been idle for at least `max_idle` (skipping
    /// while child jobs are running). Returns `true` when at least one server was released.
    pub fn release_idle_local_models(&mut self, max_idle: std::time::Duration) -> bool {
        let Ok(jobs) = self.live_tasks.status(None) else {
            return false;
        };
        if jobs
            .as_array()
            .is_none_or(|jobs| jobs.iter().any(|job| job["status"] == "running"))
        {
            return false;
        }
        let mut released = false;
        if let Some(backend) = &mut self.backend {
            released |= backend.release_if_idle(max_idle);
        }
        if let Some((_, backend)) = &mut self.subagent_backend {
            released |= backend.release_if_idle(max_idle);
        }
        for backend in self.role_backends.values_mut() {
            released |= backend.release_if_idle(max_idle);
        }
        released
    }
    /// Explicitly unload only this agent's managed server; next inference reloads the same model.
    pub fn restart_managed_model(&mut self) -> Result<()> {
        self.cancel_background_compaction();
        anyhow::ensure!(
            self.backend
                .as_ref()
                .is_some_and(Backend::supports_adapters),
            "Only Dial-managed local models can be restarted; external endpoints are never killed."
        );
        let jobs = self.live_tasks.status(None).map_err(anyhow::Error::msg)?;
        anyhow::ensure!(
            jobs.as_array()
                .is_some_and(|jobs| jobs.iter().all(|job| job["status"] != "running")),
            "Wait for running child jobs before restarting the managed model."
        );
        self.backend.as_mut().unwrap().release();
        Ok(())
    }

    /// Whether the active model accepts image input, so a client can refuse attachments early.
    pub fn accepts_image_input(&self) -> bool {
        self.backend
            .as_ref()
            .is_some_and(Backend::accepts_image_input)
    }

    /// Native audio/video the active route sends (none without a backend).
    pub fn accepts_media_input(&self) -> crate::llm::media::MediaInput {
        self.backend
            .as_ref()
            .map(Backend::accepts_media_input)
            .unwrap_or_default()
    }

    /// Move the main backend's resident local server out so the agent rebuilt after a settings
    /// change in this session can adopt it instead of reloading the weights.
    pub fn take_resident_server(&mut self) -> Option<crate::llm::server::ModelServer> {
        self.backend
            .as_mut()
            .and_then(Backend::take_resident_server)
    }

    /// Adopt a server from [`Self::take_resident_server`]. The next request reuses it only while
    /// model, adapter, runtime, grammar and GGUF context still match; otherwise it is replaced.
    /// A non-local backend drops it, which stops the process.
    pub fn adopt_resident_server(&mut self, server: crate::llm::server::ModelServer) {
        if let Some(backend) = self.backend.as_mut() {
            backend.adopt_resident_server(server);
        }
    }

    /// The configured MCP servers this agent connected, for the agent rebuilt after a settings
    /// change to adopt through [`crate::tools::integrations::mcp::retain`] instead of reconnecting.
    pub fn mcp_handoff(
        &self,
    ) -> Option<std::sync::Arc<crate::tools::integrations::mcp::Connecting>> {
        self.ext.mcp_handoff()
    }
    pub fn todo(&self) -> &TodoList {
        &self.todo
    }
    pub fn restore_todo(&mut self, snapshot: &Value) -> Result<()> {
        self.todo
            .restore_scoped(snapshot, &self.session.control_state())
            .map_err(anyhow::Error::msg)
    }
    /// Progress for `/todo`: revalidates existing observations, then joins deliverables with
    /// controller-current check status and live worker acceptance. It never runs checks. Owners
    /// are not recorded, so none is reported. `jobs` is `Null` when the registry cannot be read.
    pub fn progress_view(&mut self) -> serde_json::Value {
        self.refresh_check_inputs();
        let state = self.session.control_state();
        serde_json::json!({
            "reconciliation": self.deliverable_reconciliation(&state["working_state"]),
            "jobs": self.live_tasks.status(None).unwrap_or(serde_json::Value::Null),
        })
    }
    pub fn checkpoints(&self) -> Option<&Arc<Checkpoints>> {
        self.checkpoints.as_ref()
    }
    pub fn set_approval(&mut self, approval: Approval) {
        self.approval.set(approval);
    }
    pub fn approval(&self) -> Approval {
        self.approval.get()
    }
    pub fn live_approval(&self) -> crate::config::types::LiveApproval {
        self.approval.clone()
    }
    /// Shared UI control handle for the session-owned background process registry.
    pub fn background_control(&self) -> Option<Arc<dyn crate::tools::integrations::ext::Tool>> {
        self.ext.get("bg").cloned()
    }
    /// Reuse the language servers already owned by this session.
    pub fn lsp_control(&self) -> Option<&dyn crate::tools::integrations::ext::Tool> {
        self.ext.get("lsp").map(AsRef::as_ref)
    }
    /// Stateful native adapters belong to one editor session; stateless services remain shared.
    pub fn fresh_session_tools(&self) -> Registry {
        self.ext.fork_session()
    }
    pub fn replace_session_tools(&mut self, tools: Registry) -> Registry {
        std::mem::replace(&mut self.ext, tools)
    }
    /// Validate incoming directory capabilities and checkpoint storage before a controller
    /// cancels work or removes a parked writer. Missing saved directories are not restored.
    ///
    /// # Errors
    /// Returns an error if workspace confinement, the Cargo lease, or checkpoint setup fails.
    pub fn prepare_session_workspace(&self, session: &Session) -> Result<SessionWorkspace> {
        self.prepare_session_workspace_with_roots(session, &[])
    }

    /// Prepare a session with controller-owned launch roots in addition to its saved grants.
    /// These roots are explicit launch authority, never roots inherited from the outgoing session.
    pub fn prepare_session_workspace_with_roots(
        &self,
        session: &Session,
        launch_roots: &[PathBuf],
    ) -> Result<SessionWorkspace> {
        let mut workspace = self.workspace.reroot(self.workspace.root())?;
        workspace = workspace.with_cargo_session(session.id())?;
        let mut dirs: Vec<_> = session
            .additional_dirs()
            .iter()
            .filter(|dir| dir.is_dir())
            .cloned()
            .collect();
        for root in launch_roots {
            if !dirs.contains(root) {
                dirs.push(root.clone());
            }
        }
        workspace = workspace.with_additional_roots(&dirs)?;
        workspace = workspace.with_read_only_roots(&self.modes.launch.read_only_dirs)?;
        let checkpoints = if let Some(layout) = &self.layout
            && self.checkpoints.is_some()
        {
            let checkpoints = Arc::new(Checkpoints::new(
                layout.checkpoints_dir().join(session.id()),
                layout.project_root.clone(),
            )?);
            checkpoints.set_added_roots(workspace.additional_roots());
            workspace = workspace.with_observer(Arc::new(CheckpointObserver(checkpoints.clone())));
            Some(checkpoints)
        } else {
            None
        };
        Ok(SessionWorkspace {
            session_id: session.id().to_owned(),
            workspace,
            checkpoints,
        })
    }

    /// Swap sessions and return the previous writer after incoming workspace preparation succeeds.
    ///
    /// # Errors
    /// Returns workspace or checkpoint preparation errors before cancelling outgoing work or
    /// replacing the active writer. A failed swap never reports an incoming writer as outgoing.
    pub fn swap_session(&mut self, session: Session) -> Result<Session> {
        let prepared = self.prepare_session_workspace(&session)?;
        Ok(self.swap_session_prepared(session, prepared))
    }

    /// Publish a session with the workspace prepared for its id, without fallible setup
    /// after the controller has cancelled work. A preparation must not be reused for another id.
    ///
    /// # Panics
    /// Panics if `prepared` was created for a different session id.
    pub fn swap_session_prepared(
        &mut self,
        session: Session,
        prepared: SessionWorkspace,
    ) -> Session {
        assert_eq!(
            session.id(),
            prepared.session_id,
            "prepared workspace belongs to another session"
        );
        self.cancel_background_compaction();
        self.memory_controller = crate::agent::memory::memory_controller::Controller::default();
        self.reset_context_lifecycle();
        self.live_tasks.cancel_all();
        // The outgoing session ends here, while its id is still the observed one.
        self.observe_session_end();
        let previous = std::mem::replace(&mut self.session, session);
        self.session_review =
            crate::agent::behavior::session_review::Review::restore(&self.session.control_state());
        self.live_tasks.bind(self.session.runtime());
        self.workspace = prepared.workspace;
        self.checkpoints = prepared.checkpoints;
        // The incoming session starts its own lifecycle.
        self.begin_session_lifecycle();
        // A swapped-in session starts its own cost budget: rebase the observed ledger so the
        // previous session's spend is no longer counted against this session's caps.
        self.session_cost = None;
        self.usage_cost_base = -self.usage_scope.observed_cost().unwrap_or(0.0);
        self.session_cost_warn = None;
        if let Some(memory) = &self.memory_runtime {
            memory.resume(memory_authority(&self.session, 0));
        }
        if let Some(backend) = &mut self.backend {
            match backend.bind_session(self.config, &mut self.session) {
                Ok(()) => match session_auth_config(self.config, backend, &mut self.session) {
                    Ok(config) => self.auth_config = config,
                    Err(error) => backend.remember_session_error(error),
                },
                Err(error) => backend.remember_session_error(error),
            }
        }
        self.role_backends.clear();
        self.subagent_backend = None;
        // "Always allow this session" grants belong to the outgoing session; only the saved
        // permissions file carries over.
        self.always = match self.layout.as_ref().map(|layout| {
            crate::agent::safety::approval::load(&layout.state_dir.join("permissions.toml"))
        }) {
            Some(Ok(rules)) => rules,
            Some(Err(error)) => {
                if let Some(backend) = &mut self.backend {
                    backend.remember_session_error(error);
                }
                Vec::new()
            }
            None => Vec::new(),
        };
        // The loaded-window cap was probed for the outgoing session's model.
        self.context_cap = None;
        self.memory_ceiling = None;
        self.route.reset();
        self.restore_branch_runtime();
        if let Err(error) = self.reinstall_session_model()
            && let Some(backend) = &mut self.backend
        {
            backend.remember_session_error(error);
        }
        if let Some(memory) = &self.memory {
            self.ext
                .register_native(crate::tools::knowledge::provenance::tool(
                    memory.clone(),
                    self.session.id().to_owned(),
                ));
        }
        if let Some(cache) = &self.codebase {
            self.ext
                .register_native(crate::tools::knowledge::codebase::tool(
                    cache.clone(),
                    self.session.id().to_owned(),
                ));
        }
        self.rebuild_system();
        previous
    }
    pub fn backend_description(&self) -> String {
        self.backend
            .as_ref()
            .map_or("none".into(), Backend::describe)
    }
    /// The window to plan against: what is configured, limited by what the server really loaded.
    pub fn context_window(&self) -> u32 {
        let window = match self.context_cap {
            Some(loaded) => self
                .effective_config()
                .requested_context_window()
                .map_or(loaded, |limit| limit.min(loaded)),
            None => self.auth_config.context_window,
        };
        self.memory_ceiling
            .map_or(window, |ceiling| window.min(ceiling))
    }
    /// Lower the planning window after the local server ran out of memory prefilling a request of
    /// about `failed_tokens`: plan below it so compaction runs before the next out-of-memory
    /// failure. Never raises an existing ceiling; returns the new window when it changed.
    pub(in crate::agent) fn learn_memory_ceiling(&mut self, failed_tokens: u64) -> Option<u32> {
        const MIN_CEILING: u64 = 8_192;
        let before = self.context_window();
        let ceiling = (failed_tokens * 85 / 100).max(MIN_CEILING);
        let ceiling = u32::try_from(ceiling).unwrap_or(u32::MAX);
        if ceiling >= before {
            return None;
        }
        self.memory_ceiling = Some(ceiling);
        Some(ceiling)
    }
    /// A ceiling actually reported by the loaded server, not a configured/model-metadata guess.
    pub fn loaded_context_window(&self) -> Option<u32> {
        self.context_cap
    }
    /// Window the history budget (compaction and pruning thresholds) is planned against. With the
    /// economy policy on, an absolute cap keeps huge-window models from carrying huge requests.
    pub(in crate::agent) fn budget_window(&self) -> u32 {
        let economy = self.config.efficiency.enabled && !self.hermetic;
        capped_window(
            self.context_window(),
            self.config.efficiency.history_token_cap,
            economy,
        )
    }
    /// Why the selected memory backend could not open, in plain words (`None` when active or off).
    pub fn memory_open_error(&self) -> Option<String> {
        self.memory_runtime
            .as_ref()
            .and_then(|runtime| runtime.open_error().map(str::to_owned))
    }
    /// One-time notice for selected memory-service or semantic-embedding degradation.
    pub fn memory_reachability_notice(&self) -> Option<String> {
        self.memory_runtime
            .as_ref()
            .and_then(|runtime| runtime.take_reachability_notice())
    }

    /// Names published to clients and the model, never owner keys for admission.
    pub fn tool_names(&self) -> Vec<String> {
        self.public_tool_schemas(&self.offered())
            .map(projected_names)
            .unwrap_or_default()
    }
    /// Tool definitions as the provider last received them; see [`Backend::tool_schema_report`].
    pub fn tool_schema_report(&self, tool: Option<&str>) -> Result<String> {
        self.backend
            .as_ref()
            .context("No tool schemas are available: send a message first")?
            .tool_schema_report(tool)
    }
    pub fn available_tool_names(&self) -> Vec<String> {
        let names = self.public_catalog_candidates();
        self.public_tool_schemas(&names)
            .map(projected_names)
            .unwrap_or_default()
    }
    pub(in crate::agent) fn public_tool_schemas(&self, names: &[String]) -> Result<Vec<Value>> {
        let mut schemas = self.schemas(names)?;
        use crate::agent::run::public_tools;
        public_tools::project_with(
            &mut schemas,
            |route| public_tools::route_eligible(self, route),
            Some(&self.ext),
        );
        Ok(schemas)
    }
    /// Authoritative model schemas for this owner's directly offered and deferred tools.
    /// Reading metadata does not register tools or grant execution authority.
    pub fn tool_catalog(&self) -> Result<crate::tools::surface::catalog::Catalog> {
        let names = self.public_catalog_candidates();
        let schemas = self.public_tool_schemas(&names)?;
        let mut catalog =
            crate::tools::surface::catalog::Catalog::from_schemas(&schemas, &self.ext)?;
        catalog.refresh_readiness_at(self.workspace.root(), self.config, &self.ext);
        for name in self.config.tools.keys() {
            catalog.set_origin(name, crate::tools::surface::catalog::Origin::Configured);
        }
        Ok(catalog)
    }
    /// Physical preparation metrics; these are not model tool-call or success counters.
    pub fn speculation_stats(&self) -> crate::tools::exec::speculation::Stats {
        self.workspace.speculation.stats()
    }
    pub fn session_cost(&self) -> Option<f64> {
        let accounted = self
            .usage_scope
            .observed_cost()
            .map(|cost| self.usage_cost_base + cost);
        match (self.session_cost, accounted) {
            (Some(legacy), Some(accounted)) => Some(legacy.max(accounted)),
            (legacy, accounted) => legacy.or(accounted),
        }
    }
    pub fn set_session_cost(&mut self, cost: Option<f64>) {
        self.session_cost = cost;
        self.usage_cost_base =
            (cost.unwrap_or(0.0) - self.usage_scope.observed_cost().unwrap_or(0.0)).max(0.0);
    }
    pub fn metrics(&self) -> &AgentMetrics {
        &self.metrics
    }
    pub fn usage(&self) -> (llm::usage::Groups, llm::usage::Groups) {
        self.usage_scope.snapshot()
    }
    /// The shared usage ledger (cloned handle, same counters). A UI reads live spend from it while
    /// a turn holds the agent; its totals include workers and requests settled after this call.
    pub fn usage_ledger(&self) -> llm::usage::Scope {
        self.usage_scope.clone()
    }
    /// Cached `thinking = "auto"` choice for the most recent turn, if one was found.
    pub fn last_auto_thinking(&self) -> Option<&str> {
        self.last_auto_thinking.as_deref()
    }
    /// Requests this session whose prompt did not extend the previous request, by the first part
    /// that changed (`model_changed`, `system_changed`, `tools_changed`, `history_changed`).
    /// A local, provider-neutral comparison: it says where a provider's prefix cache had to start
    /// over, not how much the provider actually billed as uncached.
    pub fn prefix_resets(&self) -> &std::collections::BTreeMap<&'static str, u64> {
        &self.prefix_resets
    }
    pub fn efficiency_report(&self) -> Value {
        self.session.control_state()["efficiency"].clone()
    }

    /// An isolated benchmark RPC child may compare an adapter without admitting it into a live store.
    pub fn set_benchmark_adapter(&mut self, path: &Path) -> Result<()> {
        ensure!(
            self.store.is_none() && !self.hermetic,
            "benchmark adapters require an isolated RPC session"
        );
        ensure!(
            self.config.endpoint.is_none() && self.config.selection().provider == "mlx",
            "benchmark adapters require the local MLX backend"
        );
        let path = path.canonicalize().context("resolving benchmark adapter")?;
        ensure!(
            path.join("adapter_config.json").is_file()
                && path.join("adapters.safetensors").is_file(),
            "benchmark adapter must contain adapter_config.json and adapters.safetensors"
        );
        self.version.adapter = Some(path);
        Ok(())
    }
    pub fn register_tool(
        &mut self,
        tool: Arc<dyn crate::tools::integrations::ext::Tool>,
    ) -> Result<()> {
        self.validate_tool_registration(tool.as_ref())?;
        self.ext.register(tool);
        self.rebuild_system();
        Ok(())
    }
    pub fn register_tools(
        &mut self,
        tools: Vec<Arc<dyn crate::tools::integrations::ext::Tool>>,
    ) -> Result<()> {
        let mut names = HashSet::new();
        for tool in &tools {
            self.validate_tool_registration(tool.as_ref())?;
            ensure!(
                names.insert(tool.name()),
                "duplicate tool name in extension batch"
            );
        }
        drop(names);
        for tool in tools {
            self.ext.register(tool);
        }
        self.rebuild_system();
        Ok(())
    }
    /// Registers host-provided tools and offers non-deferred ones to the model for this session.
    /// Host tools are extension tools: their schemas enter the catalog identity like any other
    /// extension; tools marked `defer_loading` remain discoverable and loadable via `tools`.
    pub fn register_host_tools(
        &mut self,
        tools: Vec<Arc<dyn crate::tools::integrations::ext::Tool>>,
    ) -> Result<()> {
        let eager: Vec<String> = tools
            .iter()
            .filter(|tool| !tool.defer_loading())
            .map(|tool| tool.name().to_owned())
            .collect();
        self.register_tools(tools)?;
        self.enabled_tools.extend(eager);
        Ok(())
    }
    /// Removes host-declared tools from this session; used when the session is switched or parked.
    pub fn unregister_host_tools(&mut self, names: &[String]) {
        for name in names {
            self.ext.remove(name);
            self.enabled_tools.remove(name);
        }
        self.rebuild_system();
    }
    pub(crate) fn validate_tool_registration(
        &self,
        tool: &dyn crate::tools::integrations::ext::Tool,
    ) -> Result<()> {
        crate::tools::surface::catalog::validate_tool(tool)?;
        let name = tool.name();
        if let Some(reason) = config::tools::selectors::public_name_collision(name) {
            bail!("{reason}");
        }
        ensure!(
            !config::tools::BUILTIN.contains(&name)
                && !config::tools::EXTRA_TOOLS.contains(&name)
                && !matches!(name, "exit_plan" | "message" | "request_directory"),
            "extension cannot replace a core/control tool"
        );
        ensure!(
            !self.ext.contains(name)
                && !self.config.tools.contains_key(name)
                && !self.version.harness.tools.iter().any(|n| n == name),
            "tool name already registered"
        );
        Ok(())
    }
    pub(in crate::agent) fn restore_control(&mut self) -> Result<()> {
        let mut state = self.session.control_state();
        self.workflow_contracts = workers::contracts::Ledger::restore(&state["workflow_jobs"]);
        self.workspace.reset_file_handles();
        if let Some(snapshot) = state.get("file_handles") {
            let snapshot = serde_json::from_value(snapshot.clone())
                .context("decoding session file handles")?;
            self.workspace
                .restore_file_handles(&snapshot)
                .map_err(anyhow::Error::msg)?;
        }
        self.exploration =
            crate::agent::workflow::exploration::Lifecycle::restore(&state, self.session.id());
        if !self.config.checkpoint.enabled && self.exploration.busy() {
            self.exploration.invalidate();
            state["exploration"] = json!({"invalidated":"checkpoint feature disabled; existing input, effects and raw archive preserved"});
            self.session.set_control_state(state.clone())?;
        }
        if let Some(checkpoint) = self.exploration.active.as_ref() {
            if self
                .session
                .completed_exploration_checkpoint(&checkpoint.entry_id)
            {
                self.exploration.active = None;
                self.exploration.completed = true;
            } else if !self.session.contains_branch_leaf(&checkpoint.entry_id) {
                self.exploration.invalidate();
            }
        }
        self.enabled_tools = state["enabled_tools"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(|name| crate::agent::run::tool_exposure::controller_name(name).to_owned())
            .collect();
        self.todo = TodoList::default();
        if let Some(snapshot) = state.get("todo")
            && let Err(error) = self.todo.restore_scoped(snapshot, &state)
            && let Some(backend) = &mut self.backend
        {
            backend.remember_session_error(anyhow::anyhow!("todo list not restored: {error}"));
        }
        // Mode state belongs to the session: a swapped-in session must not inherit the previous session's
        // goal or vibe state. CLI launch overrides belong to the process and are kept.
        let launch = std::mem::take(&mut self.modes.launch);
        self.modes = modes::State::restore(&state);
        self.modes.launch = launch;
        // The workspace's record of shown lines lives in memory; rebuild it from this session's results so
        // a resumed or rebuilt agent can still edit lines the model was shown before.
        let messages = self.session.messages();
        let mut owner: Option<&Value> = None;
        let evidence: Vec<(&str, Value, &str)> = messages
            .iter()
            .filter_map(|message| {
                if message["role"] != "tool" {
                    owner = (message["role"] == "assistant").then_some(message);
                    return None;
                }
                let id = message["tool_call_id"].as_str()?;
                let calls = owner?["tool_calls"].as_array()?;
                let mut matching = calls.iter().filter(|call| call["id"].as_str() == Some(id));
                let call = matching.next()?;
                if matching.next().is_some() {
                    return None;
                }
                let name = call["function"]["name"].as_str()?;
                if !matches!(name, "read" | "write" | "edit" | "find") {
                    return None;
                }
                let arguments = match &call["function"]["arguments"] {
                    Value::String(text) => serde_json::from_str(text).ok()?,
                    value if value.is_object() => value.clone(),
                    _ => return None,
                };
                Some((name, arguments, message["content"].as_str()?))
            })
            .collect();
        crate::tools::edit::hashline::rehydrate(
            &self.workspace,
            evidence
                .iter()
                .map(|(name, arguments, result)| (*name, arguments, *result)),
        );
        Ok(())
    }
    pub(in crate::agent) fn catalog(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .catalog_owners()
            .into_iter()
            .map(|name| crate::agent::run::tool_exposure::controller_name(&name).to_owned())
            .collect();
        names.sort();
        names.dedup();
        names
    }

    /// The operation inventory before controller names are folded. Used only for operation
    /// admission: exposing a legacy member's successor must not expose its unrelated actions.
    pub(in crate::agent) fn catalog_owners(&self) -> Vec<String> {
        if let Some(grant) = &self.grant {
            return grant.tools.clone();
        }
        let mut names: Vec<String> = self
            .version
            .harness
            .tools
            .iter()
            .map(|name| {
                if self.hermetic {
                    name.clone()
                } else {
                    config::tools::selectors::schema_owner(name).to_owned()
                }
            })
            .chain(config::tools::EXTRA_TOOLS.iter().map(|s| s.to_string()))
            .chain(self.ext.names().map(str::to_owned))
            .chain(self.config.tools.keys().cloned())
            .collect();
        if !self.hermetic {
            if self.config.coordination.enabled && self.layout.is_some() {
                names.push("peers".into());
            }
            names.push("request_directory".into());
        }
        if self
            .memory_runtime
            .as_ref()
            .is_some_and(|memory| memory.offers_tool())
        {
            names.push(crate::storage::memory_backend::TOOL_NAME.into());
        }
        names.retain(|n| {
            config::tools::BUILTIN.contains(&n.as_str())
                || matches!(
                    n.as_str(),
                    "todo"
                        | "finish"
                        | "request_directory"
                        | "peers"
                        | "side_request"
                        | "ask"
                        | "tool_search"
                        | "tool_load"
                        | "tts"
                        | "verify"
                        | "revert_edit"
                )
                || (self.layout.is_some()
                    && matches!(
                        n.as_str(),
                        "task" | "skill" | "skill_manage" | "session_search"
                    ))
                || self.ext.contains(n)
                || self.config.tools.contains_key(n)
                || (n == crate::storage::memory_backend::TOOL_NAME
                    && self
                        .memory_runtime
                        .as_ref()
                        .is_some_and(|memory| memory.offers_tool()))
        });
        names.retain(|name| name != "ask" || self.config.ask.enabled);
        if !self.spoken_replies_enabled() {
            names.retain(|name| !crate::voice::tool::is_speech_tool(name));
        }
        // Consolidated members are offered through their successor (`facade::GROUPS`).
        names.retain(|name| !self.ext.is_folded(name));
        // `verify` runs the verification gate's selection; `revert_edit` needs the checkpoint journal.
        names.retain(|name| match name.as_str() {
            "verify" => self.config.verification.enabled,
            "peers" => self.coordination_enabled(),
            "side_request" => !self.hermetic,
            "revert_edit" => self.checkpoints.is_some(),
            _ => true,
        });
        if !self.hermetic && self.layout.is_some() {
            if self.config.solve.enabled {
                names.push("solve".into());
            }
            if self.config.escalation.enabled {
                names.push("escalate".into());
            }
        }
        // `experience` and `edit_preview` stay in the catalog (loadable), not in every request.
        if self.experience.is_some() {
            names.extend(["experience".into(), "edit_preview".into()]);
        }
        names.retain(|name| {
            !crate::agent::window::context_notes::TOOL_NAMES.contains(&name.as_str())
                || self.experimental_context_owner()
        });
        if self.experimental_context_owner() {
            names.extend(
                crate::agent::window::context_notes::TOOL_NAMES
                    .into_iter()
                    .map(str::to_owned),
            );
            names.push("session_search".to_owned());
        }
        names.retain(|name| {
            !crate::agent::workflow::exploration::TOOL_NAMES.contains(&name.as_str())
                || self.exploration_owner()
        });
        if self.exploration_owner() {
            names.extend(
                crate::agent::workflow::exploration::TOOL_NAMES
                    .into_iter()
                    .map(str::to_owned),
            );
        }
        if self.config.compaction.snapcompact.overlay
            || crate::agent::compact::snapcompact::views::available_in(&self.session)
        {
            // Recovery is a requirement of this opt-in mode. Model tool allowlists
            // below still apply; compaction refuses if recovery is withheld.
            names.push("session_search".into());
        }
        use crate::agent::run::public_tools::memory::SEARCH_OWNER;
        // A configured synthetic owner is reserved; extensions cannot supply this operation.
        names.retain(|name| name != SEARCH_OWNER);
        if self.supports_project_memory_search() {
            names.push(SEARCH_OWNER.into());
        }
        if let Some(allowed) = self
            .config
            .active_model_profile()
            .and_then(|p| p.tools.as_ref())
        {
            names.retain(|name| {
                allowed
                    .iter()
                    .any(|selection| config::tools::selectors::schema_owner(selection) == name)
                    || (name == SEARCH_OWNER && allowed.iter().any(|name| name == "memory"))
            });
            if self.exploration_owner()
                && crate::agent::workflow::exploration::TOOL_NAMES
                    .iter()
                    .any(|name| allowed.iter().any(|allowed| allowed == name))
            {
                names.extend(
                    crate::agent::workflow::exploration::TOOL_NAMES
                        .into_iter()
                        .map(str::to_owned),
                );
            }
        }
        if self
            .config
            .active_model_profile()
            .is_some_and(|p| p.capabilities.tools == Some(false))
        {
            names.clear();
        }
        if self.hermetic {
            names.retain(|n| config::tools::BUILTIN.contains(&n.as_str()) || n == "todo");
        }
        names.sort();
        names.dedup();
        names
    }
    pub fn plan_mode(&self) -> bool {
        self.plan_mode
    }
    pub fn set_plan_mode(&mut self, enabled: bool) {
        self.plan_mode = enabled && !self.hermetic;
        self.rebuild_system();
    }
    /// Plan text that must survive a same-session rebuild: the latest proposal for `/plan-review`
    /// and an approved plan not yet delivered to a turn.
    pub fn plan_carry(&self) -> (Option<String>, Option<String>) {
        (self.latest_plan.clone(), self.pending_plan.clone())
    }
    pub fn restore_plan_carry(&mut self, carry: (Option<String>, Option<String>)) {
        self.latest_plan = carry.0;
        self.pending_plan = carry.1;
    }

    /// Turn start: while plan mode is on, uses the launch model override or explicitly assigned coach;
    /// once plan mode ends, restores the model in force before it. Runs between turns, when the
    /// backend is free, so it also covers plan mode ended inside a turn (`exit_plan` approval).
    pub(crate) fn plan_model_resume(&mut self) -> Result<()> {
        if !self.plan_mode {
            if let Some(prior) = self.plan_model_prior.clone() {
                self.install_model_override(prior)?;
                self.plan_model_prior = None;
                self.record_main_model_route(
                    "Plan mode ended; the pre-plan main selection was restored",
                );
            }
            return Ok(());
        }
        let config = self.effective_config();
        let Some(selection) = config
            .plan_model
            .clone()
            .or_else(|| config.role_selection("coach").cloned())
        else {
            return Ok(());
        };
        let mut config = modes::switch::switched_config(self.effective_config(), &selection, None)?;
        if let Some(level) = selection.thinking.as_deref() {
            // Match role thinking semantics: unsupported model metadata keeps its default.
            config = crate::config::thinking::apply_role_thinking(config.clone(), level)
                .unwrap_or(config);
        }
        let reasoning = |config: &Config| {
            config.active_model_profile().map(|profile| {
                (
                    profile.reasoning_effort,
                    profile.thinking,
                    profile.thinking_budget,
                )
            })
        };
        let current = self.effective_config();
        if current.same_model_identity(&config)
            && reasoning(current) == reasoning(&config)
            && current.thinking_auto == config.thinking_auto
        {
            return Ok(());
        }
        let prior = match &self.plan_model_prior {
            Some(prior) => prior.clone(),
            None => self.model_override.clone(),
        };
        let reason = if self.effective_config().plan_model.is_some() {
            "Plan mode selected the explicit plan_model assignment"
        } else {
            "Plan mode selected the assigned coach role because plan_model was absent"
        };
        self.install_model_override(Some(config))?;
        self.record_main_model_route(reason);
        self.plan_model_prior = Some(prior);
        Ok(())
    }

    /// Rebuilds the backend under `config`, or under the configured model when `None`, and records
    /// it as the session override. Mirrors `switch_model`, which is refused while a turn holds the backend.
    pub(in crate::agent) fn install_model_override(
        &mut self,
        config: Option<Config>,
    ) -> Result<()> {
        let effective = config.as_ref().unwrap_or(self.config);
        let backend = make_session_backend(effective, &self.session)?;
        let mut backend = if self.hermetic {
            backend.without_steering()
        } else {
            backend
        };
        backend.bind_session(effective, &mut self.session)?;
        let auth = session_auth_config(effective, &backend, &mut self.session)?;
        let model_changed = !self.auth_config.same_model_identity(&auth);
        if model_changed {
            self.reset_local_route_state();
        }
        self.backend = Some(backend);
        self.auth_config = auth;
        self.cache_warm = None;
        self.model_override = config;
        self.context_cap = None;
        self.memory_ceiling = None;
        self.route.reset();
        if model_changed {
            self.sync_edit_mode();
            self.rebuild_system();
        }
        self.record_main_model_route("Session main model override installed or restored; originating command/mode provenance unavailable (not recorded)");
        Ok(())
    }
    pub fn permission_rules(&self) -> &[crate::agent::safety::approval::PermissionRule] {
        &self.always
    }
    pub fn set_permission_rules(
        &mut self,
        rules: Vec<crate::agent::safety::approval::PermissionRule>,
    ) {
        self.always = rules;
    }
    /// Adds `rule` to the session. With `persist`, the saved project file also gains exactly this
    /// rule; the session's other grants are not written. A failed save changes nothing.
    pub fn add_permission_rule(
        &mut self,
        rule: crate::agent::safety::approval::PermissionRule,
        persist: bool,
    ) -> Result<()> {
        rule.validate()?;
        if persist {
            self.edit_project_permissions(|saved| {
                if !saved.contains(&rule) {
                    saved.push(rule.clone());
                }
            })?;
        }
        self.always.push(rule);
        Ok(())
    }
    /// Persists the rule that the latest approval appended to the session list, for "Always allow
    /// in this project". Approval appends that rule last whenever it asks to persist.
    pub(in crate::agent) fn persist_latest_permission_rule(&self) -> Result<()> {
        let Some(rule) = self.always.last() else {
            return Ok(());
        };
        self.edit_project_permissions(|saved| {
            if !saved.contains(rule) {
                saved.push(rule.clone());
            }
        })
    }
    /// Removes the session rule at `index`. With `persist`, only the matching rule is removed from
    /// the saved project file; other saved rules, including deny rules, stay as they are.
    pub fn remove_permission_rule(&mut self, index: usize, persist: bool) -> Result<()> {
        self.remove_permission_rule_inner(index, persist, false)?;
        Ok(())
    }

    /// Revokes a reviewed saved rule only if it still exists in the project store under its lock.
    /// On a stale review, leave both the project and the live rule unchanged.
    pub fn revoke_reviewed_permission_rule(&mut self, index: usize) -> Result<bool> {
        self.remove_permission_rule_inner(index, true, true)
    }

    fn remove_permission_rule_inner(
        &mut self,
        index: usize,
        persist: bool,
        require_saved: bool,
    ) -> Result<bool> {
        let rule = self
            .always
            .get(index)
            .context("permission rule index out of range")?;
        if persist {
            let path = self.project_permissions_path()?;
            let committed = crate::agent::safety::approval::try_update(&path, |saved| {
                if let Some(position) = saved.iter().position(|saved| saved == rule) {
                    saved.remove(position);
                    true
                } else {
                    !require_saved
                }
            })?;
            if !committed {
                return Ok(false);
            }
        }
        self.always.remove(index);
        Ok(true)
    }

    /// Applies `edit` to the saved project rules under the permissions lock, so concurrent
    /// sessions' edits are not lost. Nothing is written when loading or the edit fails, so a bad
    /// file never widens permissions.
    fn edit_project_permissions(
        &self,
        edit: impl FnOnce(&mut Vec<crate::agent::safety::approval::PermissionRule>),
    ) -> Result<()> {
        let path = self.project_permissions_path()?;
        crate::agent::safety::approval::update(&path, edit)
    }

    fn project_permissions_path(&self) -> Result<std::path::PathBuf> {
        let layout = self
            .layout
            .as_ref()
            .context("persistent permissions unavailable here")?;
        layout.ensure_project_outside_storage()?;
        Ok(layout.state_dir.join("permissions.toml"))
    }
    pub fn approve_user_shell(&mut self, command: &str, ui: &mut dyn Ui) -> bool {
        let call = ToolCall {
            id: String::new(),
            name: "bash".into(),
            arguments: json!({"command":command}),
            malformed_arguments: false,
        };
        self.authorize_call(&call, ui).is_ok()
    }
}

#[cfg(test)]
mod tests;
