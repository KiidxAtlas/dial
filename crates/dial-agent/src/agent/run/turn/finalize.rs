//! Unified completion delivery pipeline shared by plain replies and typed `finish(...)` calls.
//!
//! Both completion surfaces must enforce identical post-acceptance boundaries: live steering and
//! interruption checks, external-thinking scratchpad stripping *before* review, stop-boundary
//! gating for `quality_review` and `coach_completion`, completion notes, change disclosure, visual
//! summaries, and training-request capture.

use super::*;
use crate::agent::run::engine::Tick;
use crate::agent::ui::chat::ChatOptions;

/// Which surface produced the accepted turn answer.
pub(super) enum DeliverySurface {
    /// A plain assistant reply already persisted and streamed (except any newly appended suffix).
    Plain { outcome: TurnOutcome },
    /// A typed `finish(...)` tool call whose final text has not yet been persisted or streamed.
    Finish(crate::agent::outcome::completion::Finish),
}

/// Request facts needed by the shared delivery tail.
pub(super) struct DeliveryContext<'a> {
    pub step: u32,
    pub reply: &'a llm::Reply,
    pub context_before: &'a [Value],
    pub request_tools: &'a [Value],
}

/// Longest one result review may take; the run's deadline can shorten it.
const RESULT_REVIEW_TIMEOUT_SECS: u64 = 120;

