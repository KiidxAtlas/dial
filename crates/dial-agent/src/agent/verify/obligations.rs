//! Canonical snapshot of open and blocked execution obligations across `TodoList` and
//! `working_state`.
//!
//! Completion gating, rejection-outcome selection (`Blocked` vs `Incomplete`), outstanding-work
//! notices and completion evidence all read from this single snapshot so they cannot disagree.

use serde_json::Value;

use crate::agent::outcome::completion::TurnOutcome;
use crate::agent::workflow::todo::{Kind, Status, TodoList};
use crate::agent::workflow::working_state;

/// Unified view of open/blocked steps, optional follow-ups, and declared deliverables.
pub(in crate::agent) struct Obligations<'a> {
    retained_steps: usize,
    working: &'a Value,
    open_steps: Vec<&'a str>,
    blocked_steps: Vec<String>,
    open_follow_ups: usize,
    open_deliverables: Vec<Value>,
    blocked_deliverables: bool,
}

impl<'a> Obligations<'a> {
    pub(in crate::agent) fn collect(todo: &'a TodoList, control: &'a Value) -> Self {
        let working = &control["working_state"];
        let current_instruction = control["current_instruction_entry_id"].as_str();
        let mut open_steps = Vec::new();
        let mut blocked_steps = Vec::new();
        let mut retained_steps = 0;
        let mut open_follow_ups = 0;
        for task in todo.tasks().iter().filter(|task| task.status.is_open()) {
            if task.kind == Kind::FollowUp {
                open_follow_ups += 1;
            } else if !task.belongs_to_instruction(current_instruction) {
                retained_steps += 1;
            } else {
                open_steps.push(task.content.as_str());
                if task.status == Status::Blocked {
                    blocked_steps.push(format!(
                        "{}: {}",
                        task.content,
                        task.note
                            .as_deref()
                            .unwrap_or("No blocking reason recorded")
                    ));
                }
            }
        }
        let open_deliverables = working_state::open_deliverables(working);
        let blocked_deliverables = working["deliverables"]
            .as_array()
            .is_some_and(|items| items.iter().any(|item| item["status"] == "blocked"));
        Self {
            retained_steps,
            working,
            open_steps,
            blocked_steps,
            open_follow_ups,
            open_deliverables,
            blocked_deliverables,
        }
    }

    pub(in crate::agent) fn has_open_steps(&self) -> bool {
        !self.open_steps.is_empty()
    }

    pub(in crate::agent) fn has_open_deliverables(&self) -> bool {
        !self.open_deliverables.is_empty()
    }

    pub(in crate::agent) fn remaining_work(&self) -> usize {
        self.open_steps.len() + self.open_deliverables.len()
    }

    pub(in crate::agent) fn has_actionable_work(&self) -> bool {
        self.open_steps.len() > self.blocked_steps.len()
            || self
                .open_deliverables
                .iter()
                .any(|item| matches!(item["status"].as_str(), Some("open" | "in_progress")))
    }

    #[allow(dead_code)]
    pub(in crate::agent) fn open_deliverables(&self) -> &[Value] {
        &self.open_deliverables
    }

    /// True when at least one execution step or declared deliverable is explicitly blocked.
    pub(in crate::agent) fn has_external_blocker(&self) -> bool {
        !self.blocked_steps.is_empty() || self.blocked_deliverables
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
        if !self.blocked_steps.is_empty() {
            return Some(format!(
                "Explicitly blocked tasks remain. Resolve their prerequisites or report outcome=blocked.\n{}",
                self.blocked_steps.join("\n")
            ));
        }
        if let Some(reason) = working_state::completion_blocker(self.working) {
            return Some(reason);
        }
        if !self.open_steps.is_empty() {
            return Some(format!(
                "Execution steps remain open: {}. Complete or explicitly block them; a final reply does not close them.",
                self.open_steps.join("; ")
            ));
        }
        None
    }

    /// Counts only; keep the three-field UI notice contract. Details live in the ledger.
    pub(in crate::agent) fn outstanding_notice(&self) -> Option<String> {
        let steps = self.open_steps.len() + self.retained_steps;
        let deliverables = self.open_deliverables.len();
        let follow_ups = self.open_follow_ups;
        (steps + deliverables + follow_ups > 0).then(|| format!(
            "Outstanding work retained: {steps} execution step(s), {deliverables} required deliverable(s), {follow_ups} optional follow-up(s)."
        ))
    }
}

#[cfg(test)]
mod tests;
