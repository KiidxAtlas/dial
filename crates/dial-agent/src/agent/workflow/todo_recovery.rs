//! Keep rejected todo updates at the request tail until the plan actually changes.
use crate::agent::{safety::guard, workflow::todo::TodoList};
use crate::llm::ToolCall;
use serde_json::Value;

const FAILURE_LIMIT: u32 = 4;

/// Syntax the model actually received for this request, not a catalog capability.
#[derive(Clone, Copy)]
pub(in crate::agent) enum Surface {
    Native,
    Plan { create: bool, update: bool },
}

impl Surface {
    pub fn offered(tools: &[Value]) -> Option<Self> {
        let offered =
            |action| crate::agent::run::public_tools::offers_action(tools, "plan", action, "todo");
        let (create, update) = (offered("create"), offered("update"));
        if create || update || offered("view") {
            Some(Self::Plan { create, update })
        } else if tools.iter().any(|tool| {
            tool["function"]["name"] == "todo" && crate::llm::tool_offer::mark_of(tool).callable
        }) {
            Some(Self::Native)
        } else {
            None
        }
    }
}

#[derive(Default)]
pub(in crate::agent) struct TodoRecovery {
    failures: u32,
    reminder: Option<String>,
    /// Arguments of the last rejected update and how many times they were resent unchanged.
    repeated: (String, u32),
}

impl TodoRecovery {
    pub fn observe(
        &mut self,
        call: &ToolCall,
        failed: bool,
        changed: bool,
        diagnostic: &str,
        todo: &TodoList,
        surface: Surface,
    ) -> Option<String> {
        if !failed {
            // Polling the plan, or resending it unchanged, is not recovery.
            if changed {
                *self = Self::default();
            }
            return None;
        }
        self.failures += 1;
        let key = call.arguments.to_string();
        self.repeated = match &self.repeated {
            (last, count) if *last == key => (key, count + 1),
            _ => (key, 1),
        };
        let can_update = matches!(
            surface,
            Surface::Native | Surface::Plan { update: true, .. }
        );
        let correction = if let Some(hint) = todo.completion_hint()
            && can_update
        {
            let usage = match surface {
                Surface::Native => format!("`todo` {hint}"),
                Surface::Plan { .. } => format!(
                    "`plan` {}",
                    serde_json::json!({"action":"update","op":hint["op"]})
                ),
            };
            format!(
                "After the work, close the active task with {usage}; no finding or evidence is required. Optional notes must be valid strings/references."
            )
        } else if todo.is_empty() {
            match surface {
                Surface::Native => "Empty plan: for substantial work use `todo` {\"op\":\"set\",\"tasks\":[{\"content\":\"<next step>\"}]}; otherwise omit todo.".to_owned(),
                Surface::Plan { create: true, .. } => "Empty plan: for substantial work use `plan` {\"action\":\"create\",\"tasks\":[{\"content\":\"<next step>\"}]}; otherwise omit plan bookkeeping.".to_owned(),
                Surface::Plan { .. } => "No plan is active. Follow only the plan operations currently offered.".to_owned(),
            }
        } else if can_update {
            "No active task: start a current task, close one by index, or append necessary work."
                .to_owned()
        } else {
            "Use only currently offered plan operations; the current step remains unchanged."
                .to_owned()
        };
        let index_note = if can_update {
            " Use a top-level 1-based index, not one inside tasks; omit it for the active task."
        } else {
            ""
        };
        // Repeated rejections escalate the same reminder; the turn is never ended for them.
        let attempts = self.failures.max(self.repeated.1);
        let escalation = if attempts >= FAILURE_LIMIT && attempts.is_multiple_of(FAILURE_LIMIT) {
            let next = if can_update {
                "Correct the update or block the step with a concrete reason."
            } else {
                "Correct the arguments using an offered operation."
            };
            format!("\nEscalation: {attempts} rejections without a plan change. {next}")
        } else {
            String::new()
        };
        let advice = format!(
            "[Todo recovery from Dial]\nRejected: {}\n{correction}{index_note}{escalation}",
            guard::clip_middle(diagnostic.lines().next().unwrap_or(diagnostic), 800)
        );
        self.reminder = Some(advice.clone());
        Some(advice)
    }

    pub fn apply(&self, messages: &mut Vec<Value>) {
        if let Some(reminder) = &self.reminder {
            messages.push(crate::agent::run::guidance::note(
                crate::agent::run::guidance::Priority::Failure,
                reminder.as_str(),
            ));
        }
    }
}

/// A response whose only calls are `todo` spends a full request (the whole context re-sent)
/// on bookkeeping. Say so once per turn, in the todo result, so later updates ride along with
/// real work, but only when the current offer permits it.
pub(in crate::agent) fn solo_update_note<'a>(
    calls: &[ToolCall],
    batch_enabled: bool,
    mut offered: impl Iterator<Item = &'a str>,
    already_noted: bool,
) -> Option<&'static str> {
    (!already_noted
        && batch_enabled
        && !calls.is_empty()
        && calls.iter().all(|call| call.name == "todo")
        && offered.any(|name| !matches!(name, "todo" | "finish" | "ask" | "tool_load" | "tool_search")))
    .then_some(
        "<dial-notice kind=\"todo_only_response\">Batch independent todo updates with real work when possible.</dial-notice>",
    )
}

/// A todo marked done while the most recent `edit`/`write` of the turn was refused: the step's
/// change may be missing, since nothing from a refused edit lands. Flags the claim in the todo
/// result; it does not check the claim itself.
pub(in crate::agent) fn refused_edit_done_note(
    call: &ToolCall,
    succeeded: bool,
    last_edit_refused: bool,
) -> Option<&'static str> {
    (succeeded
        && last_edit_refused
        && call.name == "todo"
        && crate::agent::workflow::todo::requested_op(&call.arguments) == Some("done"))
    .then_some(
        "<dial-notice kind=\"todo_done_after_refused_edit\">The last edit/write was refused; nothing from it landed. If required for this step, re-read and apply it before claiming done.</dial-notice>",
    )
}

#[cfg(test)]
mod tests;
