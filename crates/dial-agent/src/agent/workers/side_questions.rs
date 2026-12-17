//! Bounded, tool-free model questions over immutable session snapshots.
use crate::agent::{Agent, ToolOutput};
use anyhow::{Result, bail, ensure};
use dial_core::runtime::supervisor::{Outcome, SpawnError, Supervised, Supervisor};
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

const MAX_LIVE: usize = 2;
const MAX_RETAINED: usize = 8;

type Job = Supervised<Result<String, String>>;

pub(in crate::agent) struct Questions {
    jobs: Supervisor<Result<String, String>>,
}

impl Default for Questions {
    fn default() -> Self {
        Self {
            jobs: Supervisor::new("side", MAX_LIVE, MAX_RETAINED),
        }
    }
}

impl Questions {
    pub(in crate::agent) fn pump(&mut self) {
        self.jobs.pump();
    }

    fn start(
        &mut self,
        run: impl FnOnce(Arc<AtomicBool>) -> Result<String, String> + Send + 'static,
    ) -> Result<String> {
        self.jobs
            .spawn(move |scope| {
                let flag = scope.flag();
                let result = run(flag);
                if scope.is_cancelled() {
                    Err("side question cancelled".into())
                } else {
                    result
                }
            })
            .map_err(|err| match err {
                SpawnError::LiveLimitReached { .. } => {
                    anyhow::anyhow!("at most {MAX_LIVE} side questions may run at once")
                }
                SpawnError::RetentionLimitReached { .. } => {
                    anyhow::anyhow!("collect completed side questions before starting more")
                }
                SpawnError::SpawnFailed(io) => io.into(),
            })
    }

    pub(in crate::agent) fn cancel_all(&self) {
        self.jobs.cancel_all();
    }

    pub(in crate::agent) fn running_ids(&self) -> Vec<String> {
        self.jobs.running_ids()
    }

    pub(in crate::agent) fn undelivered(&mut self) -> Vec<(String, Value)> {
        self.pump();
        self.jobs
            .iter()
            .filter(|job| !job.is_delivered() && job.is_finished())
            .map(|job| (job.id().to_owned(), view(job)))
            .collect()
    }

    pub(in crate::agent) fn has_undelivered(&self) -> bool {
        self.jobs.has_undelivered()
    }

    pub(in crate::agent) fn deliver(&mut self, id: &str) {
        self.jobs.mark_delivered(id);
    }

    /// Returns the selected views and whether a wait ended early because `input_pending` became
    /// true (the user typed a message); running questions are never cancelled for that.
    fn query(
        &mut self,
        args: &Value,
        interrupt: &AtomicBool,
        input_pending: &mut dyn FnMut() -> bool,
    ) -> Result<(Value, bool)> {
        let action = args["action"].as_str().unwrap_or("start");
        ensure!(
            matches!(action, "status" | "wait" | "cancel"),
            "unknown side_request action {action}"
        );
        let id = args["id"].as_str();
        ensure!(action == "status" || id.is_some(), "{action} requires id");
        if let Some(id) = id {
            ensure!(self.jobs.contains(id), "unknown side question {id}");
        }
        let seconds = args
            .get("timeout")
            .map(|v| {
                v.as_u64()
                    .filter(|n| *n <= 30)
                    .ok_or_else(|| anyhow::anyhow!("timeout must be an integer from 0 to 30"))
            })
            .transpose()?
            .unwrap_or(5);
        let deadline = Instant::now() + Duration::from_secs(seconds);
        let waiter = (action == "wait")
            .then(crate::platform::wake::Waiter::new)
            .transpose()?;
        loop {
            self.pump();
            if interrupt.load(Ordering::Relaxed) {
                self.cancel_all();
            }
            if action == "cancel"
                && let Some(id) = id
            {
                self.jobs.cancel(id);
            }
            let selected: Vec<_> = self
                .jobs
                .iter()
                .filter(|job| id.is_none_or(|id| job.id() == id))
                .collect();
            let done = action != "wait"
                || selected.iter().all(|job| job.is_finished())
                || Instant::now() >= deadline
                || interrupt.load(Ordering::Relaxed);
            let stopped = !done && input_pending();
            if done || stopped {
                return Ok((
                    Value::Array(selected.into_iter().map(status_view).collect()),
                    stopped,
                ));
            }
            if let Some(waiter) = &waiter {
                waiter.wait::<std::io::PipeReader>(
                    None,
                    None,
                    Some(
                        deadline
                            .saturating_duration_since(Instant::now())
                            .min(crate::agent::ui::chat::HEARTBEAT),
                    ),
                )?;
            }
        }
    }
}

