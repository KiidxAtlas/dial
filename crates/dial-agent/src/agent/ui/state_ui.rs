//! One reducer in front of every surface. Callbacks are projections of the same mutable results.
use crate::agent::{Decision, Ui, workflow::todo::TodoList};
use crate::{
    llm::ModelProgress,
    runtime::tool_output::ToolOutput,
    runtime::{Body, Milestone, Phase, Tree},
};
use serde_json::{Value, json};
use std::{
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

struct PendingTool {
    name: String,
    call_id: Option<String>,
    body: Body,
    args: Value,
}

pub(in crate::agent) struct StateUi<'a> {
    inner: &'a mut dyn Ui,
    tree: Tree,
    parent: Option<String>,
    prose: Option<Body>,
    reasoning: Option<Body>,
    // Every prose and reasoning body the current request started, open or already closed by a
    // later delta. A discarded attempt interrupts all of them, not only the open one.
    attempt_bodies: Vec<Body>,
    attempt_arguments: bool,
    // Foreground surfaces announce a discarded attempt; worker surfaces stay quiet so their
    // retries never mark rows of the parent conversation as abandoned.
    inference: Option<Body>,
    // Keep the request identity through discard/cancellation until its worker actually finishes.
    timing_body: Option<Body>,
    request_clock: Option<super::request_timing::RequestClock>,
    first_content_observed: bool,
    request_timing: super::request_timing::Timing,
    turn_marks: super::request_timing::TurnMarks,
    tools: Vec<PendingTool>,
    registry: crate::tools::integrations::ext::Registry,
}
impl<'a> StateUi<'a> {
    /// Runtime observations reach every observer only after their journal write succeeded.
    fn publish(&mut self, event: impl FnOnce(&mut dyn Ui)) {
        if self.tree.check_persistence().is_ok() {
            event(self.inner);
        }
    }
    fn settle_inference(&mut self, phase: Phase) {
        if let Some(body) = self.inference.take() {
            let state = body.snapshot();
            let phase = if state.result.phase == Phase::Interrupted {
                Phase::Interrupted
            } else {
                phase
            };
            body.settle(state.result.text, state.result.data, phase);
            self.publish(|ui| ui.result_node(&body));
        }
    }
    #[cfg(test)]
    pub fn new(inner: &'a mut dyn Ui, tree: Tree, parent: Option<String>) -> Self {
        Self::with_registry(
            inner,
            tree,
            parent,
            crate::tools::integrations::ext::Registry::new(),
        )
    }
    pub fn with_registry(
        inner: &'a mut dyn Ui,
        tree: Tree,
        parent: Option<String>,
        registry: crate::tools::integrations::ext::Registry,
    ) -> Self {
        inner.runtime(&tree);
        Self {
            inner,
            tree,
            parent,
            inference: None,
            timing_body: None,
            request_clock: None,
            first_content_observed: false,
            request_timing: Default::default(),
            turn_marks: super::request_timing::TurnMarks::new(Instant::now()),
            prose: None,
            reasoning: None,
            attempt_bodies: Vec::new(),
            attempt_arguments: false,
            tools: Vec::new(),
            registry,
        }
    }
    fn close_prose(&mut self) {
        for body in [self.prose.take(), self.reasoning.take()]
            .into_iter()
            .flatten()
        {
            let node = body.snapshot();
            body.settle(node.result.text, node.result.data, Phase::Completed);
            self.publish(|ui| ui.result_node(&body));
        }
    }
    fn note_delta(&mut self) {
        let now = Instant::now();
        self.turn_marks.output(now);
        if let Some(clock) = &mut self.request_clock {
            clock.delta(now);
        }
    }
    fn start_tool(&mut self, name: &str, call_id: Option<&str>) {
        self.settle_inference(Phase::Completed);
        self.close_prose();
        let body = self.tree.start_timed("tool", name, self.parent.clone());
        if let Some(id) = call_id {
            body.correlate(id);
        }
        self.publish(|ui| ui.result_node(&body));
        self.tools.push(PendingTool {
            name: name.into(),
            call_id: call_id.map(str::to_owned),
            body,
            args: Value::Null,
        });
    }
    /// Routes streamed output or a progress snapshot to the row of its call. Calls without an id
    /// (legacy and internal dispatch) fall back to the newest running row of that tool name.
    fn route_tool_text(&mut self, call_id: Option<&str>, name: &str, text: &str, progress: bool) {
        let tool = match call_id.filter(|id| !id.is_empty()) {
            Some(id) => self
                .tools
                .iter()
                .rev()
                .find(|tool| tool.call_id.as_deref() == Some(id)),
            None => self.tools.iter().rev().find(|tool| tool.name == name),
        };
        if let Some(tool) = tool {
            if progress {
                tool.body.tool_progress(text);
            } else {
                tool.body.append(text);
            }
            let body = tool.body.clone();
            self.publish(|ui| ui.result_node(&body));
        }
    }
    fn settle_tool(&mut self, name: &str, call_id: Option<&str>, output: &ToolOutput) {
        let position = match call_id {
            Some(id) => self
                .tools
                .iter()
                .rposition(|tool| tool.call_id.as_deref() == Some(id)),
            None => self.tools.iter().rposition(|tool| tool.name == name),
        };
        let (body, args) = position
            .map(|i| {
                let tool = self.tools.remove(i);
                (tool.body, tool.args)
            })
            .unwrap_or_else(|| {
                let body = self.tree.start("tool", name, self.parent.clone());
                if let Some(id) = call_id {
                    body.correlate(id);
                }
                (body, Value::Null)
            });
        let mut view = if args.is_null() {
            crate::tools::surface::presentation::render_result(name, &args, output)
        } else {
            self.registry.render_result(name, &args, output)
        };
        if args.is_null()
            && let Some(call_view) = body.read(|node| node.presentation.clone())
        {
            view.target = call_view.target;
        }
        body.present(view.clone());
        let mut execution = output.execution.clone();
        execution.status = Some(crate::tools::ToolStatus::from_output(output));
        body.settle_timed(
            output.text.clone(),
            output.data.clone(),
            self.registry.outcome(name, &args, output),
            Some(execution),
        );
        self.publish(|ui| {
            if let Some(id) = call_id {
                ui.tool_presentation(id, &view);
            }
            ui.result_node(&body);
        });
    }
    fn discard_inference(&mut self) {
        self.discard_partial_output();
        self.settle_inference(Phase::Interrupted);
    }
    /// A discarded attempt's streamed prose and reasoning end as interrupted, so a retry starts a
    /// fresh answer instead of appending to the abandoned one.
    fn discard_partial_output(&mut self) {
        for body in [self.prose.take(), self.reasoning.take()]
            .into_iter()
            .flatten()
        {
            let node = body.snapshot();
            body.settle(node.result.text, node.result.data, Phase::Interrupted);
            self.publish(|ui| ui.result_node(&body));
        }
    }
    /// Interrupts every prose and reasoning body the failed attempt produced, including bodies that
    /// a later delta already closed as completed. Returns whether any of them streamed text.
    fn discard_attempt_output(&mut self) -> bool {
        // The open prose and reasoning slots end with the attempt, so the next one starts fresh.
        self.discard_partial_output();
        let mut had_output = std::mem::take(&mut self.attempt_arguments);
        for body in std::mem::take(&mut self.attempt_bodies) {
            let node = body.snapshot();
            had_output |= !node.result.text.is_empty();
            if node.result.phase != Phase::Interrupted {
                body.settle(node.result.text, node.result.data, Phase::Interrupted);
                self.publish(|ui| ui.result_node(&body));
            }
        }
        had_output
    }
    pub fn finish(&mut self, interrupted: bool) {
        self.finish_request_timing(false);
        self.settle_inference(if interrupted {
            Phase::Interrupted
        } else {
            Phase::Completed
        });
        for body in [self.prose.take(), self.reasoning.take()]
            .into_iter()
            .flatten()
            .chain(self.tools.drain(..).map(|tool| tool.body))
            .collect::<Vec<_>>()
        {
            let node = body.snapshot();
            body.settle(
                node.result.text,
                node.result.data,
                if interrupted || node.kind == "tool" {
                    Phase::Interrupted
                } else {
                    Phase::Completed
                },
            );
            self.publish(|ui| ui.result_node(&body));
        }
    }

