//! RPC UI adaptation and event publication: bridges `Agent`'s `Ui` callbacks into wire events,
//! interactive approval/question round-trips, and runtime-tree delta streaming.
use super::*;

/// Canonical `OperationView` for a live running tool call (`state: "running"`, `available_actions: ["cancel"]`).
pub(crate) fn running_operation(label: &str) -> dial_core::runtime::operation::OperationView {
    use dial_core::runtime::operation::{OperationEvent, OperationEventKind, project_view};
    project_view(&[OperationEvent {
        sequence: 1,
        operation_id: 0,
        parent_id: None,
        kind: OperationEventKind::Started {
            label: label.to_owned(),
        },
    }])
}

/// Canonical `OperationView` for an interactive waiting state projected directly from the
/// shared Phase 1 operation contract.
pub(crate) fn waiting_operation(
    label: &str,
    reason: dial_core::runtime::operation::WaitingReason,
    actions: Vec<dial_core::runtime::operation::OperationAction>,
) -> dial_core::runtime::operation::OperationView {
    use dial_core::runtime::operation::{OperationEvent, OperationEventKind, project_view};
    project_view(&[
        OperationEvent {
            sequence: 1,
            operation_id: 0,
            parent_id: None,
            kind: OperationEventKind::Started {
                label: label.to_owned(),
            },
        },
        OperationEvent {
            sequence: 2,
            operation_id: 0,
            parent_id: None,
            kind: OperationEventKind::Waiting { reason, actions },
        },
    ])
}

/// A successful top-level model request: the boundary between model rounds that legacy-event
/// clients need to keep earlier answers when a later request is retried, and that ends a batch of
/// tool calls. Top-level means not inside another runtime node (a worker); in a session every node
/// is anchored to the journal entry it follows, so `parent` alone does not tell.
pub(super) fn ends_model_request(
    node: &crate::runtime::Node,
    in_tree: impl Fn(&str) -> bool,
) -> bool {
    node.kind == "inference"
        && node.parent.as_deref().is_none_or(|parent| !in_tree(parent))
        && node.result.phase == crate::runtime::Phase::Completed
}

#[derive(Clone)]
pub(super) struct PendingQuestion {
    pub(super) request: crate::agent::workflow::questions::QuestionRequest,
    pub(super) draft_review: bool,
    pub(super) presented: bool,
    pub(super) deadline: Option<Instant>,
}

pub(super) struct RpcUi {
    pub(super) unattended: bool,
    pub(super) voice_stream: Option<voice_stream::Stream>,
    /// Actor-owned projection, not transported through RPC or to broker watchers.
    pub(super) live_feed: Option<(Layout, String)>,
    /// Bounded in-memory decisions, bound to the actor's current session. Never an event.
    pub(super) policy_history: Option<(String, crate::policy_history::PolicyHistory)>,
    pub(super) out: Sender,
    pub(super) approvals: mpsc::Receiver<(String, Decision)>,
    pub(super) pending_approval: Arc<Mutex<Option<String>>>,
    pub(super) question_answers:
        mpsc::Receiver<(String, crate::agent::workflow::questions::QuestionOutcome)>,
    pub(super) pending_question: Arc<Mutex<Option<PendingQuestion>>>,
    pub(super) interrupt: Arc<AtomicBool>,
    pub(super) input_disconnected: Arc<AtomicBool>,
    pub(super) steering: Arc<Mutex<Steering>>,
    pub(super) query_cache: Arc<Mutex<QueryProjection>>,
    pub(super) active: Arc<AtomicBool>,
    pub(super) prompt_queued: Arc<AtomicBool>,
    pub(super) next: u64,
    pub(super) node_cursors: std::collections::BTreeMap<String, usize>,
    pub(super) node_revisions: std::collections::BTreeMap<String, u64>,
    /// Last emitted metadata per node. Comparing it across revisions tells a text append from a metadata edit.
    pub(super) node_meta: std::collections::BTreeMap<String, Value>,
    /// Model requests already reported with `inference_done` to a client without tree events.
    pub(super) requests_done: std::collections::BTreeSet<String>,
    /// Set by runtime changes; the idle worker republishes the query projection when this is set.
    pub(super) projection_dirty: bool,
    pub(super) tree: Option<crate::runtime::Tree>,
}

