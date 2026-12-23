//! A point-in-time view of work. Reports include older steps and optional follow-ups;
//! completion, retry credit and next actions consider only this instruction's required work.

use serde_json::Value;

use crate::agent::outcome::completion::TurnOutcome;
use crate::agent::workflow::todo::{Kind, Status, Task, TodoList};
use crate::agent::workflow::working_state;

/// Unified view of open/blocked steps, optional follow-ups, and declared deliverables.
pub(in crate::agent) struct Obligations<'a> {
    pub(super) tasks: Vec<&'a Task>,
    pub(super) follow_ups: Vec<&'a Task>,
    pub(super) deliverables: Vec<&'a Value>,
    working: &'a Value,
    steps: Vec<&'a Task>,
    next_step: Option<&'a str>,
}

impl<'a> Obligations<'a> {
    pub(in crate::agent) fn collect(todo: &'a TodoList, control: &'a Value) -> Self {
        let working = &control["working_state"];
        let current_instruction = control["current_instruction_entry_id"].as_str();
        let mut work = Self {
            tasks: Vec::new(),
            follow_ups: Vec::new(),
            deliverables: working_state::open_deliverables(working).collect(),
            working,
            steps: Vec::new(),
            next_step: None,
        };
        for task in todo.open_tasks() {
            work.tasks.push(task);
            if task.kind == Kind::FollowUp {
                work.follow_ups.push(task);
            } else if task.belongs_to_instruction(current_instruction) {
                work.steps.push(task);
                if work.next_step.is_none()
                    && (task.status == Status::InProgress || task.ready(todo.tasks()))
                {
                    work.next_step = Some(&task.content);
                }
            }
        }
        work
    }

    pub(in crate::agent) fn has_open_steps(&self) -> bool {
        !self.steps.is_empty()
    }

    fn blocked_steps(&self) -> impl Iterator<Item = &Task> {
        self.steps
            .iter()
            .copied()
            .filter(|task| task.status == Status::Blocked)
    }

    pub(in crate::agent) fn remaining_work(&self) -> usize {
        self.steps.len() + self.deliverables.len()
    }

    fn actionable_deliverables(&self) -> impl Iterator<Item = &Value> {
        self.deliverables
            .iter()
            .copied()
            .filter(|item| matches!(item["status"].as_str(), Some("open" | "in_progress")))
    }

    /// Include waiting dependants: unlocking one must not erase credit for its prerequisite.
    pub(in crate::agent) fn unblocked_work(&self) -> usize {
        self.steps.len() - self.blocked_steps().count() + self.actionable_deliverables().count()
    }

    pub(in crate::agent) fn next_action(&self) -> Option<&str> {
        self.next_step.or_else(|| {
            self.actionable_deliverables()
                .next()
                .map(|item| item["id"].as_str().unwrap_or("unnamed deliverable"))
        })
    }

    /// True when at least one execution step or declared deliverable is explicitly blocked.
    pub(in crate::agent) fn has_external_blocker(&self) -> bool {
        self.blocked_steps().next().is_some()
            || self
                .deliverables
                .iter()
                .any(|item| item["status"] == "blocked")
    }

    /// Rejection outcome for an unaccepted delivery: `Blocked` when an explicit blocker is
    /// recorded on a step or deliverable, otherwise `Incomplete`.
    pub(in crate::agent) fn rejection_outcome(&self) -> TurnOutcome {
        if self.has_external_blocker() {
            TurnOutcome::Blocked
        } else {
            TurnOutcome::Incomplete
        }
    }

    /// Blocking diagnostic for blocked steps, open execution steps, or incomplete deliverables.
    pub(in crate::agent) fn completion_blocker(&self) -> Option<String> {
        let blocked: Vec<_> = self
            .blocked_steps()
            .map(|task| {
                let reason = task
                    .note
                    .as_deref()
                    .unwrap_or("No blocking reason recorded");
                format!("{}: {reason}", task.content)
            })
            .collect();
        if !blocked.is_empty() {
            return Some(format!(
                "Explicitly blocked tasks remain. Resolve their prerequisites or report outcome=blocked.\n{}",
                blocked.join("\n")
            ));
        }
        if let Some(reason) = working_state::completion_blocker(self.working, &self.deliverables) {
            return Some(reason);
        }
        if self.has_open_steps() {
            return Some(format!(
                "Execution steps remain open: {}. Complete or explicitly block them; a final reply does not close them.",
                self.steps
                    .iter()
                    .map(|step| step.content.as_str())
                    .collect::<Vec<_>>()
                    .join("; ")
            ));
        }
        None
    }

    /// Counts only; keep the three-field UI notice contract. Details live in the ledger.
    pub(in crate::agent) fn outstanding_notice(&self) -> Option<String> {
        let follow_ups = self.follow_ups.len();
        let steps = self.tasks.len() - follow_ups;
        let deliverables = self.deliverables.len();
        (steps + deliverables + follow_ups > 0).then(|| format!(
            "Outstanding work retained: {steps} execution step(s), {deliverables} required deliverable(s), {follow_ups} optional follow-up(s)."
        ))
    }
}

#[cfg(test)]
mod resume_tests;
#[cfg(test)]
mod tests;
