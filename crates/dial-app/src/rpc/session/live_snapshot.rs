//! Recoverable interaction state, reduced under the event-envelope lock.
use serde_json::{Value, json};
use std::io::{self, Write};

// The Rust client accepts at most 64 MiB per frame. Leave 2 MiB for the response envelope,
// including a plain-RPC request id (the complete incoming request is limited to 1 MiB).
pub(in crate::rpc) const MAX_RECOVERY_SNAPSHOT_BYTES: usize = 62 * 1024 * 1024;

/// Serialized size of `value` when it is at most `limit` bytes; `None` as soon as it is larger.
/// Counting through serde_json measures escaping and UTF-8 exactly without allocating another JSON
/// copy, and an oversized value is never serialized whole just to be refused.
pub(in crate::rpc) fn serialized_within(value: &Value, limit: usize) -> Option<usize> {
    struct Budget {
        written: usize,
        limit: usize,
    }
    impl Write for Budget {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.written += bytes.len();
            if self.written > self.limit {
                return Err(io::Error::other("over the byte budget"));
            }
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut budget = Budget { written: 0, limit };
    serde_json::to_writer(&mut budget, value).ok()?;
    Some(budget.written)
}

/// Refuse oversized recovery results before any response bytes reach the transport.
pub(in crate::rpc) fn bounded(snapshot: Value, limit: usize) -> anyhow::Result<Value> {
    if serialized_within(&snapshot, limit).is_none() {
        return Err(super::coded(
            super::ErrorCode::Refused,
            format!(
                "recovery snapshot exceeds the {limit}-byte response budget; history was not truncated; use messages_page for history and state.live for interactions (these do not clear a full-history gap)"
            ),
        ));
    }
    Ok(snapshot)
}

#[derive(Default)]
pub(in crate::rpc) struct LiveSnapshot {
    approvals: Vec<Value>,
    question: Option<Value>,
    todo: Vec<Value>,
}

impl LiveSnapshot {
    pub(in crate::rpc) fn observe(&mut self, event: &Value) {
        match event["event"].as_str() {
            Some("ready" | "active_session") => *self = Self::default(),
            Some("approval") => {
                self.approvals
                    .retain(|old| old["approval_id"] != event["approval_id"]);
                self.approvals.push(event.clone());
            }
            Some("approval_resolved") => {
                self.approvals
                    .retain(|old| old["approval_id"] != event["approval_id"]);
            }
            Some("question") => self.question = Some(event["request"].clone()),
            Some("question_closed") => {
                if self
                    .question
                    .as_ref()
                    .is_some_and(|question| question["question_id"] == event["question_id"])
                {
                    self.question = None;
                }
            }
            Some("todo") => self.todo = event["tasks"].as_array().cloned().unwrap_or_default(),
            _ => {}
        }
    }

    pub(in crate::rpc) fn snapshot(&self, session_id: Option<&str>, seq: u64) -> Value {
        json!({"session_id":session_id,"seq":seq,"pending_approvals":self.approvals,"question":self.question,"todo":self.todo})
    }
}

#[cfg(test)]
mod tests;