impl Agent<'_> {
    /// Ask the session's model, in a fresh context without tools, whether the code misread its
    /// input. Returns the message that sends a reported record back for a test. A review that
    /// fails or cannot be parsed never blocks the answer.
    fn review_result(
        &mut self,
        turn: &TurnState<'_>,
        backend: &mut Backend,
        step: u32,
        ui: &mut dyn Ui,
    ) -> Result<Option<Value>> {
        let Some(evidence) = self.result_review_evidence() else {
            return Ok(None);
        };
        self.step_checks.result_review.started();
        let mut request =
            crate::agent::verify::result_review::request(&evidence.text, &self.version.harness);
        match self.provider_request_with(&request, ui) {
            Ok(Some(rewritten)) => request = rewritten,
            Ok(None) => {}
            Err(_) => return Ok(None),
        }
        request.tools.clear();
        let timeout = match self.request_timeout() {
            0 => RESULT_REVIEW_TIMEOUT_SECS,
            remaining => remaining.min(RESULT_REVIEW_TIMEOUT_SECS),
        };
        ui.diagnostic("Reviewing the result against its input in a fresh context.");
        let usage = backend.set_usage_scope(Some(
            self.usage_scope
                .for_purpose(crate::llm::usage::Purpose::Auxiliary),
        ));
        let started = Instant::now();
        let interrupt = self.interrupt.clone();
        let reply = backend.with_isolated_request_controls(|backend| {
            crate::agent::ui::chat::chat_attempt_with_ui(
                backend,
                turn.adapter.as_deref(),
                &request,
                ChatOptions {
                    timeout,
                    render_text: false,
                    context_tokens: None,
                    recovery: None,
                },
                interrupt,
                crate::agent::ChatSinks {
                    ui,
                    on_idle: &mut |ui| self.pump_subagents(ui),
                },
                crate::agent::ChatMonitors {
                    previews: None,
                    rules: None,
                    stream: None,
                    review: None,
                    wrap_up: None,
                    loops: None,
                },
            )
        });
        backend.set_usage_scope(usage);
        self.record_aux_request(backend, &reply, started);
        let mut review = json!({"messages":request.messages});
        if let Ok(reply) = &reply {
            review["reasoning"] = json!(reply.reasoning);
            review["reply"] = json!(reply.text);
            review["usage"] = json!({
                "input":reply.prompt_tokens, "output":reply.completion_tokens,
                "cache_read":reply.cached_prompt_tokens, "cache_write":reply.cache_creation_tokens
            });
        }
        let verdict = reply
            .map_err(|error| format!("{error:#}"))
            .and_then(|reply| crate::agent::verify::result_review::parse(&reply.text));
        let (status, detail) = match &verdict {
            Ok(None) => ("no_error_found", Value::Null),
            Ok(Some(finding)) => ("error_reported", json!(finding)),
            Err(error) => ("skipped", json!(error)),
        };
        review["status"] = json!(status);
        review["detail"] = detail.clone();
        review["seconds"] = json!(started.elapsed().as_secs_f64());
        ui.result_review(&review);
        self.record(
            step,
            "result_review",
            json!({
                "status":status, "detail":detail, "verified":false,
                "elapsed_ms":started.elapsed().as_millis() as u64
            }),
        )?;
        Ok(self.step_checks.result_review.settle(verdict, &evidence))
    }

    /// Finalize an accepted plain reply or `finish(...)` call through one shared delivery path.
    pub(super) fn finalize_turn_delivery(
        &mut self,
        turn: &mut TurnState<'_>,
        backend: &mut Backend,
        ui: &mut dyn Ui,
        delivery: DeliveryContext<'_>,
        surface: DeliverySurface,
    ) -> Result<Tick<TurnReport>> {
        let DeliveryContext {
            step,
            reply,
            context_before,
            request_tools,
        } = delivery;

        let (mut text, outcome, persist_and_stream_all) = match surface {
            DeliverySurface::Plain { outcome } => (reply.text.clone(), outcome, false),
            DeliverySurface::Finish(mut finish) => {
                let accepted_live = self.flush_accepted_live_steering(ui)?;
                if self.take_steering(ui)? || accepted_live {
                    turn.steering_pending = true;
                    return Ok(Tick::Again);
                }
                if self.interrupt.load(Ordering::SeqCst) {
                    return Ok(Tick::Finished(TurnReport::interrupted(step + 1)));
                }
                // Strip private `<scratchpad>` blocks before completion review so raw internal
                // reasoning never leaks into coach prompts or final reports.
                self.normalize_finish(&mut finish);
                (finish.text, finish.outcome, true)
            }
        };

        // Past a deadline or cost cap the answer is delivered without another review or coach call.
        let reviewable = self.stop_boundary().is_none();
        if outcome == TurnOutcome::Completed {
            if reviewable && let Some(message) = self.quality_review(ui)? {
                turn.notices.push_raw(message);
                return Ok(Tick::Again);
            }
            if reviewable
                && let Some(message) = self.coach_completion(
                    &mut turn.coach_turn,
                    backend,
                    turn.user_goal,
                    &text,
                    step,
                    ui,
                )?
            {
                turn.notices.push_raw(message);
                return Ok(Tick::Again);
            }
            if reviewable && let Some(message) = self.review_result(turn, backend, step, ui)? {
                turn.notices.push_raw(message);
                return Ok(Tick::Again);
            }
            let initial_len = text.len();
            let verification = self.unrun_verification_note();
            if !verification.is_empty() {
                text.push_str(&verification);
            }
            text.push_str(&self.step_checks.result_review.note());
            let note = turn.coach_turn.completion_note();
            if !note.is_empty() {
                text.push_str(&note);
            }
            text = self
                .step_checks
                .visual
                .summary(text, self.step_checks.revision());
            if !persist_and_stream_all && text.len() > initial_len {
                ui.text_delta(&text[initial_len..]);
            }
            self.disclose_turn_changes(ui);
            if self.capture_training_requests()
                && !crate::agent::behavior::session_review::carried(context_before)
            {
                let target = self.training_target(reply);
                self.training_capture.record(
                    context_before,
                    request_tools,
                    target,
                    reply.wire_form,
                );
            }
        }

        if persist_and_stream_all {
            self.push(json!({"role": "assistant", "content": text}))?;
            ui.text_delta(&text);
        }

        Ok(Tick::Finished(TurnReport {
            text,
            outcome,
            steps: step + 1,
            interrupted: false,
            trajectory: None,
        }))
    }
}
