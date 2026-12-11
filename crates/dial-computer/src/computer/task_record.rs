//! Session-scoped task record for recovery and exact-blocker handoffs.
//!
//! Tracks completed steps and their verification evidence so Dial can resume
//! after a modal, app switch, or interruption without redoing verified work,
//! and ask at the exact blocker rather than handing the whole task back.

use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::computer::verified::ActionOutcome;

/// Lifecycle state of a tracked computer-use task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    InProgress,
    Blocked,
    Completed,
    Failed,
}

/// Typed category for a handoff blocker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockerKind {
    AmbiguousTarget,
    ConsequentialAction,
    WrongAccount,
    MissingPermission,
    FocusInterrupted,
    DestinationConflict,
    UnknownEffect,
}

/// One recorded step in a task with its outcome and verification evidence.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordedStep {
    pub step_id: String,
    pub description: String,
    pub outcome: ActionOutcome,
    #[serde(default)]
    pub input_sent: bool,
    #[serde(default)]
    pub evidence: Value,
    #[serde(default)]
    pub timestamp_ms: u64,
}

/// Input for recording a blocker handoff on a task.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskBlockRequest {
    pub task_id: String,
    pub step_id: String,
    pub kind: BlockerKind,
    pub question: String,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default)]
    pub resume_hint: String,
}

/// Exact-blocker handoff preserving everything Dial already safely finished.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskHandoff {
    pub step_id: String,
    pub kind: BlockerKind,
    pub completed_summary: Vec<String>,
    pub question: String,
    pub options: Vec<String>,
    pub resume_hint: String,
    pub formatted_message: String,
}

/// User or runtime resolution that unblocks a paused task.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskResolution {
    pub step_id: String,
    pub answer: String,
    #[serde(default)]
    pub timestamp_ms: u64,
}

/// Durable in-session record of a multi-step computer task.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskRecord {
    pub task_id: String,
    pub goal: String,
    pub status: TaskStatus,
    pub steps: Vec<RecordedStep>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocker: Option<TaskHandoff>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub resolutions: Vec<TaskResolution>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub completion_evidence: Option<Value>,
}

impl TaskRecord {
    /// Returns true if `step_id` has already reached `ActionOutcome::Verified`.
    pub fn is_step_verified(&self, step_id: &str) -> bool {
        self.latest_step(step_id)
            .is_some_and(|step| step.outcome == ActionOutcome::Verified)
    }

    /// Returns the most recent recorded entry for `step_id`.
    pub fn latest_step(&self, step_id: &str) -> Option<&RecordedStep> {
        self.steps.iter().rev().find(|s| s.step_id == step_id)
    }

    /// Human-readable descriptions of all steps whose latest outcome is `Verified`.
    pub fn verified_step_summaries(&self) -> Vec<String> {
        let mut seen = BTreeMap::<&str, &RecordedStep>::new();
        for step in &self.steps {
            seen.insert(step.step_id.as_str(), step);
        }
        let mut ordered = Vec::new();
        for step in &self.steps {
            if let Some(latest) = seen.remove(step.step_id.as_str())
                && latest.outcome == ActionOutcome::Verified
            {
                ordered.push(latest.description.clone());
            }
        }
        ordered
    }

    /// Step IDs whose latest recorded outcome is still `Unknown`.
    pub fn unresolved_unknown_steps(&self) -> Vec<String> {
        let mut latest = BTreeMap::<&str, ActionOutcome>::new();
        for step in &self.steps {
            latest.insert(step.step_id.as_str(), step.outcome);
        }
        latest
            .into_iter()
            .filter(|&(_, outcome)| outcome == ActionOutcome::Unknown)
            .map(|(id, _)| id.to_owned())
            .collect()
    }
}

/// Per-session store of tracked computer-use tasks.
#[derive(Debug, Default)]
pub struct TaskStore {
    tasks: BTreeMap<String, TaskRecord>,
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(0)
}