impl RpcUi {
    fn emit_tool_call(&mut self, call_id: &str, name: &str, summary: &str, args: Option<&Value>) {
        if let Some(stream) = &self.voice_stream {
            stream.step(name, summary);
        }
        let mut event = json!({
            "event": "tool_call",
            "call_id": call_id,
            "name": name,
            "summary": summary,
            "operation": running_operation(name),
        });
        // Controller-issued checks have no streamed model argument deltas.
        if call_id.starts_with("focused-check:")
            && let Some(args) = args
        {
            let mut arguments = args.clone();
            if let Some(object) = arguments.as_object_mut() {
                object.remove("_dial_check");
            }
            event["arguments"] = arguments;
        }
        self.out.emit(event);
    }

    pub(super) fn publish_live_feed(&self, publish: impl FnOnce(&Layout, &str) -> Result<()>) {
        if let Some((layout, session)) = &self.live_feed
            && let Err(error) = publish(layout, session)
        {
            eprintln!("Could not write the private live feed: {error:#}");
        }
    }

    fn request_approval(
        &mut self,
        tool: &str,
        summary: &str,
        call_id: Option<&str>,
        cancel: Option<&AtomicBool>,
        preview: Option<&crate::agent::safety::approval::ApprovalPreview>,
    ) -> Decision {
        self.next += 1;
        let approval_id = format!("approval-{}", self.next);
        if let Ok(mut pending) = self.pending_approval.lock() {
            *pending = Some(approval_id.clone());
        } else {
            return Decision::Deny;
        }
        let operation = waiting_operation(
            tool,
            dial_core::runtime::operation::WaitingReason::ApprovalRequired,
            vec![
                dial_core::runtime::operation::OperationAction::ApproveOnce,
                dial_core::runtime::operation::OperationAction::Deny,
                dial_core::runtime::operation::OperationAction::Cancel,
            ],
        );
        let mut event = json!({
            "event": "approval",
            "approval_id": approval_id,
            "tool": tool,
            "summary": summary,
            "operation": operation,
        });
        // The call card's ID lets clients attach the request to that exact call, even among same-name calls.
        if let Some(call_id) = call_id {
            event["call_id"] = json!(call_id);
        }
        if let Some(preview) = preview {
            event["approval_preview"] = json!({
                "session": preview.session,
                "project": preview.project,
                "unavailableReason": preview.unavailable_reason,
                "undo": preview.undo,
            });
        }
        let delivered = self.out.emit(event);
        // ACP without an active session drops the event: no client can answer it, so deny.
        let decision = if !delivered {
            Decision::Deny
        } else {
            loop {
                if self.interrupt.load(Ordering::SeqCst)
                    || self.out.unavailable()
                    || cancel.is_some_and(|flag| flag.load(Ordering::SeqCst))
                {
                    break Decision::Deny;
                }
                match self.approvals.recv_timeout(Duration::from_millis(100)) {
                    Ok((id, d)) if id == approval_id => break d,
                    Ok(_) => {}
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(_) => break Decision::Deny,
                }
            }
        };
        if delivered {
            // The request is no longer pending for any client once decided, so clients can retire it.
            self.out
                .emit(json!({"event":"approval_resolved","approval_id":approval_id}));
        }
        if let Ok(mut pending) = self.pending_approval.lock()
            && pending.as_deref() == Some(&approval_id)
        {
            *pending = None;
        }
        decision
    }
}

/// Everything a client renders about a node except its text. Comparing it across revisions tells a
/// text append apart from a metadata edit without copying the text.
pub(super) fn node_metadata(node: &crate::runtime::Node) -> Value {
    json!({
        "kind": node.kind,
        "label": node.label,
        "parent": node.parent,
        "call_id": node.call_id,
        "presentation": node.presentation,
        "phase": node.result.phase,
        "execution": node.result.execution,
        "data": node.result.data,
        "timeline": node.result.timeline,
    })
}

