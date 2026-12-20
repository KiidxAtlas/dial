//! Role-routed auxiliary requests: semantic find, edit repair and role chats.

use crate::agent::*;

impl Agent<'_> {
    /// Unlike judged rules, optional advice must never inherit small or main.
    pub(in crate::agent) fn decision_advice(
        &self,
        question: &crate::judgment::Question<'_>,
    ) -> Option<String> {
        self.bounded_advice(question.context, |config, cancel| {
            crate::judgment::advice(config, question, &self.usage_scope, cancel)
        })
    }

    /// [`Self::decision_advice`] where the decision model may first read `probes` and the
    /// precedent of recorded outcomes for this question.
    pub(in crate::agent) fn decision_advice_probed(
        &self,
        question: &crate::judgment::Question<'_>,
        probes: &[crate::judgment::probe::Probe<'_>],
    ) -> Option<String> {
        self.bounded_advice(question.context, |config, cancel| {
            crate::judgment::advice_probed(config, question, probes, &self.usage_scope, cancel)
        })
    }

    /// Record whether the step after an advised `choice` went well, for later precedent. Only
    /// advice from an assigned decision role is recorded; failures to store are traced, not raised.
    pub(in crate::agent) fn record_decision_outcome(
        &self,
        question: &crate::judgment::Question<'_>,
        choice: &str,
        helped: bool,
    ) {
        if self.hermetic || self.auth_config.role_selection("decision").is_none() {
            return;
        }
        let stored =
            crate::judgment::record_outcome(&self.auth_config.user_dir, question, choice, helped);
        let _ = self.record(
            self.cur_step,
            "decision_outcome",
            json!({"choice": choice, "helped": helped, "stored": stored.is_ok()}),
        );
    }

    pub(in crate::agent) fn bounded_advice(
        &self,
        context: &str,
        ask: impl FnOnce(&Config, Arc<AtomicBool>) -> Result<crate::judgment::Judgment>,
    ) -> Option<String> {
        if !self.config.decision_advice
            || self.hermetic
            || self.interrupt.load(Ordering::SeqCst)
            || self.auth_config.role_selection("decision").is_none()
            || !crate::judgment::eligible_context(context)
        {
            return None;
        }
        let mut config = self.auth_config.clone();
        config.worker_timeout_secs = config.worker_timeout_secs.clamp(1, 2);
        let started = Instant::now();
        let result = with_request_deadline(
            self.interrupt.clone(),
            Duration::from_secs(config.worker_timeout_secs),
            |cancel| ask(&config, cancel),
        )
        .ok();
        let _ = self.record(
            self.cur_step,
            "decision_advice",
            json!({
                "elapsed_ms": started.elapsed().as_millis(),
                "choice": result.as_ref().map(|r| &r.choice),
                "cached": result.as_ref().map(|r| r.cached),
                "cost_usd": result.as_ref().and_then(|r| r.cost_usd),
                "facts": result.as_ref().map(|r| &r.facts),
            }),
        );
        result.map(|r| r.choice)
    }
}

/// One auxiliary role request: the role, its usage purpose, the prepared chat, and its budget.
#[derive(Clone, Copy)]
pub(in crate::agent) struct RoleChatCall<'a> {
    role: &'a str,
    purpose: llm::usage::Purpose,
    request: &'a Chat,
    timeout_secs: u64,
    wait_for_slot: bool,
}

/// Source-specific candidates share model routing, budgeting and index-only response validation.
pub(in crate::agent) enum RetrievalRequest {
    Source(Box<crate::tools::code::navigation::SemanticRequest>),
    Evidence(crate::tools::knowledge::retrieval::SemanticRequest),
}

impl RetrievalRequest {
    pub(in crate::agent) fn has_candidates(&self) -> bool {
        match self {
            Self::Source(request) => request.has_candidates(),
            Self::Evidence(request) => request.has_candidates(),
        }
    }

    pub(in crate::agent) fn render_response(&self, response: &str) -> Result<String, String> {
        match self {
            Self::Source(request) => request.render_response(response),
            Self::Evidence(request) => request.render_response(response),
        }
    }

    pub(in crate::agent) fn supplementary(&self, args: &Value) -> Result<Option<Value>, String> {
        match self {
            Self::Source(_) => crate::tools::code::navigation::lsp_args(args),
            Self::Evidence(_) => Ok(None),
        }
    }

