//! One authorization boundary for synchronous and live delegated tool calls.
use super::{Denial, Effect, PermissionRule, PolicyReason, ShellPolicy};
use crate::{agent::Ui, config::types::Approval, llm::ToolCall};
use std::{
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

/// Authority source of a call, kept outside model-controlled tool arguments.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::agent) enum CallProvenance {
    #[default]
    Structured,
    RecoveredText,
    /// A secondary, local project-memory read must not prompt or inherit other tool grants.
    AuxiliaryRead,
}

impl CallProvenance {
    pub fn from_reply(reply: &crate::llm::Reply) -> Self {
        if reply.text_calls_lifted {
            Self::RecoveredText
        } else {
            Self::Structured
        }
    }
}

/// Recovered text never consumes a grant or batch ticket. Only explicit YOLO can skip
/// its exact-call prompt; it must not skip a watch's separate one-shot consent.
pub(in crate::agent) fn authorize_recovered_call(
    policy: &WorkerPolicy<'_>,
    call: &ToolCall,
    summary: &str,
    ui: &mut dyn Ui,
) -> Result<(), Denial> {
    let cancelled = || {
        [policy.cancel, policy.interrupt]
            .into_iter()
            .flatten()
            .any(|flag| flag.load(Ordering::SeqCst))
    };
    if cancelled() {
        super::explain(ui, call, PolicyReason::Cancelled);
        return Err(Denial::User);
    }
    if let Some(rule) =
        super::matching_shell_rule(policy.rules, call, policy.root, policy.shell, Effect::Deny)
    {
        super::explain_matching_rule(ui, call, rule);
        return Err(Denial::Rule);
    }
    if policy.approval == Approval::Readonly {
        super::explain(ui, call, PolicyReason::ReadOnly);
        return Err(Denial::ReadOnly);
    }
    if policy.approval == Approval::Yolo
        && !super::starts_watch(call)
        && super::matching_shell_rule(policy.rules, call, policy.root, policy.shell, Effect::Ask)
            .is_none()
    {
        super::explain(ui, call, PolicyReason::AutomaticMode);
        return Ok(());
    }
    super::explain(ui, call, PolicyReason::PromptRequired);
    let preview = super::ApprovalPreview {
        once: "This call was recovered from model text, not a structured tool call.".into(),
        session: None,
        project: None,
        unavailable_reason: Some("Recovered calls ask every time.".into()),
        undo: String::new(),
    };
    let decision =
        ui.approve_call_with_preview(&call.id, &call.name, summary, &preview, policy.cancel);
    let reason = if cancelled() {
        PolicyReason::Cancelled
    } else if decision == crate::agent::Decision::Deny {
        PolicyReason::OperatorDeny
    } else {
        PolicyReason::OperatorAllow
    };
    super::explain(ui, call, reason);
    if matches!(reason, PolicyReason::Cancelled | PolicyReason::OperatorDeny) {
        Err(Denial::User)
    } else {
        Ok(())
    }
}

pub(in crate::agent) struct WorkerPolicy<'a> {
    pub approval: Approval,
    pub rules: &'a mut Vec<PermissionRule>,
    pub root: &'a Path,
    pub read_only: bool,
    pub shell: ShellPolicy,
    pub cancel: Option<&'a AtomicBool>,
    pub interrupt: Option<&'a AtomicBool>,
}

pub(in crate::agent) fn authorize_worker_call(
    policy: WorkerPolicy<'_>,
    call: &ToolCall,
    summary: &str,
    needs_approval: bool,
    provenance: CallProvenance,
    ui: &mut dyn Ui,
) -> Result<(), Denial> {
    let cancelled = || {
        [policy.cancel, policy.interrupt]
            .into_iter()
            .flatten()
            .any(|flag| flag.load(Ordering::SeqCst))
    };
    if cancelled() {
        super::explain(ui, call, PolicyReason::Cancelled);
        return Err(Denial::User);
    }
    let needs_approval =
        needs_approval || (call.name == "bash" && policy.shell == ShellPolicy::Opaque);
    let prior_rules = policy.rules.len();
    let result = if let Some(rule) =
        super::matching_shell_rule(policy.rules, call, policy.root, policy.shell, Effect::Deny)
    {
        super::explain_matching_rule(ui, call, rule);
        Err(Denial::Rule)
    } else if needs_approval && policy.read_only {
        super::explain(ui, call, PolicyReason::ReadOnly);
        Err(Denial::ReadOnly)
    } else if provenance == CallProvenance::AuxiliaryRead
        && (needs_approval || super::asked_by_rule(policy.rules, call, policy.root).is_some())
    {
        Err(Denial::Rule)
    } else if provenance == CallProvenance::RecoveredText {
        authorize_recovered_call(&policy, call, summary, ui)
    } else if !needs_approval {
        super::explain(ui, call, PolicyReason::SafeCall);
        Ok(())
    } else {
        // Delegates may add session grants, but never persist project permission rules.
        super::authorize_inner(
            policy.approval,
            policy.rules,
            (policy.root, policy.shell),
            call,
            summary,
            ui,
            (policy.cancel, false),
        )
        .map(|_| ())
    };
    if cancelled() {
        policy.rules.truncate(prior_rules);
        if let Some(cancel) = policy.cancel {
            cancel.store(true, Ordering::SeqCst);
        }
        super::explain(ui, call, PolicyReason::Cancelled);
        Err(Denial::User)
    } else {
        result
    }
}

#[cfg(test)]
mod tests;