impl Ui for RpcUi {
    /// Plain RPC clients opt in through `hello`; ACP never collects free input this way.
    fn interactive_input(&self) -> bool {
        !self.unattended
            && self
                .out
                .mapping()
                .is_ok_and(|output| output.acp.is_none() && output.interactive)
    }
    fn runtime(&mut self, tree: &crate::runtime::Tree) {
        if self.tree.as_ref().is_none_or(|old| !old.same(tree)) {
            self.node_cursors.clear();
            self.node_revisions.clear();
            self.node_meta.clear();
            self.requests_done.clear();
            self.tree = Some(tree.clone());
            self.projection_dirty = true;
            if self.out.tree_events() {
                self.out.emit(json!({"event":"state_reset"}));
            }
        }
    }
    fn heartbeat(&mut self) {
        if let Some(tree) = self.tree.clone() {
            for body in tree.bodies("worker") {
                self.result_node(&body);
            }
        }
    }
    fn maintenance_ready(&mut self) -> bool {
        !self.active.load(Ordering::SeqCst)
            && !self.prompt_queued.load(Ordering::SeqCst)
            && !self.out.unavailable()
    }
    fn result_node(&mut self, body: &crate::runtime::Body) {
        // Look the parent up before reading the node: the tree locks itself before its nodes.
        let parent = body.read(|node| node.parent.clone());
        let in_tree = parent
            .as_deref()
            .is_some_and(|parent| self.tree.as_ref().is_some_and(|tree| tree.contains(parent)));
        body.read(|node| {
            if self.node_revisions.insert(node.id.clone(), node.result.revision) == Some(node.result.revision) { return; }
            if node.kind == "inference" && node.result.phase == crate::runtime::Phase::Interrupted
                && let Some(stream) = &mut self.voice_stream
            {
                stream.discard_attempt();
            }
            self.projection_dirty = true;
            let metadata = node_metadata(node);
            let metadata_changed = self.node_meta.insert(node.id.clone(), metadata.clone()).as_ref() != Some(&metadata);
            let len = node.result.text.len();
            let previous = self.node_cursors.insert(node.id.clone(), len);
            // Only growth of a running, non-worker node's text is a delta; anything else sends the node.
            let text_only = !metadata_changed && node.kind != "worker" && node.result.phase.is_running();
            if !self.out.tree_events() {
                if ends_model_request(node, |_| in_tree) && self.requests_done.insert(node.id.clone()) {
                    self.out.emit(json!({"event":"inference_done","id":node.id}));
                }
                return;
            }
            match previous {
                Some(bytes) if text_only && bytes <= len && node.result.text.is_char_boundary(bytes) => {
                    if bytes < len {
                        self.out.emit(json!({"event":"state_delta","id":node.id,"revision":node.result.revision,"append":&node.result.text[bytes..]}));
                    }
                }
                _ => {
                    self.out.emit(json!({"event":"state_node","node":node}));
                }
            }
        });
    }
    fn run_started(&mut self, run_id: &str) {
        self.out
            .emit(json!({"event":"run_started", "run_id":run_id}));
    }
    fn prompt_recorded(&mut self) {
        self.out.emit(json!({"event":"prompt_recorded"}));
    }
    fn completion(&mut self, summary: &Value) {
        if summary["file_changes"].is_object()
            && summary[crate::storage::session::COMPANION_NOTICE_KEY] != true
        {
            let mut event = json!({"event":"turn_files", "file_changes":summary["file_changes"], "changeset":summary["changeset"]});
            if let Some(run_id) = summary["run_id"].as_str()
                && let Some(terminal) = crate::storage::session::RunTerminal::from_summary(summary)
            {
                event["run_id"] = json!(run_id);
                event["run_terminal"] = json!(terminal);
            }
            self.out.emit(event);
        }
    }
    fn text_delta(&mut self, text: &str) {
        // Live speech waits for the settled reply and reads it as one clip.
        self.out.emit(json!({"event":"text","delta":text}));
    }
    fn before_tool_batch(&mut self, lead: &str, opening_speech: Option<&str>) {
        if let Some(stream) = &mut self.voice_stream {
            stream.before_tool_batch(lead, opening_speech, &self.interrupt);
        }
    }
    fn queue_speech(&mut self, text: &str) -> Option<ToolOutput> {
        self.voice_stream
            .as_mut()
            .map(|stream| ToolOutput::ok(stream.progress(text, &self.interrupt).into()))
    }
    fn generated_image(&mut self, reference: &Value) {
        self.out
            .emit(json!({"event":"generated_image","image":reference}));
    }
    fn tool_call(&mut self, name: &str, summary: &str) {
        if let Some(stream) = &self.voice_stream {
            stream.step(name, summary);
        }
        self.out.emit(json!({
            "event": "tool_call",
            "name": name,
            "summary": summary,
            "operation": running_operation(name),
        }));
    }
    fn tool_call_with_id(&mut self, call_id: &str, name: &str, summary: &str) {
        self.emit_tool_call(call_id, name, summary, None);
    }
    fn tool_call_with_args(&mut self, call_id: &str, name: &str, summary: &str, args: &Value) {
        self.emit_tool_call(call_id, name, summary, Some(args));
    }
    fn tool_result(&mut self, name: &str, output: &ToolOutput) {
        self.publish_live_feed(|layout, session| {
            crate::cli::watch::tool_result(layout, session, name, output)
        });
        self.out.emit(tool_result_event(None, name, output));
    }
    fn tool_result_with_id(&mut self, call_id: &str, name: &str, output: &ToolOutput) {
        self.publish_live_feed(|layout, session| {
            crate::cli::watch::tool_result(layout, session, name, output)
        });
        self.out
            .emit(tool_result_event(Some(call_id), name, output));
    }
    fn image(&mut self, reference: &Value) {
        self.publish_live_feed(|layout, session| {
            crate::cli::watch::image(layout, session, reference)
        });
        // The controller decides between an inline preview and the watch pane it already feeds.
        self.out
            .emit(json!({"event":"tool_image","image":reference}));
    }
    /// The terminal's card for this call, as fields a GUI renders without parsing summaries.
    fn tool_presentation(
        &mut self,
        call_id: &str,
        view: &crate::tools::surface::presentation::Presentation,
    ) {
        let mut card = json!({"event":"tool_card","call_id":call_id});
        if let (Some(card), Ok(Value::Object(fields))) =
            (card.as_object_mut(), serde_json::to_value(view))
        {
            card.extend(fields);
        }
        self.out.emit(card);
    }
    fn notice(&mut self, message: &str) {
        self.out.emit(json!({"event":"notice","message":message}));
    }
    fn omni_activity(&mut self, summary: &str) {
        self.out.emit(json!({
            "event":"notice", "kind":"omni", "lane":"divider",
            "message":format!("Omni · {summary}")
        }));
    }
    fn received_message(&mut self, notice: &str, from: &str, text: &str) {
        self.out.emit(json!({
            "event":"notice", "message":notice, "received_message":{"from":from, "text":text}
        }));
    }
    /// Same `notice` event clients already read, plus the typed kind and lane for richer clients.
    fn event(&mut self, event: &crate::agent::ui::ui_event::UiEvent) {
        self.out.emit(typed_notice(event));
    }
    fn compacting(&mut self, active: bool) {
        self.out.emit(
            dial_protocol::events::RpcEvent::ModelProgress {
                progress: Some(None),
                compacting: Some(active),
                background_compacting: None,
            }
            .to_value(),
        );
    }
    fn background_compacting(&mut self, active: bool) {
        self.out.emit(
            dial_protocol::events::RpcEvent::ModelProgress {
                progress: None,
                compacting: None,
                background_compacting: Some(active),
            }
            .to_value(),
        );
    }
    fn model_progress(&mut self, progress: &crate::llm::ModelProgress) {
        self.out.emit(
            dial_protocol::events::RpcEvent::ModelProgress {
                progress: Some(Some(json!(progress))),
                compacting: None,
                background_compacting: None,
            }
            .to_value(),
        );
    }
    fn request_phase(&mut self, phase: crate::agent::RequestPhase) {
        use crate::agent::RequestPhase;
        if phase == RequestPhase::Backoff
            && let Some(stream) = &mut self.voice_stream
        {
            stream.discard_attempt();
        }
        if matches!(
            phase,
            RequestPhase::Waiting
                | RequestPhase::Backoff
                | RequestPhase::Retrying
                | RequestPhase::Cancelling
        ) {
            self.out.emit(
                dial_protocol::events::RpcEvent::ModelProgress {
                    progress: Some(None),
                    compacting: None,
                    background_compacting: None,
                }
                .to_value(),
            );
        }
    }
    fn context_usage(&mut self, tokens: u64, estimated: bool) {
        self.out
            .emit(dial_protocol::events::RpcEvent::ContextUsage { tokens, estimated }.to_value());
    }
    fn usage(&mut self, prompt: Option<u64>, output: Option<u64>, seconds: f64) {
        self.usage_with_timing(prompt, output, seconds, Default::default());
    }
    fn usage_with_timing(
        &mut self,
        prompt: Option<u64>,
        output: Option<u64>,
        seconds: f64,
        timing: crate::llm::InferenceTiming,
    ) {
        self.out.emit(
            dial_protocol::events::RpcEvent::Usage {
                prompt_tokens: prompt,
                output_tokens: output,
                seconds,
                first_output_ms: timing.first_output_ms,
                load_secs: timing.load_secs,
                prefill_tokens_per_second: timing.prefill_tokens_per_second,
                decode_tokens_per_second: timing.decode_tokens_per_second,
                request_tokens_per_second: crate::llm::request_tokens_per_second(output, seconds),
            }
            .to_value(),
        );
    }
    fn efficiency(&mut self, report: &Value) {
        self.out.emit(
            dial_protocol::events::RpcEvent::Efficiency {
                report: report.clone(),
            }
            .to_value(),
        );
    }
    fn result_review(&mut self, record: &Value) {
        self.out.emit(
            dial_protocol::events::RpcEvent::ResultReview {
                review: record.clone(),
            }
            .to_value(),
        );
    }
    fn session_review(&mut self, session_id: &str, report: &Value) {
        self.out.emit(
            dial_protocol::events::RpcEvent::SessionReview {
                session_id: session_id.to_owned(),
                report: report.clone(),
            }
            .to_value(),
        );
    }
    fn check_passed_with_delivery(&mut self, open_count: &dyn Fn() -> usize) {
        self.out.emit(
            dial_protocol::events::RpcEvent::CheckPassed {
                open_declared_deliverables: open_count(),
            }
            .to_value(),
        );
    }
    fn tool_timing(&mut self, call_id: &str, name: &str, seconds: f64) {
        self.out
            .emit(json!({"event":"tool_timing","call_id":call_id,"name":name,"seconds":seconds}));
    }
    fn tool_output(&mut self, name: &str, text: &str) {
        self.out
            .emit(json!({"event":"tool_output","name":name,"delta":text}));
    }
    fn tool_output_with_id(&mut self, call_id: &str, name: &str, text: &str) {
        self.out.emit(tool_output_event(call_id, name, text));
    }
    fn tool_progress_with_id(&mut self, call_id: &str, name: &str, text: &str) {
        self.out.emit(tool_progress_event(call_id, name, text));
    }
    fn background_notice(&mut self, message: &str) {
        self.out
            .emit(json!({"event":"background","message":message}));
    }
    fn background_output(&mut self, name: &str, text: &str, replace: bool) {
        self.out
            .emit(json!({"event":"background","name":name,"message":text,"replace":replace}));
    }
    fn reasoning_delta(&mut self, text: &str) {
        self.out.emit(json!({"event":"reasoning","delta":text}));
    }
    fn tool_arguments_delta(&mut self, index: u64, id: &str, name: &str, delta: &str) {
        self.out.emit(
            json!({"event":"tool_arguments","index":index,"id":id,"name":name,"delta":delta}),
        );
    }
    fn edit_preview(&mut self, index: u64, id: &str, text: &str) {
        self.out
            .emit(json!({"event":"edit_preview","index":index,"id":id,"text":text}));
    }
    fn cached_usage(&mut self, read: Option<u64>, write: Option<u64>) {
        self.out
            .emit(json!({"event":"cached_usage","read_tokens":read,"write_tokens":write}));
    }
    fn extension_panel(&mut self, title: &str, markdown: &str) {
        self.out
            .emit(json!({"event":"panel","title":title,"markdown":markdown}));
    }
    fn todo(&mut self, todo: &TodoList) {
        let tasks = todo.snapshot();
        self.query_cache
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .todo = tasks.clone();
        self.out.emit(json!({"event":"todo","tasks":tasks}));
    }
    fn take_steering(&mut self) -> Vec<String> {
        self.steering
            .lock()
            .map(|mut q| q.take())
            .unwrap_or_default()
    }
    fn take_boundary_steering(&mut self) -> Vec<String> {
        self.steering
            .lock()
            .map(|mut q| std::mem::take(&mut q.spoken))
            .unwrap_or_default()
    }
    fn pending_input(&mut self) -> bool {
        self.steering.lock().is_ok_and(|q| !q.pending.is_empty())
    }
    fn take_background_request(&mut self) -> bool {
        self.steering
            .lock()
            .is_ok_and(|mut q| std::mem::take(&mut q.background))
    }
    fn policy_explanation(
        &mut self,
        call_id: &str,
        tool: &str,
        explanation: &crate::agent::safety::approval::PolicyExplanation,
    ) {
        if let Some((_, history)) = &mut self.policy_history {
            history.record(tool, explanation);
        }
        self.out.emit(json!({"event":"policy_explanation", "call_id":call_id, "tool":tool, "explanation":explanation, "message":explanation.to_string()}));
    }
    fn approve(&mut self, tool: &str, summary: &str) -> Decision {
        self.request_approval(tool, summary, None, None, None)
    }
    fn approve_with_cancel(&mut self, tool: &str, summary: &str, cancel: &AtomicBool) -> Decision {
        self.request_approval(tool, summary, None, Some(cancel), None)
    }
    fn approve_call(
        &mut self,
        call_id: &str,
        tool: &str,
        summary: &str,
        cancel: Option<&AtomicBool>,
    ) -> Decision {
        let call_id = (!call_id.is_empty()).then_some(call_id);
        self.request_approval(tool, summary, call_id, cancel, None)
    }
    fn approve_call_with_preview(
        &mut self,
        call_id: &str,
        tool: &str,
        summary: &str,
        preview: &crate::agent::safety::approval::ApprovalPreview,
        cancel: Option<&AtomicBool>,
    ) -> Decision {
        let summary = preview.format_summary(summary);
        self.request_approval(
            tool,
            &summary,
            (!call_id.is_empty()).then_some(call_id),
            cancel,
            Some(preview),
        )
    }
    fn ask_questions(
        &mut self,
        request: &crate::agent::workflow::questions::QuestionRequest,
        cancel: &AtomicBool,
    ) -> crate::agent::workflow::questions::QuestionOutcome {
        if self.unattended {
            self.out
                .emit(json!({"event":"question","request":request,"input":"unsupported"}));
            return crate::agent::workflow::questions::QuestionOutcome::Unsupported(
                "print mode has no human input channel; state the assumption and continue, or ask in an interactive session".into(),
            );
        }
        self.request_question(request, cancel, false)
    }