    fn finish_request_timing(&mut self, succeeded: bool) {
        if let Some(clock) = self.request_clock.take() {
            let (timing, report) = clock.finish(succeeded, Instant::now());
            self.request_timing.add(&timing);
            if let Some(body) = self.timing_body.take() {
                let state = body.snapshot();
                let mut data = state.result.data.unwrap_or_else(|| json!({}));
                data["latency"] = report;
                body.settle_timed(state.result.text, Some(data), state.result.phase, None);
                self.publish(|ui| ui.result_node(&body));
            }
        }
    }

    /// Record a phase of the current model request. The caller forwards it to the inner surface.
    fn observe_phase(&mut self, phase: crate::agent::RequestPhase) {
        use crate::agent::RequestPhase;
        // Backoff follows a failed attempt: its whole reply is discarded, and the surface
        // gets one typed attempt boundary, emitted only when some of that reply streamed.
        if phase == RequestPhase::Backoff {
            let had_output = self.discard_attempt_output();
            if had_output {
                self.publish(|ui| {
                    ui.event(&crate::agent::ui::ui_event::UiEvent::new(
                        crate::agent::ui::ui_event::EventKind::Retry,
                        "Provider retry: the partial answer from the failed attempt was discarded; the next attempt starts fresh.",
                    ))
                });
            }
        }
        if let Some(clock) = &mut self.request_clock {
            clock.phase(phase, Instant::now());
        }
        if let Some(body) = &self.timing_body {
            match phase {
                RequestPhase::Retrying => body.milestone(Milestone::Restart),
                RequestPhase::Cancelling => body.milestone(Milestone::CancelRequested),
                _ => {}
            }
        }
        if let Some(body) = &self.inference {
            let state = if phase == RequestPhase::Cancelling {
                Phase::Interrupted
            } else {
                Phase::Running
            };
            if body.read(|node| node.result.phase != state || node.result.text != phase.label()) {
                body.settle(
                    phase.label().to_string(),
                    Some(serde_json::json!({"phase":phase.label(),"scope":"inference attempt"})),
                    state,
                );
                let body = body.clone();
                self.publish(|ui| ui.result_node(&body));
            } else if phase == RequestPhase::Retrying {
                let body = body.clone();
                self.publish(|ui| ui.result_node(&body));
            }
        }
    }
}
impl Ui for StateUi<'_> {
    fn execution_error(&self) -> Option<String> {
        self.tree
            .check_persistence()
            .err()
            .or_else(|| self.inner.execution_error())
    }
    fn renders_workers(&self) -> bool {
        self.inner.renders_workers()
    }
    fn runtime_tree(&self) -> Option<Tree> {
        Some(self.tree.clone())
    }
    fn owner(&mut self) -> Option<crate::agent::ui::surface::Owner<'_>> {
        self.inner.owner()
    }
    fn runtime(&mut self, tree: &Tree) {
        self.inner.runtime(tree)
    }
    fn result_node(&mut self, body: &Body) {
        self.publish(|ui| ui.result_node(body))
    }
    fn before_tool_batch(&mut self, lead: &str, opening_speech: Option<&str>) {
        self.publish(|ui| ui.before_tool_batch(lead, opening_speech));
    }
    fn queue_speech(&mut self, text: &str) -> Option<ToolOutput> {
        if let Err(error) = self.tree.check_persistence() {
            return Some(ToolOutput::err(error));
        }
        self.inner.queue_speech(text)
    }
    fn text_delta(&mut self, text: &str) {
        self.note_delta();
        self.turn_marks.text(text, Instant::now());
        if self.reasoning.is_some() {
            self.close_prose();
        }
        let body = if let Some(body) = &self.prose {
            body.clone()
        } else {
            let body = self.tree.start("assistant", "answer", self.parent.clone());
            self.attempt_bodies.push(body.clone());
            self.prose = Some(body.clone());
            body
        };
        body.append(text);
        self.publish(|ui| {
            ui.result_node(&body);
            ui.text_delta(text);
        });
    }
    fn reasoning_delta(&mut self, text: &str) {
        self.note_delta();
        if self.prose.is_some() {
            self.close_prose();
        }
        let body = if let Some(body) = &self.reasoning {
            body.clone()
        } else {
            let body = self
                .tree
                .start("reasoning", "reasoning", self.parent.clone());
            self.attempt_bodies.push(body.clone());
            self.reasoning = Some(body.clone());
            body
        };
        body.append(text);
        self.publish(|ui| {
            ui.result_node(&body);
            ui.reasoning_delta(text);
        });
    }
    fn prompt_recorded(&mut self) {
        self.inner.prompt_recorded();
    }
    fn completion(&mut self, summary: &Value) {
        let phase = Phase::from_status(summary["outcome"].as_str().unwrap_or("failed"));
        let body = self
            .tree
            .start("completion", "Turn outcome", self.parent.clone());
        body.settle(String::new(), Some(summary.clone()), phase);
        self.publish(|ui| {
            ui.result_node(&body);
            ui.completion(summary);
        });
    }
    fn tool_call(&mut self, name: &str, summary: &str) {
        self.start_tool(name, None);
        if let Some(tool) = self.tools.last() {
            tool.body
                .present(crate::agent::legacy_tool_presentation(name, summary, ""));
        }
        self.publish(|ui| ui.tool_call(name, summary));
    }
    fn tool_call_with_id(&mut self, call_id: &str, name: &str, summary: &str) {
        self.start_tool(name, Some(call_id));
        if let Some(tool) = self.tools.last() {
            tool.body
                .present(crate::agent::legacy_tool_presentation(name, summary, ""));
        }
        self.publish(|ui| ui.tool_call_with_id(call_id, name, summary));
    }
    fn tool_call_with_args(&mut self, call_id: &str, name: &str, summary: &str, args: &Value) {
        self.start_tool(name, Some(call_id));
        let view = self.registry.render_call(name, args);
        if let Some(tool) = self.tools.last_mut() {
            tool.args = args.clone();
            tool.body.present(view.clone());
            let body = tool.body.clone();
            self.publish(|ui| ui.result_node(&body));
        }
        self.publish(|ui| {
            ui.tool_call_with_args(call_id, name, summary, args);
            ui.tool_presentation(call_id, &view);
        });
    }
    fn tool_presentation(
        &mut self,
        call_id: &str,
        view: &crate::tools::surface::presentation::Presentation,
    ) {
        if let Some(tool) = self
            .tools
            .iter()
            .find(|tool| tool.call_id.as_deref() == Some(call_id))
        {
            tool.body.present(view.clone());
        }
        self.publish(|ui| ui.tool_presentation(call_id, view));
    }
    fn tool_output(&mut self, name: &str, text: &str) {
        self.route_tool_text(None, name, text, false);
        self.publish(|ui| ui.tool_output(name, text));
    }
    fn tool_output_with_id(&mut self, call_id: &str, name: &str, text: &str) {
        self.route_tool_text(Some(call_id), name, text, false);
        self.publish(|ui| ui.tool_output_with_id(call_id, name, text));
    }
    /// Progress is a replacement snapshot, so the body keeps only the latest one per call.
    fn tool_progress(&mut self, name: &str, text: &str) {
        self.route_tool_text(None, name, text, true);
        self.publish(|ui| ui.tool_progress(name, text));
    }
    fn tool_progress_with_id(&mut self, call_id: &str, name: &str, text: &str) {
        self.route_tool_text(Some(call_id), name, text, true);
        self.publish(|ui| ui.tool_progress_with_id(call_id, name, text));
    }
    fn tool_result(&mut self, name: &str, output: &ToolOutput) {
        self.settle_tool(name, None, output);
        self.publish(|ui| ui.tool_result(name, output));
    }
    fn tool_result_with_id(&mut self, call_id: &str, name: &str, output: &ToolOutput) {
        self.settle_tool(name, Some(call_id), output);
        self.publish(|ui| ui.tool_result_with_id(call_id, name, output));
    }
    fn owns_attempt_boundary(&self) -> bool {
        true
    }
    fn notice(&mut self, v: &str) {
        self.inner.notice(v)
    }
    fn received_message(&mut self, notice: &str, from: &str, text: &str) {
        self.inner.received_message(notice, from, text)
    }
    fn event(&mut self, event: &crate::agent::ui::ui_event::UiEvent) {
        self.inner.event(event)
    }
    fn changed_files(&mut self, paths: &[String]) {
        self.inner.changed_files(paths)
    }
    fn diagnostic(&mut self, v: &str) {
        self.inner.diagnostic(v)
    }
    fn background_notice(&mut self, v: &str) {
        self.inner.background_notice(v)
    }
    fn background_output(&mut self, name: &str, text: &str, replace: bool) {
        self.inner.background_output(name, text, replace)
    }
    fn image(&mut self, v: &Value) {
        self.inner.image(v)
    }
    fn generated_image(&mut self, v: &Value) {
        self.inner.generated_image(v)
    }
    fn request_policy(&mut self, v: &Value) {
        self.inner.request_policy(v)
    }
    fn efficiency(&mut self, report: &Value) {
        self.inner.efficiency(report)
    }
    fn result_review(&mut self, record: &Value) {
        self.inner.result_review(record)
    }
    fn session_review(&mut self, session_id: &str, report: &Value) {
        self.inner.session_review(session_id, report)
    }
    fn check_passed(&mut self) {
        self.inner.check_passed();
    }
    fn check_passed_with_delivery(&mut self, open_count: &dyn Fn() -> usize) {
        self.inner.check_passed_with_delivery(open_count);
    }
    fn omni_activity(&mut self, summary: &str) {
        self.inner.omni_activity(summary)
    }
    fn usage(&mut self, p: Option<u64>, o: Option<u64>, s: f64) {
        self.inner.usage(p, o, s)
    }
    fn usage_with_timing(
        &mut self,
        prompt: Option<u64>,
        output: Option<u64>,
        seconds: f64,
        timing: crate::llm::InferenceTiming,
    ) {
        self.inner
            .usage_with_timing(prompt, output, seconds, timing);
    }
    fn context_usage(&mut self, tokens: u64, estimated: bool) {
        self.inner.context_usage(tokens, estimated)
    }
    fn model_progress(&mut self, p: &ModelProgress) {
        self.inner.model_progress(p)
    }
    fn tool_arguments_delta(&mut self, i: u64, id: &str, n: &str, d: &str) {
        self.attempt_arguments = true;
        self.note_delta();
        self.inner.tool_arguments_delta(i, id, n, d)
    }
    fn edit_preview(&mut self, index: u64, id: &str, text: &str) {
        self.inner.edit_preview(index, id, text);
    }
    fn cached_usage(&mut self, r: Option<u64>, w: Option<u64>) {
        self.inner.cached_usage(r, w)
    }
    fn extension_panel(&mut self, t: &str, m: &str) {
        self.inner.extension_panel(t, m)
    }
    fn review_turn_draft(&mut self, drafted: &str, cancel: &AtomicBool) -> bool {
        self.inner.review_turn_draft(drafted, cancel)
    }
    fn role(&mut self, r: &str, m: &str) {
        self.close_prose();
        self.inner.role(r, m)
    }
    fn policy_explanation(
        &mut self,
        call_id: &str,
        tool: &str,
        explanation: &crate::agent::safety::approval::PolicyExplanation,
    ) {
        self.inner.policy_explanation(call_id, tool, explanation);
    }
    fn approve(&mut self, t: &str, s: &str) -> Decision {
        self.inner.approve(t, s)
    }
    fn approve_with_cancel(&mut self, t: &str, s: &str, c: &AtomicBool) -> Decision {
        self.inner.approve_with_cancel(t, s, c)
    }
    fn approve_call(
        &mut self,
        call_id: &str,
        t: &str,
        s: &str,
        c: Option<&AtomicBool>,
    ) -> Decision {
        self.inner.approve_call(call_id, t, s, c)
    }
    fn approve_call_with_preview(
        &mut self,
        call_id: &str,
        tool: &str,
        summary: &str,
        preview: &crate::agent::safety::approval::ApprovalPreview,
        cancel: Option<&AtomicBool>,
    ) -> Decision {
        self.inner
            .approve_call_with_preview(call_id, tool, summary, preview, cancel)
    }
    fn approve_batch(&mut self, calls: &[crate::llm::ToolCall], cancel: &AtomicBool) -> Vec<bool> {
        self.inner.approve_batch(calls, cancel)
    }
    fn ask_user(&mut self, title: &str, question: &str, options: &[String]) -> Option<String> {
        self.inner.ask_user(title, question, options)
    }
    fn ask_questions(
        &mut self,
        request: &crate::agent::workflow::questions::QuestionRequest,
        cancel: &AtomicBool,
    ) -> crate::agent::workflow::questions::QuestionOutcome {
        self.inner.ask_questions(request, cancel)
    }
    fn inference_discarded(&mut self, reason: &str) {
        if let Some(body) = self.inference.as_ref().or(self.timing_body.as_ref()) {
            body.milestone(Milestone::Discarded);
        }
        self.discard_inference();
        self.inner.inference_discarded(reason);
    }
    fn inference_discarded_event(&mut self, event: &crate::agent::ui::ui_event::UiEvent) {
        if let Some(body) = self.inference.as_ref().or(self.timing_body.as_ref()) {
            body.milestone(Milestone::Discarded);
        }
        self.discard_inference();
        self.inner.inference_discarded_event(event);
    }
    fn interactive_input(&self) -> bool {
        self.inner.interactive_input()
    }

    fn approval_reason(&mut self) -> Option<String> {
        self.inner.approval_reason()
    }
    fn heartbeat(&mut self) {
        self.inner.heartbeat()
    }
    fn compacting(&mut self, active: bool) {
        self.inner.compacting(active);
    }
    fn background_compacting(&mut self, active: bool) {
        self.inner.background_compacting(active);
    }
    fn model_wait(&mut self, s: Duration) {
        self.inner.model_wait(s)
    }
    fn request_finished(&mut self, succeeded: bool) {
        self.finish_request_timing(succeeded);
        self.inner.request_finished(succeeded);
    }
    fn request_latency(&self) -> Value {
        let mut report = self.request_timing.snapshot();
        report["turn"] = self.turn_marks.snapshot();
        report
    }
    fn request_content(&mut self) {
        if !self.first_content_observed
            && let Some(body) = &self.timing_body
        {
            self.first_content_observed = true;
            body.milestone(Milestone::FirstContent);
            let body = body.clone();
            self.publish(|ui| ui.result_node(&body));
        }
    }
    fn provider_retry_control(&mut self, control: Option<crate::llm::provider::RetryControl>) {
        self.inner.provider_retry_control(control);
    }
    fn request_started(&mut self) {
        self.request_finished(false);
        let now = Instant::now();
        self.turn_marks.request_started(now);
        self.request_clock = Some(super::request_timing::RequestClock::new(now));
        self.first_content_observed = false;
        // Each model request answers on its own: the previous reply is a finished message,
        // so the next one must not continue it mid-sentence.
        self.close_prose();
        self.attempt_bodies.clear();
        self.attempt_arguments = false;
        self.settle_inference(Phase::Completed);
        self.inference = Some(self.tree.start_timed(
            "inference",
            "Model request",
            self.parent.clone(),
        ));
        self.timing_body = self.inference.clone();
        self.observe_phase(crate::agent::RequestPhase::Waiting);
        self.inner.request_started();
    }
    fn request_phase(&mut self, phase: crate::agent::RequestPhase) {
        self.observe_phase(phase);
        self.inner.request_phase(phase)
    }
    fn take_steering(&mut self) -> Vec<String> {
        self.inner.take_steering()
    }
    fn take_boundary_steering(&mut self) -> Vec<String> {
        self.inner.take_boundary_steering()
    }
    fn pending_input(&mut self) -> bool {
        self.inner.pending_input()
    }
    fn take_background_request(&mut self) -> bool {
        self.inner.take_background_request()
    }
    fn take_pending_messages(&mut self) -> Vec<String> {
        self.inner.take_pending_messages()
    }
    fn restore_pending_messages(&mut self, messages: Vec<String>) {
        self.inner.restore_pending_messages(messages)
    }
    fn pending_message_accepted(&mut self, text: &str) {
        self.inner.pending_message_accepted(text)
    }
    fn take_independent_messages(&mut self) -> Vec<String> {
        self.inner.take_independent_messages()
    }
    fn defer_pending_messages(&mut self, messages: Vec<String>) {
        self.inner.defer_pending_messages(messages)
    }
    fn steering_applied(&mut self, text: &str) {
        self.inner.steering_applied(text)
    }
    fn maintenance_ready(&mut self) -> bool {
        self.inner.maintenance_ready()
    }
    fn tool_timing(&mut self, id: &str, n: &str, s: f64) {
        self.inner.tool_timing(id, n, s)
    }
    fn todo(&mut self, t: &TodoList) {
        self.inner.todo(t)
    }
    fn tool_not_run(&mut self, call: &crate::llm::ToolCall, summary: &str, output: &ToolOutput) {
        self.start_tool(&call.name, Some(&call.id));
        let view = self.registry.render_call(&call.name, &call.arguments);
        if let Some(tool) = self.tools.last_mut() {
            tool.args = call.arguments.clone();
            tool.body.present(view);
        }
        self.settle_tool(&call.name, Some(&call.id), output);
        self.publish(|ui| ui.tool_not_run(call, summary, output));
    }
}

#[cfg(test)]
mod tests;