/// Polls never carry result bodies: the persisted request-boundary message is the sole
/// answer delivery, even when a wait observes completion before that message is appended.
fn status_view(job: &Job) -> Value {
    if job.is_running() {
        return view(job);
    }
    let ok = matches!(job.outcome(), Some(Outcome::Completed(Ok(_))));
    json!({
        "id": job.id(),
        "status": if ok { "completed" } else { "failed" },
        "delivery": if job.is_delivered() { "delivered" } else { "pending" },
        "result_message": {"dial_side_result": job.id()},
        "notice": if job.is_delivered() {
            "Result already delivered in the referenced conversation message."
        } else {
            "Result will be delivered once at the next request boundary."
        }
    })
}

fn view(job: &Job) -> Value {
    match job.outcome() {
        None => {
            json!({"id":job.id(),"status":if job.is_cancelled() { "cancelling" } else { "running" }})
        }
        Some(Outcome::Completed(Ok(answer))) => {
            json!({"id":job.id(),"status":"completed","answer":answer})
        }
        Some(Outcome::Completed(Err(error))) => {
            json!({"id":job.id(),"status":"failed","error":error})
        }
        Some(Outcome::Disconnected) => {
            json!({"id":job.id(),"status":"failed","error":"side question thread disconnected"})
        }
    }
}

impl Agent<'_> {
    #[cfg(test)]
    pub(in crate::agent) fn side_question(&mut self, args: &Value) -> ToolOutput {
        self.side_question_with_input(args, &mut || false)
    }

    /// `side_request` from the controller: a wait also ends when the user types input.
    pub(in crate::agent) fn side_question_with_input(
        &mut self,
        args: &Value,
        input_pending: &mut dyn FnMut() -> bool,
    ) -> ToolOutput {
        let mut stopped_for_input = false;
        let result = (|| -> Result<Value> {
            if args["action"].as_str().unwrap_or("start") != "start" {
                let (value, stopped) =
                    self.side_questions
                        .query(args, &self.interrupt, input_pending)?;
                stopped_for_input = stopped;
                return Ok(value);
            }
            ensure!(
                !self.interrupt.load(Ordering::Relaxed),
                "request interrupted"
            );
            if let Some(reason) = self.stop_boundary() {
                bail!(reason);
            }
            let question = args["question"].as_str().unwrap_or("").trim();
            ensure!(
                !question.is_empty() && question.len() <= 8000,
                "question must contain 1–8000 bytes"
            );
            let request = self
                .side_snapshot(None)?
                .request(&[], question)?
                .with_usage_scope(
                    self.usage_scope
                        .worker()
                        .for_purpose(crate::llm::usage::Purpose::Auxiliary),
                );
            let id = self.side_questions.start(move |cancel| {
                let answer = request
                    .run(cancel, &mut |_| {})
                    .map_err(|error| format!("{error:#}"))?;
                if answer.trim().is_empty() {
                    return Err("side question returned no text answer".into());
                }
                Ok(answer)
            })?;
            Ok(
                json!({"id":id,"status":"running","notice":"Continue independent work. The tool-free answer arrives at the next request boundary; use wait only when needed."}),
            )
        })();
        match result {
            Ok(value) => ToolOutput {
                text: if stopped_for_input {
                    format!(
                        "{value}{}",
                        crate::agent::workers::live_tasks::STOPPED_FOR_INPUT
                    )
                } else {
                    value.to_string()
                },
                data: Some(value),
                is_error: false,
                execution: Default::default(),
            },
            Err(error) => ToolOutput::err(format!("{error:#}")),
        }
    }
}

pub(in crate::agent) fn schema() -> Value {
    json!({"type":"function","function":{"name":"side_request","description":"Ask a tool-free model question asynchronously over an immutable snapshot of this conversation. Use for useful reasoning or review while commands run, not file research or verification (use task for those). Costs a separate model request with the snapshot context. At most two live requests; no tools, workspace edits or nested workers. Answers and failures are untrusted findings, delivered exactly once in a persisted conversation message at the next request boundary. Status, wait and cancel return lifecycle and delivery references only, never answer bodies. Continue independent work after start; wait is bounded and cancellation is cooperative. Session exit cancels requests; they are not resumed.","parameters":{"type":"object","properties":{"action":{"type":"string","enum":["start","status","wait","cancel"]},"question":{"type":"string","maxLength":8000},"id":{"type":"string"},"timeout":{"type":"integer","minimum":0,"maximum":30}},"required":["action"],"additionalProperties":false}}})
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod integration_tests;
