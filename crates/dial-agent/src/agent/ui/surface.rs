//! The UI surface contract the agent reports through.

use crate::agent::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Allow,
    /// Allow matching calls for the rest of this session.
    AllowAlways,
    /// Allow matching calls in this project from now on; the rule is saved with the project state.
    AllowProject,
    Deny,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RequestPhase {
    #[default]
    Waiting,
    Loading,
    Processing,
    Generating,
    Backoff,
    Retrying,
    Cancelling,
}
impl RequestPhase {
    pub fn label(self) -> &'static str {
        match self {
            Self::Waiting => "waiting for first response",
            Self::Loading => "loading model",
            Self::Processing => "processing prompt",
            Self::Generating => "generating",
            Self::Backoff => "provider retry backoff",
            Self::Retrying => "retrying request",
            Self::Cancelling => "cancelling request",
        }
    }
}

/// The authority a delegated agent answers to. A worker holds no approval policy of its own:
/// every permission decision goes back to the agent that started it.
pub struct Owner<'a>(pub(in crate::agent) &'a mut dyn crate::agent::workers::subagents::Approver);

pub trait Ui {
    /// Persistence failures stop inference before any completed calls can be admitted.
    fn execution_error(&self) -> Option<String> {
        None
    }
    /// Whether this surface draws workers from shared runtime bodies instead of text notices.
    fn renders_workers(&self) -> bool {
        false
    }
    fn runtime_tree(&self) -> Option<crate::runtime::Tree> {
        None
    }
    fn runtime(&mut self, _tree: &crate::runtime::Tree) {}
    /// Shared result body, delivered before its legacy display callback.
    fn result_node(&mut self, _body: &crate::runtime::Body) {}
    fn text_delta(&mut self, _text: &str) {}
    /// A durable model batch is about to run. The first valid speech call can acknowledge it.
    fn before_tool_batch(&mut self, _lead: &str, _opening_speech: Option<&str>) {}
    /// `None` means this turn is not attached to live voice; use ordinary read-aloud.
    fn queue_speech(&mut self, _text: &str) -> Option<ToolOutput> {
        None
    }
    /// Call-correlated callbacks let surfaces update an in-flight row after streamed arguments or
    /// results arrive. Legacy implementations retain a useful default projection.
    fn tool_call_with_id(&mut self, _call_id: &str, name: &str, summary: &str) {
        self.tool_call(name, summary);
    }
    fn tool_call_with_args(&mut self, call_id: &str, name: &str, summary: &str, _args: &Value) {
        self.tool_call_with_id(call_id, name, summary);
    }
    fn tool_presentation(
        &mut self,
        _call_id: &str,
        _view: &crate::tools::surface::presentation::Presentation,
    ) {
    }
    fn tool_result_with_id(&mut self, _call_id: &str, name: &str, output: &ToolOutput) {
        self.tool_result(name, output);
    }
    fn tool_call(&mut self, _name: &str, _summary: &str) {}
    fn tool_result(&mut self, _name: &str, _output: &ToolOutput) {}
    fn notice(&mut self, _message: &str) {}
    /// Incoming coordination mail. Plain surfaces retain the brief delivery notice.
    fn received_message(&mut self, notice: &str, _from: &str, _text: &str) {
        self.notice(notice);
    }
    /// A typed controller event. Plain surfaces show its sentence as a notice; rich surfaces
    /// place it in a lane (context line, divider, alert) by its kind.
    fn event(&mut self, event: &crate::agent::ui::ui_event::UiEvent) {
        self.notice(&event.text);
    }
    /// Checkpointed paths for this turn. Rich surfaces already show their review footer.
    fn changed_files(&mut self, paths: &[String]) {
        if paths.is_empty() {
            return;
        }
        let mut notice = format!("Changed files this turn: {}", paths.len());
        for path in paths.iter().take(20) {
            notice.push_str("\n  ");
            notice.push_str(path);
        }
        if paths.len() > 20 {
            notice.push_str(&format!("\n  ... and {} more", paths.len() - 20));
        }
        self.notice(&notice);
    }
    /// Internal bookkeeping (policy selection, index refresh), hidden on ordinary surfaces.
    /// A diagnostics surface may opt in; actionable warnings must use `notice`.
    fn diagnostic(&mut self, _message: &str) {}
    /// Display an already-authorized image reference; plain/structured surfaces may omit previews.
    fn image(&mut self, _reference: &Value) {}
    /// Display an image Dial generated for the user. Unlike screenshots, it always stays in the
    /// chat, even when another view (such as a watch pane) also receives it.
    fn generated_image(&mut self, reference: &Value) {
        self.image(reference);
    }
    /// Effective request controls, for live status views; never a correctness claim.
    fn request_policy(&mut self, _control: &Value) {}
    /// Display only a decision summary, never the input or raw service response.
    fn omni_activity(&mut self, summary: &str) {
        self.notice(&format!("Omni · {summary}"));
    }
    /// Context occupancy for display; estimates do not affect billing or compaction.
    fn context_usage(&mut self, _tokens: u64, _estimated: bool) {}
    fn usage(&mut self, _prompt: Option<u64>, _output: Option<u64>, _seconds: f64) {}
    fn usage_with_timing(
        &mut self,
        prompt: Option<u64>,
        output: Option<u64>,
        seconds: f64,
        _timing: llm::InferenceTiming,
    ) {
        self.usage(prompt, output, seconds);
    }
    fn efficiency(&mut self, _report: &Value) {}
    /// One finished result review: its request, reply and usage. It runs outside the conversation,
    /// so this is the only record of what it read and answered. Advice, never a verified finding.
    fn result_review(&mut self, _record: &Value) {}
    fn session_review(&mut self, _session_id: &str, _report: &Value) {}
    /// A check just executed and received a passing verification verdict (not cached evidence).
    fn check_passed(&mut self) {}
    /// Count model-declared deliverables still open at the instant of the verdict. Most UIs
    /// need only the verdict and need not materialize a working-state snapshot.
    fn check_passed_with_delivery(&mut self, _open_count: &dyn Fn() -> usize) {
        self.check_passed();
    }
    fn model_progress(&mut self, _progress: &llm::ModelProgress) {}
    fn tool_output(&mut self, _name: &str, _text: &str) {}
    /// Latest progress snapshot for a running tool; replaces the previous one in place.
    fn tool_progress(&mut self, _name: &str, _text: &str) {}
    /// Call-correlated output: surfaces that track calls by id route it to that call's row.
    /// Legacy surfaces keep the name-based projection.
    fn tool_output_with_id(&mut self, _call_id: &str, name: &str, text: &str) {
        self.tool_output(name, text);
    }
    /// Call-correlated progress snapshot; replaces the previous snapshot for the same call.
    fn tool_progress_with_id(&mut self, _call_id: &str, name: &str, text: &str) {
        self.tool_progress(name, text);
    }
    /// Whether this surface announces a discarded attempt's boundary itself. Only the reducer
    /// (`StateUi`) does; raw surfaces rely on the request loop's fallback.
    fn owns_attempt_boundary(&self) -> bool {
        false
    }
    fn background_notice(&mut self, _message: &str) {}
    fn reasoning_delta(&mut self, _text: &str) {}
    /// Observational progress only: incomplete arguments are never dispatched as tool calls.
    fn tool_arguments_delta(&mut self, _index: u64, _id: &str, _name: &str, _delta: &str) {}
    /// Replace a provisional, non-executable diff; empty text retires it.
    fn edit_preview(&mut self, _index: u64, _id: &str, _text: &str) {}
    fn cached_usage(&mut self, _read: Option<u64>, _write: Option<u64>) {}
    fn extension_panel(&mut self, title: &str, markdown: &str) {
        self.notice(&format!("{title}\n{markdown}"));
    }
    /// Review a generated instruction before it reaches the main model. Non-interactive
    /// clients retain automatic delivery; interactive adapters must explicitly collect consent.
    fn review_turn_draft(&mut self, _drafted: &str, cancel: &AtomicBool) -> bool {
        !self.interactive_input() && !cancel.load(Ordering::Acquire)
    }
    fn role(&mut self, _role: &str, _model: &str) {}
    /// Observes a winning policy branch. This callback cannot grant permission.
    fn policy_explanation(
        &mut self,
        _call_id: &str,
        _tool: &str,
        _explanation: &crate::agent::safety::approval::PolicyExplanation,
    ) {
    }
    fn approve(&mut self, _tool: &str, _summary: &str) -> Decision {
        Decision::Deny
    }
    fn approve_with_cancel(&mut self, tool: &str, summary: &str, cancel: &AtomicBool) -> Decision {
        if cancel.load(Ordering::SeqCst) {
            Decision::Deny
        } else {
            self.approve(tool, summary)
        }
    }
    /// Approval for one tool call. The default ignores call identity; surfaces that correlate
    /// approvals with call cards override it.
    fn approve_call(
        &mut self,
        _call_id: &str,
        tool: &str,
        summary: &str,
        cancel: Option<&AtomicBool>,
    ) -> Decision {
        match cancel {
            Some(flag) => self.approve_with_cancel(tool, summary, flag),
            None => self.approve(tool, summary),
        }
    }
    /// Ask with policy-derived scope and lifetime descriptions. The default retains
    /// legacy client behavior; only the policy owner can create a reusable rule.
    fn approve_call_with_preview(
        &mut self,
        call_id: &str,
        tool: &str,
        summary: &str,
        preview: &crate::agent::safety::approval::ApprovalPreview,
        cancel: Option<&AtomicBool>,
    ) -> Decision {
        self.approve_call(call_id, tool, &preview.format_summary(summary), cancel)
    }
    /// Approve only these exact calls, once. No response can create a reusable grant.
    /// Adapters may return per-call choices; missing choices deny. The default presents
    /// one all-or-nothing prompt on the real approval surface.
    fn approve_batch(&mut self, calls: &[ToolCall], cancel: &AtomicBool) -> Vec<bool> {
        if calls.is_empty() || cancel.load(Ordering::Acquire) {
            return vec![false; calls.len()];
        }
        let mut summary = format!(
            "{} changes are ready. Approving applies once to each exact change listed; nothing is saved, and changes can partly succeed.\n",
            calls.len()
        );
        for call in calls {
            summary.push_str(&format!(
                "\n{}",
                crate::agent::safety::approval::batch_call_line(call)
            ));
        }
        let allowed = self.approve_call("finite-batch", "batch", &summary, Some(cancel))
            == Decision::Allow
            && !cancel.load(Ordering::Acquire);
        vec![allowed; calls.len()]
    }
    /// Wait for an answer while the current agent turn remains active.
    fn ask_user(&mut self, _title: &str, _question: &str, _options: &[String]) -> Option<String> {
        None
    }
    /// Job identity is separate from the pending foreground tool; replace denotes a PTY snapshot.
    fn background_output(&mut self, name: &str, text: &str, _replace: bool) {
        self.background_notice(&format!("{name}: {text}"));
    }
    /// Typed actual human input; cancellation is not a selected recommendation.
    fn ask_questions(
        &mut self,
        _request: &crate::agent::workflow::questions::QuestionRequest,
        _cancel: &AtomicBool,
    ) -> crate::agent::workflow::questions::QuestionOutcome {
        crate::agent::workflow::questions::QuestionOutcome::Unsupported(
            "Ask tool requires a connected human input surface".into(),
        )
    }
    /// Distinguish an interactive cancellation from a UI that cannot collect input.
    fn interactive_input(&self) -> bool {
        false
    }
    /// The owner that decides permissions when this surface belongs to a worker.
    fn owner(&mut self) -> Option<Owner<'_>> {
        None
    }
    fn approval_reason(&mut self) -> Option<String> {
        None
    }
    /// Called while an inference/tool worker is pending so interactive surfaces can repaint and pump input.
    fn heartbeat(&mut self) {}
    /// Foreground history maintenance, independent of its internal model requests.
    fn compacting(&mut self, _active: bool) {}
    /// A speculative summary is running alongside the current turn.
    fn background_compacting(&mut self, _active: bool) {}
    /// Elapsed time without visible model output while its request is still pending.
    fn model_wait(&mut self, _silence: Duration) {}
    /// Start a model request, distinct from returning to waiting after startup.
    fn request_started(&mut self) {
        self.request_phase(RequestPhase::Waiting);
    }
    fn request_phase(&mut self, _phase: RequestPhase) {}
    /// The request delivered nonempty text, reasoning or tool content, even if not rendered.
    /// Usage and model phase reports alone are not content.
    fn request_content(&mut self) {}
    /// Bind the current model request's retry-wait control; `None` unbinds a finished request.
    fn provider_retry_control(&mut self, _control: Option<crate::llm::provider::RetryControl>) {}
    /// Ends an inference attempt, including errors and cancellations, before tool execution.
    fn request_finished(&mut self, _succeeded: bool) {}
    /// Observed inference-phase wall time for this surface's current turn.
    fn request_latency(&self) -> Value {
        Value::Null
    }
    /// The owning journal confirmed an admission before any prompt hook or tool work.
    fn run_started(&mut self, _run_id: &str) {}
    /// The user's prompt is in the session journal, so a client no longer has to keep a copy.
    /// Not called for a prompt that a hook, draft review or interrupt rejected first.
    fn prompt_recorded(&mut self) {}
    fn completion(&mut self, _summary: &Value) {}
    /// Mark only a failed inference attempt as discarded; completed work is untouched.
    fn inference_discarded(&mut self, reason: &str) {
        self.notice(reason);
    }
    /// [`Self::inference_discarded`] with the typed facts behind it.
    fn inference_discarded_event(&mut self, event: &crate::agent::ui::ui_event::UiEvent) {
        self.event(event);
    }
    /// Messages the user typed while the turn ran. Polled between steps; the agent appends them as user
    /// messages before the next model request so the model can change course without waiting for the turn to end.
    fn take_steering(&mut self) -> Vec<String> {
        Vec::new()
    }
    /// Input for the next model request that must not interrupt running work (such as speech
    /// heard while the turn runs). Read only at request boundaries; running tools, waits and
    /// in-flight generations are left alone.
    fn take_boundary_steering(&mut self) -> Vec<String> {
        Vec::new()
    }
    /// Whether the user has typed input the agent has not taken yet (routable busy messages,
    /// explicit steering or independent-worker requests). Must not consume anything. Pure waits
    /// end early when this is true, so the input is handled at the next step boundary instead of
    /// after the wait. Input deferred until after the turn does not count.
    fn pending_input(&mut self) -> bool {
        false
    }
    /// Whether the user asked to move the running command to the background, returned once. Running
    /// work steps aside as it does for steering, but no message is added and nothing is cancelled.
    fn take_background_request(&mut self) -> bool {
        false
    }
    /// Busy input whose intent is undecided. Unlike explicit steering, this must not cancel work
    /// until the agent has decided whether to steer or start an independent worker.
    fn take_pending_messages(&mut self) -> Vec<String> {
        Vec::new()
    }
    /// Restore unhandled busy input after cancellation, ahead of later queued messages.
    fn restore_pending_messages(&mut self, _messages: Vec<String>) {}
    /// Messages the user explicitly sent as separate work ("Independent worker"). The controller
    /// starts a worker for each; they never steer the running task.
    fn take_independent_messages(&mut self) -> Vec<String> {
        Vec::new()
    }
    /// Independent messages that could not start a worker. Surfaces keep them for after the turn.
    fn defer_pending_messages(&mut self, _messages: Vec<String>) {}
    /// A steering message was journaled as the current instruction. This confirms controller
    /// state, not provider receipt, generation cancellation, or model compliance.
    fn steering_applied(&mut self, _text: &str) {}
    /// An undecided message was accepted for routing; surfaces can show it exactly once.
    fn pending_message_accepted(&mut self, _text: &str) {}
    /// Maintenance must yield to queued foreground work without consuming that work.
    fn maintenance_ready(&mut self) -> bool {
        true
    }
    /// Wall time of this exact call; concurrent calls with the same tool name remain distinct.
    fn tool_timing(&mut self, _call_id: &str, _name: &str, _seconds: f64) {}
    /// The task list changed. Interactive surfaces keep it visible; structured outputs emit it as an event.
    fn todo(&mut self, _todo: &TodoList) {}
    /// A call answered without running: refused, skipped or repeated. Most surfaces show it like
    /// any other call; one that reports started work must not count it.
    fn tool_not_run(&mut self, call: &ToolCall, summary: &str, output: &ToolOutput) {
        self.tool_call_with_args(&call.id, &call.name, summary, &call.arguments);
        self.tool_result_with_id(&call.id, &call.name, output);
    }
}

pub struct NullUi;
impl Ui for NullUi {}