    fn approval_reason(&mut self) -> Option<String> {
        self.unattended.then(|| "Non-interactive approval was denied; the operator must pre-approve the tool with --allow.".into())
    }

    fn review_turn_draft(&mut self, drafted: &str, cancel: &AtomicBool) -> bool {
        use crate::agent::workflow::questions::{QuestionOutcome, QuestionRequest};

        let Ok(output) = self.out.mapping() else {
            return false;
        };
        if !output.interactive {
            // Preserve unattended and ACP behavior; a legacy interactive client declines.
            return !cancel.load(Ordering::Acquire);
        }
        if !output.draft_review {
            return false;
        }
        let Some(session) = output.envelope.session_id.as_deref() else {
            return false;
        };
        let Ok(request) = QuestionRequest::draft_review(session, drafted) else {
            return false;
        };
        drop(output);
        matches!(
            self.request_question(&request, cancel, true),
            QuestionOutcome::Answered(_)
        )
    }
}

impl RpcUi {
    fn request_question(
        &mut self,
        request: &crate::agent::workflow::questions::QuestionRequest,
        cancel: &AtomicBool,
        draft_review: bool,
    ) -> crate::agent::workflow::questions::QuestionOutcome {
        use crate::agent::workflow::questions::{self, QuestionOutcome};
        {
            let Ok(output) = self.out.mapping() else {
                return QuestionOutcome::Disconnected;
            };
            if output.acp.is_some() {
                return QuestionOutcome::Unsupported("ACP custom question input was not negotiated; permission choices are not user answers. Ask is unsupported on this ACP connection.".into());
            }
        }
        if self.input_disconnected.load(Ordering::SeqCst) || self.out.unavailable() {
            return QuestionOutcome::Disconnected;
        }
        if cancel.load(Ordering::SeqCst) || self.interrupt.load(Ordering::SeqCst) {
            return QuestionOutcome::Cancelled;
        }
        if let Ok(mut pending) = self.pending_question.lock() {
            if pending.is_some() {
                return QuestionOutcome::Unsupported(
                    "another owner question is already pending".into(),
                );
            }
            *pending = Some(PendingQuestion {
                request: request.clone(),
                draft_review,
                presented: false,
                deadline: None,
            });
        } else {
            return QuestionOutcome::Disconnected;
        }
        let operation = waiting_operation(
            "question",
            dial_core::runtime::operation::WaitingReason::UserInputRequired,
            vec![
                dial_core::runtime::operation::OperationAction::Reply,
                dial_core::runtime::operation::OperationAction::Cancel,
            ],
        );
        let mut event = json!({"event":"question","request":request,"presentation_ack_required":true,
            "operation":operation,
            "capabilities":{"protocol":1,"multiple":true,"custom_input":true,"notes":true,"chat":true,"skip":true,"images":"explicit_user_paths","preview":"text"}});
        if draft_review {
            event["request"]["purpose"] = json!("draft_review");
            event["capabilities"] = json!({"protocol":1,"multiple":false,"custom_input":false,"notes":false,"chat":false,"skip":false,"images":false,"preview":"text"});
        }
        self.out.emit(event);
        let remote_question = (!draft_review && request.questions.len() == 1)
            .then(|| &request.questions[0])
            .filter(|q| !q.multi && !q.options.is_empty())
            .and_then(|q| {
                let labels: Vec<&str> = q.options.iter().map(|opt| opt.label.as_str()).collect();
                let title = q.header.as_deref().unwrap_or("Question");
                crate::collab::room::offer_question(title, &q.question, &labels)
            });
        let outcome = loop {
            if self.input_disconnected.load(Ordering::SeqCst) || self.out.unavailable() {
                break QuestionOutcome::Disconnected;
            }
            if cancel.load(Ordering::SeqCst) || self.interrupt.load(Ordering::SeqCst) {
                break QuestionOutcome::Cancelled;
            }
            let expired = match self.pending_question.lock() {
                Ok(mut pending) => {
                    let expired = pending.as_ref().is_some_and(|value| {
                        value.request.question_id == request.question_id
                            && value
                                .deadline
                                .is_some_and(|deadline| Instant::now() >= deadline)
                    });
                    if expired {
                        *pending = None;
                    }
                    expired
                }
                Err(_) => break QuestionOutcome::Disconnected,
            };
            if expired {
                break questions::expire(request, questions::empty_answers(request));
            }
            match self
                .question_answers
                .recv_timeout(Duration::from_millis(50))
            {
                Ok((id, outcome)) if id == request.question_id => break outcome,
                Ok(_) => {}
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if let Some(remote_id) = remote_question {
                        let (answer, notices) =
                            crate::collab::room::take_question_answer(remote_id);
                        for notice in notices {
                            self.out.emit(json!({"event":"notice","message":notice}));
                        }
                        if let Some((index, guest)) = answer
                            && let Some(q) = request.questions.first()
                            && let Some(option) = q.options.get(index)
                        {
                            self.out.emit(json!({
                                "event": "notice",
                                "message": format!("{guest} answered “{}”: {}", q.header.as_deref().unwrap_or("Question"), option.label),
                            }));
                            break QuestionOutcome::Answered(vec![questions::QuestionAnswer {
                                id: q.id.clone(),
                                selected_options: vec![option.label.clone()],
                                note: Some(format!("Answered by collab guest {guest}")),
                                ..Default::default()
                            }]);
                        }
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break QuestionOutcome::Disconnected,
            }
        };
        if let Some(remote_id) = remote_question {
            crate::collab::room::close_question(remote_id);
        }
        if let Ok(mut pending) = self.pending_question.lock()
            && pending
                .as_ref()
                .is_some_and(|value| value.request.question_id == request.question_id)
        {
            *pending = None;
        }
        let closed = json!({"event":"question_closed","question_id":request.question_id,"generation":request.generation,"session_id":request.session_id,
            "outcome":match &outcome { QuestionOutcome::Answered(_) => "answered", QuestionOutcome::Chat => "chat", QuestionOutcome::Skipped => "skipped", QuestionOutcome::Cancelled => "cancelled", QuestionOutcome::Disconnected => "disconnected", QuestionOutcome::Unsupported(_) => "unsupported" }});
        self.out.emit(closed);
        outcome
    }
}

/// Typed `notice` event. `text` stays the authoritative plain notice; `kind`, `lane`, `tokens`
/// and `detail` (structured facts, only when the engine has them) are additive.
pub(crate) fn typed_notice(event: &crate::agent::ui::ui_event::UiEvent) -> Value {
    let mut value = json!({"event":"notice","message":event.text,"kind":event.kind,"lane":event.kind.lane(),"tokens":event.tokens});
    if let Some(detail) = &event.detail {
        value["detail"] = json!(detail);
    }
    if let Some(wait) = &event.background_wait {
        value["background_wait"] = json!(wait);
    }
    value
}

/// Call-correlated `tool_output`: `call_id` names the model call whose row the delta belongs to.
/// `name` stays for clients that predate ids.
pub(crate) fn tool_output_event(call_id: &str, name: &str, text: &str) -> Value {
    json!({"event":"tool_output","call_id":call_id,"name":name,"delta":text})
}

/// `text_bytes` describes the unclipped source so clients with a smaller presentation budget
/// can trim the supplied head and tail without counting the RPC omission notice as source bytes.
pub(crate) fn tool_result_event(call_id: Option<&str>, name: &str, output: &ToolOutput) -> Value {
    let status = crate::tools::ToolStatus::from_output(output);
    let cancelled = matches!(status, crate::tools::ToolStatus::Aborted);
    let operation_events = crate::tools::exec::execution::lifecycle_events(name, cancelled, output);
    let operation = dial_core::runtime::operation::project_view(&operation_events);
    let mut event = json!({"event":"tool_result","name":name,
        "text":crate::agent::safety::guard::clip_middle(&output.text,TOOL_RESULT_EVENT_BYTES),
        "text_bytes":output.text.len(),"is_error":output.is_error,"data":output.data,
        "status":status,"effects":output.execution.effects,
        "changed_paths":output.execution.changed_paths,
        "operation":operation});
    if let Some(process) = &output.execution.process {
        event["process"] = json!(process);
    }
    if !output.execution.observed_paths.is_empty() {
        event["observed_paths"] = json!(output.execution.observed_paths);
    }
    if output.text.len() > TOOL_RESULT_EVENT_BYTES {
        let mut end = crate::agent::safety::guard::middle_clip_prefix_len(
            &output.text,
            TOOL_RESULT_EVENT_BYTES,
        );
        let rest = &output.text[end..];
        let prefix_before_line_end = rest.starts_with('\n') || rest.starts_with("\r\n");
        // Normalize CRLF even when the wire boundary fell between CR and LF.
        if rest.starts_with('\n') && output.text[..end].ends_with('\r') {
            end -= 1;
        }
        event["text_clip"] = json!({"prefix_bytes":end,"prefix_before_line_end":prefix_before_line_end,
            "total_lines":output.text.lines().count()});
    }
    if let Some(call_id) = call_id {
        event["call_id"] = json!(call_id);
    }
    event
}

/// Latest live status snapshot of one running call; each event replaces the previous one.
pub(crate) fn tool_progress_event(call_id: &str, name: &str, text: &str) -> Value {
    json!({"event":"tool_progress","call_id":call_id,"name":name,"text":text})
}
