use serde_json::Value;

/// Worker result payload; its state is the shared execution lifecycle.
pub(in crate::agent) struct Status {
    pub phase: crate::runtime::Phase,
    pub text: String,
}
impl Status {
    pub fn done(text: String) -> Self {
        Self {
            phase: crate::runtime::Phase::Completed,
            text,
        }
    }
    pub fn failed(text: String) -> Self {
        Self {
            phase: crate::runtime::Phase::Failed,
            text,
        }
    }
    pub fn incomplete(text: String) -> Self {
        Self {
            phase: crate::runtime::Phase::Incomplete,
            text,
        }
    }
    pub fn interrupted() -> Self {
        Self {
            phase: crate::runtime::Phase::Interrupted,
            text: "interrupted".into(),
        }
    }
    /// Keep the established task-tool wire spelling; runtime nodes use canonical phases.
    pub fn wire(&self) -> &'static str {
        match self.phase {
            crate::runtime::Phase::Completed => "done",
            crate::runtime::Phase::NeedsInput => "needs_input",
            state => state.label(),
        }
    }
}

pub(in crate::agent) struct Outcome {
    pub status: Status,
    pub data: Option<Value>,
    /// Execution lifecycle, never mixed into an output-schema payload.
    pub isolation: Option<crate::agent::workers::isolation::Merge>,
    pub acceptance: crate::agent::verify::worker_acceptance::Acceptance,
    /// Child-local observations at settlement, not acceptance of the integrated workspace.
    pub child_evidence: Option<Value>,
    /// Non-executing guidance identities/reminders, separate from validated child output.
    pub portable_rules: Option<Value>,
    /// Model requests made.
    pub steps: u32,
    pub retryable_provider: bool,
    pub model_route: Option<Value>,
    /// Controller-owned exact inspection identities; never part of the worker's validated answer.
    pub inspections: crate::agent::workflow::efficiency::Inspections,
    /// Controller-owned read receipts for worker reports; never part of the worker's answer.
    pub read_receipts: crate::agent::workers::read_receipts::ReadReceipts,
    pub scheduling: crate::agent::workflow::efficiency::Scheduling,
    /// The child's conversation at finish, moved out so a retained slot can continue it.
    pub conversation: Option<ChildConversation>,
}
/// A finished child's validated history and the tool names it was run with.
pub(in crate::agent) struct ChildConversation {
    pub messages: Vec<Value>,
    pub tools: Vec<String>,
}
impl crate::agent::run::engine::Terminal for Outcome {
    fn prevent_completion(&mut self, reason: &str) {
        if self.status.phase == crate::runtime::Phase::Completed {
            self.status.phase = crate::runtime::Phase::Incomplete;
            self.status.text.push_str(&format!("\n{reason}"));
        }
    }
}

impl Outcome {
    /// Only short status tags may leave the private evidence record, never commands or output.
    pub(in crate::agent::workers) fn record_child_evidence(&mut self, evidence: &Value) {
        fn tag(value: &Value) -> Option<&str> {
            value.as_str().filter(|s| {
                (1..=64).contains(&s.len())
                    && s.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
            })
        }
        let checks = &evidence["checks"];
        self.child_evidence = tag(&evidence["verification_coverage"]).map(|coverage| {
            serde_json::json!({
                "verification_coverage": coverage,
                "current_inspection": tag(&checks["current_inspection"]),
                "unattended_evidence_reason": tag(&checks["unattended_evidence_reason"]),
                "result_review_status": tag(&checks["result_review_status"]),
            })
        });
    }

    pub fn incomplete(steps: u32, why: impl Into<String>) -> Self {
        Self {
            status: Status::incomplete(why.into()),
            data: None,
            isolation: None,
            acceptance: Default::default(),
            child_evidence: None,
            portable_rules: None,
            steps,
            retryable_provider: false,
            model_route: None,
            inspections: Default::default(),
            read_receipts: Default::default(),
            scheduling: Default::default(),
            conversation: None,
        }
    }
    pub fn failed(steps: u32, why: impl Into<String>) -> Self {
        Self {
            status: Status::failed(why.into()),
            data: None,
            isolation: None,
            acceptance: Default::default(),
            child_evidence: None,
            portable_rules: None,
            steps,
            retryable_provider: false,
            model_route: None,
            inspections: Default::default(),
            read_receipts: Default::default(),
            scheduling: Default::default(),
            conversation: None,
        }
    }
    pub fn interrupted(steps: u32) -> Self {
        Self {
            status: Status::interrupted(),
            data: None,
            isolation: None,
            acceptance: Default::default(),
            child_evidence: None,
            portable_rules: None,
            steps,
            retryable_provider: false,
            model_route: None,
            inspections: Default::default(),
            read_receipts: Default::default(),
            scheduling: Default::default(),
            conversation: None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::agent) enum MutationScope {
    Workspace,
    ManagedMemory,
    SourceRead,
}