    pub(in crate::agent) fn chat(&self, max_tokens: u32) -> Chat {
        match self {
            Self::Source(request) => semantic_chat(request, max_tokens),
            Self::Evidence(request) => index_chat(&request.system, &request.prompt, max_tokens),
        }
    }
}

pub(in crate::agent) fn retrieval_request(
    workspace: &Workspace,
    name: &str,
    args: &Value,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<Option<RetrievalRequest>, String> {
    match name {
        "find" => crate::tools::code::navigation::semantic_request(workspace, args)
            .map(|request| request.map(|request| RetrievalRequest::Source(Box::new(request)))),
        "evidence" => {
            // Only the merged `search` action ranks citations; it runs under the retired
            // `evidence_search` arguments, which its owner parses.
            let Some(("evidence_search", legacy)) =
                crate::tools::knowledge::evidence::legacy_call(args)
            else {
                return Ok(None);
            };
            crate::tools::knowledge::retrieval::semantic_request_with_cancel(
                workspace, &legacy, cancel,
            )
            .map(|request| request.map(RetrievalRequest::Evidence))
        }
        _ => Ok(None),
    }
}

impl<'a> Agent<'a> {
    pub(in crate::agent) fn run_semantic_find(
        &mut self,
        main: &mut Backend,
        args: &Value,
        request: RetrievalRequest,
        ui: &mut dyn Ui,
    ) -> ToolOutput {
        let result = (|| -> Result<ToolOutput> {
            let supplementary = request.supplementary(args).map_err(anyhow::Error::msg)?;
            let response = if request.has_candidates() {
                let chat = request.chat(self.version.harness.max_tokens);
                self.role_chat(main, "small", llm::usage::Purpose::Retrieval, &chat, ui)
                    .context("semantic retrieval ranking failed")?
            } else {
                "{\"indices\":[]}".to_owned()
            };
            let mut output = ToolOutput {
                execution: Default::default(),
                data: None,
                text: request
                    .render_response(&response)
                    .map_err(anyhow::Error::msg)?,
                is_error: false,
            };
            if !request.has_candidates() {
                output.text.insert_str(
                    0,
                    "[No source candidates; semantic model was not invoked.]\n",
                );
            }
            if let Some(arguments) = supplementary {
                let metadata = self.run_background_tool("lsp", &arguments, ui, None).context(
                    "semantic find supplemental metadata requires the configured lsp integration",
                )?;
                append_find_supplement(&self.workspace, &mut output, metadata)?;
            }
            Ok(output)
        })();
        result.unwrap_or_else(|e| ToolOutput {
            execution: Default::default(),
            data: None,
            text: format!("{e:#}"),
            is_error: true,
        })
    }

    pub(in crate::agent) fn role_selection(
        &self,
        role: &str,
    ) -> Option<&llm::model_config::ModelSelection> {
        let config = &self.auth_config;
        config.model_roles.get(role).filter(|selection| {
            !(selection.base_url.is_none()
                && config.endpoint.is_none()
                && selection.model == config.model
                && selection.provider == "mlx"
                && config.provider.as_deref().is_none_or(|p| p == "mlx"))
                // `assistance.local.side_models = "reuse_main"`: stay on the loaded main model.
                && !self.local_side_reuses_main(role)
        })
    }

    pub(in crate::agent) fn completed_edit_preview_error(
        &self,
        reply: &llm::Reply,
    ) -> Option<String> {
        if !self.config.edit.streaming_abort || reply.finish_reason == "length" {
            return None;
        }
        let policy = if self.plan_mode {
            Approval::Readonly
        } else {
            self.approval()
        };
        for call in &reply.tool_calls {
            if call.name != "edit" || call.malformed_arguments {
                continue;
            }
            let Ok(targets) = tools::editing_targets(self.edit_mode(), &call.arguments) else {
                continue;
            };
            let Ok(paths) = targets
                .iter()
                .map(|path| self.workspace.resolve(path))
                .collect::<std::result::Result<Vec<_>, _>>()
            else {
                continue;
            };
            if !crate::agent::safety::approval::edit_preview_allowed(
                policy,
                &self.always,
                self.workspace.root(),
                call,
                &paths,
            ) {
                continue;
            }
            let preview = tools::preview_edit(&self.workspace, &call.arguments);
            if tools::preview_edit_should_abort(&preview) {
                return Some(preview.text);
            }
        }
        None
    }
    pub(in crate::agent) fn authorized_edit_preview(&self, call: &ToolCall) -> Option<ToolOutput> {
        if !self.config.edit.streaming_abort || call.name != "edit" || call.malformed_arguments {
            return None;
        }
        let targets = tools::editing_targets(self.edit_mode(), &call.arguments).ok()?;
        let paths = targets
            .iter()
            .map(|path| self.workspace.resolve(path))
            .collect::<std::result::Result<Vec<_>, _>>()
            .ok()?;
        // The edit has already been approved. Keep explicit edit/read denials;
        // never prompt for or grant a source-read permission during preview.
        if !crate::agent::safety::approval::edit_preview_allowed(
            Approval::Auto,
            &self.always,
            self.workspace.root(),
            call,
            &paths,
        ) {
            return None;
        }
        let preview = tools::preview_edit_streaming(&self.workspace, &call.arguments);
        tools::preview_edit_should_abort(&preview).then_some(preview)
    }
    pub(in crate::agent) fn repair_edit(
        &mut self,
        main: &mut Backend,
        request: &tools::EditRepairRequest,
        ui: &mut dyn Ui,
    ) -> Result<String> {
        ensure!(
            !self.interrupt.load(Ordering::SeqCst),
            "edit repair cancelled"
        );
        let role_config = self.auth_config.for_role("coach");
        let selection = role_config.selection();
        let (window, output_budget) = if self.role_selection("coach").is_some() {
            if !self.role_backends.contains_key("coach") {
                self.role_backends
                    .insert("coach".into(), make_backend(&role_config)?);
            }
            let helper = self
                .role_backends
                .get("coach")
                .expect("inserted coach backend");
            (
                role_config.context_window.min(
                    helper
                        .model_profile()
                        .and_then(|profile| profile.context_window)
                        .unwrap_or(u32::MAX),
                ),
                helper.output_budget(self.version.harness.max_tokens),
            )
        } else {
            (
                self.context_window(),
                main.output_budget(self.version.harness.max_tokens),
            )
        };
        let mut repair = crate::agent::run::edit_runtime::repair_request(request, 1)
            .map_err(anyhow::Error::msg)?;
        let estimate = crate::agent::compact::compaction::request_tokens_with_policy(
            &repair.chat,
            &role_config.compaction,
            crate::config::compaction::CompactionIdentity {
                provider: &selection.provider,
                model: &selection.model,
                agent: Some("coach"),
            },
        );
        ensure!(
            estimate < u64::from(window),
            "edit repair span exceeds the coach model window; no repair was requested"
        );
        repair.chat.max_tokens = output_budget
            .min(crate::agent::run::edit_runtime::MAX_REPAIR_TOKENS)
            .min(u32::try_from(u64::from(window) - estimate).unwrap_or(u32::MAX))
            .max(1);
        let text = self.role_chat(main, "coach", llm::usage::Purpose::Repair, &repair.chat, ui)?;
        ensure!(
            !self.interrupt.load(Ordering::SeqCst),
            "edit repair cancelled"
        );
        repair.complete(&text).map_err(anyhow::Error::msg)
    }
    /// Stats/OTLP row for an auxiliary model call (role, maintenance, summary, memory), emitted
    /// exactly as the main turn path does so the same session is not undercounted.
    pub(in crate::agent) fn record_aux_request(
        &self,
        backend: &Backend,
        reply: &Result<llm::Reply>,
        started: Instant,
    ) {
        match reply {
            Ok(reply) => crate::telemetry::request(
                self.config,
                self.hermetic,
                self.session.id(),
                backend.model_label(),
                reply,
                backend.reply_cost(reply),
                started.elapsed(),
            ),
            Err(error) => crate::telemetry::request_failed(
                self.config,
                self.hermetic,
                self.session.id(),
                backend.model_label(),
                started.elapsed(),
                error,
            ),
        }
    }
    pub(in crate::agent) fn role_chat(
        &mut self,
        main: &mut Backend,
        role: &str,
        purpose: llm::usage::Purpose,
        request: &Chat,
        ui: &mut dyn Ui,
    ) -> Result<String> {
        self.role_chat_with_timeout(
            main,
            role,
            purpose,
            request,
            ui,
            self.config.worker_timeout_secs,
        )
    }

    pub(in crate::agent) fn role_chat_with_timeout(
        &mut self,
        main: &mut Backend,
        role: &str,
        purpose: llm::usage::Purpose,
        request: &Chat,
        ui: &mut dyn Ui,
        timeout_secs: u64,
    ) -> Result<String> {
        self.role_chat_with_control(
            main,
            RoleChatCall {
                role,
                purpose,
                request,
                timeout_secs,
                wait_for_slot: true,
            },
            ui,
            self.interrupt.clone(),
        )
    }

    /// A best-effort control-plane request has one wall-clock budget, including provider retries.
    /// Its cancellation is request-local: timing out must not interrupt the user's active turn.
    pub(in crate::agent) fn bounded_role_chat(
        &mut self,
        main: &mut Backend,
        role: &str,
        purpose: llm::usage::Purpose,
        request: &Chat,
        ui: &mut dyn Ui,
        timeout_secs: u64,
    ) -> Result<String> {
        with_request_deadline(
            self.interrupt.clone(),
            Duration::from_secs(timeout_secs),
            |cancel| {
                self.role_chat_with_control(
                    main,
                    RoleChatCall {
                        role,
                        purpose,
                        request,
                        timeout_secs,
                        wait_for_slot: false,
                    },
                    ui,
                    cancel,
                )
            },
        )
    }

    /// Execute a bounded role request under an independently cancellable inference owner.
    pub(in crate::agent) fn bounded_role_chat_with_cancel(
        &mut self,
        main: &mut Backend,
        role: &str,
        purpose: llm::usage::Purpose,
        request: &Chat,
        ui: &mut dyn Ui,
        control: (u64, Arc<AtomicBool>),
    ) -> Result<String> {
        let (timeout_secs, parent) = control;
        with_request_deadline(parent, Duration::from_secs(timeout_secs), |cancel| {
            self.role_chat_with_control(
                main,
                RoleChatCall {
                    role,
                    purpose,
                    request,
                    timeout_secs,
                    wait_for_slot: true,
                },
                ui,
                cancel,
            )
        })
    }

    fn role_chat_with_control(
        &mut self,
        main: &mut Backend,
        call: RoleChatCall<'_>,
        ui: &mut dyn Ui,
        cancel: Arc<AtomicBool>,
    ) -> Result<String> {
        let role = call.role;
        let purpose = call.purpose;
        ensure!(
            !self.interrupt.load(Ordering::SeqCst),
            "{role} request cancelled"
        );
        main.require_session_identity()?;
        let namespace = match &self.active_side_namespace {
            Some(namespace) => namespace.clone(),
            None => crate::agent::compact::compaction_runtime::side_request_namespace(
                self.session.id(),
            )?,
        };
        let previous_cache = main.swap_cache_namespace(&namespace, &self.auth_config)?;
        let previous_scope =
            main.set_usage_scope(Some(self.usage_scope.worker().for_purpose(purpose)));
        let previous_profile = main.swap_request_profile(None);
        let result = self.role_chat_scoped(
            main,
            call,
            ui,
            &namespace,
            previous_profile.as_ref(),
            cancel,
        );
        main.restore_cache_namespace(previous_cache);
        main.set_usage_scope(previous_scope);
        let _ = main.swap_request_profile(previous_profile);
        result
    }

    /// Backend reuse does not mean request-control reuse: resolve a role's thinking against the
    /// loaded main model, not the different model deliberately skipped by reuse_main.
    fn prepare_reused_role_request(
        &mut self,
        main: &mut Backend,
        role: &str,
        max_tokens: u32,
        main_profile: Option<&llm::profiles::ModelProfile>,
    ) -> Result<()> {
        let thinking = self
            .auth_config
            .model_roles
            .get(role)
            .and_then(|s| s.thinking.as_deref());
        let mut role_config = self.auth_config.clone();
        if let Some(level) = thinking {
            if let Some(profile) = main_profile {
                role_config = crate::config::thinking::install_thinking_profile(
                    role_config,
                    profile.clone(),
                )?;
            }
            role_config = crate::config::thinking::apply_role_thinking(role_config.clone(), level)
                .unwrap_or(role_config);
        }
        let selected = if thinking.is_some() {
            role_config.active_model_profile()
        } else {
            main_profile
        };
        if let Some(profile) = main.bounded_request_profile(selected, max_tokens) {
            main.next_request_profile(crate::llm::profiles::request_tiers_for(
                Some(profile),
                &role_config.selection(),
                role_config.effective_service_tier(),
                role_config.extended_context,
            )?);
        }
        self.prepare_local_side_request(main);
        Ok(())
    }
    pub(in crate::agent) fn role_chat_scoped(
        &mut self,
        main: &mut Backend,
        call: RoleChatCall<'_>,
        ui: &mut dyn Ui,
        namespace: &str,
        main_profile: Option<&llm::profiles::ModelProfile>,
        cancel: Arc<AtomicBool>,
    ) -> Result<String> {
        let RoleChatCall {
            role,
            purpose,
            request,
            timeout_secs,
            wait_for_slot,
        } = call;
        let selection = self.role_selection(role).cloned();
        // Reused-main roles must reserve the loaded main route, not the configured side model
        // that local reuse deliberately skipped. Admission belongs here so callers cannot take
        // a second permit around this same request (a deadlock on single-slot local servers).
        let route = if selection.is_some() {
            self.auth_config.for_role(role)
        } else {
            self.auth_config.clone()
        };
        let provider_slot = if wait_for_slot {
            let mut queued_at = None;
            // The wait beats the UI so the stop key is read while this request is queued.
            let acquired = crate::agent::model::provider_slots::acquire_for_ui(
                &route,
                ui,
                || -> Result<()> {
                    if cancel.load(Ordering::SeqCst) {
                        return Err(llm::Interrupted.into());
                    }
                    Ok(())
                },
                || queued_at = Some(Instant::now()),
            );
            if let Some(queued_at) = queued_at {
                self.efficiency_metrics
                    .backend_operation("role_provider_slot_wait", queued_at.elapsed());
            }
            acquired?
        } else {
            ensure!(!cancel.load(Ordering::SeqCst), "{role} request cancelled");
            crate::agent::model::provider_slots::try_acquire(&route)
                .context("routing provider is busy")?
        };
        let Some(selection) = selection else {
            self.prepare_reused_role_request(main, role, request.max_tokens, main_profile)?;
            let rewritten = self.provider_request_with(request, ui)?;
            let request = rewritten.as_ref().unwrap_or(request);
            let started = Instant::now();
            let result = if self.hermetic {
                crate::learn::compute::background_call_controlled(
                    self.config,
                    main,
                    Some(&cancel),
                    |main, cancel| {
                        main.chat_with_control(
                            self.version.adapter.as_deref(),
                            request,
                            timeout_secs,
                            None,
                            &mut |_| {},
                            cancel,
                        )
                    },
                )
            } else {
                let adapter = self.version.adapter.clone();
                let timeout = timeout_secs;
                let interrupt = cancel.clone();
                chat_with_ui(
                    main,
                    adapter.as_deref(),
                    request,
                    ChatOptions {
                        timeout,
                        render_text: false,
                        context_tokens: None,
                        recovery: Some(&self.config.request_recovery),
                    },
                    interrupt,
                    ui,
                    &mut |ui| self.pump_subagents(ui),
                )
            };
            drop(provider_slot);
            self.record_aux_request(main, &result, started);
            let reply = result?;
            if let Some(cost) = main.reply_cost(&reply) {
                self.session_cost = Some(self.session_cost.unwrap_or(0.0) + cost);
            }
            return accept_auxiliary_reply(main, role, reply);
        };
        self.observe_local_side_request(role);
        let role_config = self.auth_config.for_role(role);
        let mut backend = match self.role_backends.remove(role) {
            Some(backend) => backend,
            None => make_backend(&role_config)?,
        };
        let previous_cache = match backend.swap_cache_namespace(namespace, &role_config) {
            Ok(previous) => previous,
            Err(error) => {
                self.role_backends.insert(role.to_owned(), backend);
                return Err(error);
            }
        };
        backend.set_usage_scope(Some(self.usage_scope.worker().for_purpose(purpose)));
        let previous_profile = backend.swap_request_profile(None);
        if (request.max_tokens > 0 || previous_profile.is_some())
            && let Some(profile) =
                backend.bounded_request_profile(previous_profile.as_ref(), request.max_tokens)
        {
            backend.next_request_profile(crate::llm::profiles::request_tiers_for(
                Some(profile),
                &role_config.selection(),
                role_config.effective_service_tier(),
                role_config.extended_context,
            )?);
        }
        main.release();
        ui.role(role, &selection.display_label());
        let rewritten = self.provider_request_with(request, ui)?;
        let request = rewritten.as_ref().unwrap_or(request);
        let started = Instant::now();
        let result = if self.hermetic {
            crate::learn::compute::background_call_controlled(
                self.config,
                &mut backend,
                Some(&cancel),
                |backend, cancel| {
                    backend.chat_with_control(
                        None,
                        request,
                        timeout_secs,
                        None,
                        &mut |_| {},
                        cancel,
                    )
                },
            )
        } else {
            let timeout = timeout_secs;
            let interrupt = cancel.clone();
            chat_with_ui(
                &mut backend,
                None,
                request,
                ChatOptions {
                    timeout,
                    render_text: false,
                    context_tokens: None,
                    recovery: Some(&self.config.request_recovery),
                },
                interrupt,
                ui,
                &mut |ui| self.pump_subagents(ui),
            )
        };
        drop(provider_slot);
        self.record_aux_request(&backend, &result, started);
        if let Ok(reply) = &result
            && let Some(cost) = backend.reply_cost(reply)
        {
            self.session_cost = Some(self.session_cost.unwrap_or(0.0) + cost);
        }
        let result = result.and_then(|reply| accept_auxiliary_reply(&backend, role, reply));
        backend.release();
        backend.restore_cache_namespace(previous_cache);
        let _ = backend.swap_request_profile(previous_profile);
        self.role_backends.insert(role.to_owned(), backend);
        ui.role("main", &self.auth_config.selection().display_label());
        result
    }
}

/// Keep the watcher scoped to the request and wake it immediately on completion. Provider transports
/// already honor cancellation; this additionally bounds retries/backoff without abandoning a worker.
pub(in crate::agent) fn with_request_deadline<T>(
    parent: Arc<AtomicBool>,
    budget: Duration,
    call: impl FnOnce(Arc<AtomicBool>) -> Result<T>,
) -> Result<T> {
    let cancel = Arc::new(AtomicBool::new(parent.load(Ordering::SeqCst)));
    thread::scope(|scope| {
        let (done, finished) = std::sync::mpsc::channel();
        let deadline = Instant::now() + budget;
        let request_cancel = cancel.clone();
        scope.spawn(move || {
            loop {
                if parent.load(Ordering::SeqCst) || Instant::now() >= deadline {
                    request_cancel.store(true, Ordering::SeqCst);
                    break;
                }
                match finished.recv_timeout(Duration::from_millis(20)) {
                    Ok(()) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                }
            }
        });
        let result = call(cancel.clone());
        let _ = done.send(());
        ensure!(
            !cancel.load(Ordering::SeqCst),
            "auxiliary request cancelled or deadline exceeded"
        );
        result
    })
}

/// Auxiliary replies must be complete, tool-free text. A received reply that is rejected remains
/// physical usage, so it is recorded as a discarded attempt under the purpose that requested it.
pub(in crate::agent) fn accept_auxiliary_reply(
    backend: &Backend,
    role: &str,
    reply: llm::Reply,
) -> Result<String> {
    if let Some(reason) = reply.refusal_message() {
        backend.record_discarded_response()?;
        anyhow::bail!("{role}: {reason}");
    }
    if reply.finish_reason == "length" || !reply.tool_calls.is_empty() || reply.dropped_tool_call()
    {
        backend.record_discarded_response()?;
        anyhow::bail!(
            "{role} response was truncated or contained tool calls; no auxiliary result was accepted"
        );
    }
    Ok(reply.text)
}

pub(in crate::agent) fn semantic_chat(
    request: &crate::tools::code::navigation::SemanticRequest,
    max_tokens: u32,
) -> Chat {
    index_chat(&request.system, &request.prompt, max_tokens)
}

fn index_chat(system: &str, prompt: &str, max_tokens: u32) -> Chat {
    Chat {
        messages: vec![
            json!({"role":"system","content":system}),
            json!({"role":"user","content":prompt}),
        ],
        tools: vec![],
        temperature: 0.0,
        // The complete response is at most 80 two-digit candidate indices, not source text.
        // Keep lower configured limits; zero means the model default rather than a hard cap.
        max_tokens: if max_tokens == 0 {
            512
        } else {
            max_tokens.min(512)
        },
        seed: None,
    }
}

pub(in crate::agent) fn append_find_supplement(
    workspace: &Workspace,
    output: &mut ToolOutput,
    metadata: ToolOutput,
) -> Result<()> {
    output
        .text
        .push_str("\n[Supplementary real language-server metadata; outside model ranking]\n");
    output
        .text
        .push_str(&crate::agent::safety::guard::clip_middle(
            &metadata.text,
            4096,
        ));
    if metadata.text.len() > 4096 {
        let store = workspace
            .artifacts()
            .context("retaining supplementary metadata requires artifact storage")?;
        output.text.push_str(&format!(
            "\n[Complete language-server metadata: {}]\n",
            store.retain(&metadata.text)?
        ));
    }
    output.is_error |= metadata.is_error;
    Ok(())
}

#[cfg(test)]
mod tests;