impl TaskStore {
    pub fn start(&mut self, task_id: String, goal: String) -> Result<TaskRecord, String> {
        if task_id.trim().is_empty() {
            return Err("taskId must not be empty".into());
        }
        if goal.trim().is_empty() {
            return Err("goal must not be empty".into());
        }
        let record = self
            .tasks
            .entry(task_id.clone())
            .or_insert_with(|| TaskRecord {
                task_id,
                goal,
                status: TaskStatus::InProgress,
                steps: Vec::new(),
                blocker: None,
                resolutions: Vec::new(),
                completion_evidence: None,
            });
        Ok(record.clone())
    }

    pub fn get(&self, task_id: &str) -> Option<TaskRecord> {
        self.tasks.get(task_id).cloned()
    }

    pub fn list(&self) -> Vec<TaskRecord> {
        self.tasks.values().cloned().collect()
    }

    pub fn record_step(
        &mut self,
        task_id: &str,
        mut step: RecordedStep,
    ) -> Result<TaskRecord, String> {
        if step.step_id.trim().is_empty() {
            return Err("stepId must not be empty".into());
        }
        if step.timestamp_ms == 0 {
            step.timestamp_ms = now_epoch_ms();
        }
        let record = self
            .tasks
            .get_mut(task_id)
            .ok_or_else(|| format!("unknown task '{task_id}'"))?;
        record.steps.push(step);
        if record.status == TaskStatus::Blocked && record.blocker.is_none() {
            record.status = TaskStatus::InProgress;
        }
        Ok(record.clone())
    }

    pub fn block(&mut self, req: TaskBlockRequest) -> Result<TaskRecord, String> {
        if req.question.trim().is_empty() {
            return Err("blocker question must not be empty".into());
        }
        let record = self
            .tasks
            .get_mut(&req.task_id)
            .ok_or_else(|| format!("unknown task '{}'", req.task_id))?;
        let completed_summary = record.verified_step_summaries();
        let formatted_message =
            format_handoff_message(&completed_summary, &req.question, &req.options);
        record.blocker = Some(TaskHandoff {
            step_id: req.step_id,
            kind: req.kind,
            completed_summary,
            question: req.question,
            options: req.options,
            resume_hint: req.resume_hint,
            formatted_message,
        });
        record.status = TaskStatus::Blocked;
        Ok(record.clone())
    }

    pub fn resume(&mut self, task_id: &str, answer: String) -> Result<TaskRecord, String> {
        let record = self
            .tasks
            .get_mut(task_id)
            .ok_or_else(|| format!("unknown task '{task_id}'"))?;
        let step_id = record
            .blocker
            .take()
            .map(|b| b.step_id)
            .unwrap_or_else(|| "resume".to_owned());
        record.resolutions.push(TaskResolution {
            step_id,
            answer,
            timestamp_ms: now_epoch_ms(),
        });
        record.status = TaskStatus::InProgress;
        Ok(record.clone())
    }

    /// Marks a task completed only if no blocker is active and no step remains `Unknown`.
    pub fn complete(&mut self, task_id: &str, evidence: Value) -> Result<TaskRecord, String> {
        let record = self
            .tasks
            .get_mut(task_id)
            .ok_or_else(|| format!("unknown task '{task_id}'"))?;
        if let Some(blocker) = &record.blocker {
            return Err(format!(
                "cannot complete task '{task_id}' while blocked on step '{}': {}",
                blocker.step_id, blocker.question
            ));
        }
        let unknown = record.unresolved_unknown_steps();
        if !unknown.is_empty() {
            return Err(format!(
                "cannot complete task '{task_id}' with unverified unknown steps: {unknown:?}; verify them first"
            ));
        }
        record.status = TaskStatus::Completed;
        record.completion_evidence = Some(if evidence.is_null() {
            json!({ "verifiedSteps": record.verified_step_summaries() })
        } else {
            evidence
        });
        Ok(record.clone())
    }
}

fn format_handoff_message(completed: &[String], question: &str, options: &[String]) -> String {
    let mut parts = Vec::new();
    if !completed.is_empty() {
        parts.push(format!("Completed so far: {}.", completed.join("; ")));
    }
    parts.push(question.trim().to_owned());
    if !options.is_empty() {
        parts.push(format!("Options: {}.", options.join(" | ")));
    }
    parts.join(" ")
}

#[cfg(test)]
mod tests;
