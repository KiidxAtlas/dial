//! Reports one contradiction: adjacent Eval cells in different runtimes gave opposite verdicts on
//! the same named check of the same saved bytes. Stores fingerprints only, never source or output.
use super::ToolCall;
use crate::runtime::{
    execution::{ObservationKind, ToolStatus},
    tool_output::ToolOutput,
};
use serde_json::Value;
use std::hash::{DefaultHasher, Hash, Hasher};

#[derive(Default)]
pub(in crate::agent) struct ProbeGuard {
    /// Subject, runtime and verdict of each check in the previous cell.
    checks: Vec<(u64, u64, bool)>,
    conflict_reported: bool,
}

fn key(value: impl Hash) -> u64 {
    let mut hash = DefaultHasher::new();
    value.hash(&mut hash);
    hash.finish()
}

impl ProbeGuard {
    pub(in crate::agent) fn clear(&mut self) {
        *self = Self::default();
    }

    pub(in crate::agent) fn observe(
        &mut self,
        call: &ToolCall,
        output: &ToolOutput,
    ) -> Option<&'static str> {
        let settled = matches!(
            ToolStatus::from_output(output),
            ToolStatus::Ok | ToolStatus::Error
        ) && output.execution.namespace_reset.is_none()
            && output
                .execution
                .observation
                .as_ref()
                .is_some_and(|o| o.kind == ObservationKind::Wait && o.satisfied);
        let Some(data) = output
            .data
            .as_ref()
            .filter(|_| call.name == "eval" && settled)
        else {
            self.clear();
            return None;
        };
        self.conflict(&data["checks"]).then_some(
            "\n<dial-notice kind=\"runtime_conflict\">Different runtimes disagree on a named check of the same bytes. Compare the harness, inputs and engine semantics; use the requested consumer before changing the artifact. A substitute cannot settle it.</dial-notice>",
        )
    }

    fn conflict(&mut self, checks: &Value) -> bool {
        let mut conflict = false;
        let mut next = Vec::new();
        for check in checks.as_array().into_iter().flatten().take(32) {
            let (Some(name), Some(path), Some(digest), Some(runtime), Some(passed)) = (
                check["name"].as_str(),
                check["source"]["path"].as_str(),
                check["source"]["sha256"].as_str(),
                check["runtime"].as_str(),
                check["passed"].as_bool(),
            ) else {
                continue;
            };
            let subject = key((name, path, digest));
            let backend = key(runtime);
            conflict |= self
                .checks
                .iter()
                .any(|&(s, b, p)| s == subject && b != backend && p != passed);
            next.push((subject, backend, passed));
        }
        self.checks = next;
        let reported = std::mem::replace(&mut self.conflict_reported, conflict);
        conflict && !reported
    }
}
