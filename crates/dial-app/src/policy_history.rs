//! Live approval-policy decisions for `/permissions why`, independent of journals and events.
use crate::agent::safety::approval::{PolicyExplanation, PolicyReason};
use std::collections::VecDeque;

pub(crate) const MAX_ROWS: usize = 20;
pub(crate) const MAX_ROW_BYTES: usize = 2048;

#[derive(Default)]
pub(crate) struct PolicyHistory(VecDeque<String>);

impl PolicyHistory {
    pub(crate) fn record(&mut self, tool: &str, explanation: &PolicyExplanation) {
        let row = policy_log_row(tool, explanation);
        if self.0.len() == MAX_ROWS {
            self.0.pop_front();
        }
        self.0.push_back(row);
    }

    pub(crate) fn rows(&self) -> impl Iterator<Item = &str> {
        self.0.iter().rev().map(String::as_str)
    }
}

pub(crate) fn text<'a>(rows: impl IntoIterator<Item = &'a str>) -> String {
    let rows: Vec<_> = rows.into_iter().collect();
    if rows.is_empty() {
        "No tool call has passed the approval policy in this session yet.".into()
    } else {
        format!(
            "Most recent first. Each row names the rule that decided the call and what would change it.\n{}",
            rows.join("\n")
        )
    }
}

/// One row: the deciding rule, then the control that would change it.
fn policy_log_row(tool: &str, explanation: &PolicyExplanation) -> String {
    let change = match explanation.reason {
        PolicyReason::DenyRule | PolicyReason::AllowRule => {
            "remove the rule with /permissions remove <number>"
        }
        PolicyReason::ReadOnly => "leave read-only mode with /approval",
        PolicyReason::PlanMode => "approve a plan, or leave plan mode with /plan",
        PolicyReason::Cancelled => "nothing; the request was cancelled before it ran",
        PolicyReason::AutomaticMode => "choose /approval ask or /approval write to be prompted",
        PolicyReason::WorkspaceWrite => "choose /approval ask to be prompted for edits",
        PolicyReason::SafeCall => "a deny rule (/permissions deny <tool>) is checked first",
        PolicyReason::GeneratedCheck => "checks the harness generates run without a prompt",
        PolicyReason::PromptRequired => {
            "allow it for the session or project in the prompt, or add /permissions allow <tool>"
        }
        PolicyReason::OperatorAllow | PolicyReason::OperatorDeny => {
            "your answer to the approval prompt"
        }
        PolicyReason::HookVeto => "edit or disable the pre-tool hook in /hooks",
    };
    let decision = format!("{tool}: {explanation}");
    let mut decision = crate::ui::text::one_line(&crate::storage::redact::redact_text(&decision));
    let hint = format!(". To change: {change}.");
    let limit = MAX_ROW_BYTES - hint.len();
    if decision.len() > limit {
        decision.truncate(decision.floor_char_boundary(limit - '…'.len_utf8()));
        decision.push('…');
    }
    decision.push_str(&hint);
    decision
}

#[cfg(test)]
mod tests;
