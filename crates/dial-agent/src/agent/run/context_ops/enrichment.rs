//! Optional post-edit hints are polled, never awaited. Exact effect and instruction identities
//! bind results to the context that requested them; they never become verification evidence.
use crate::agent::Agent;
use crate::agent::verify::evidence::Revision;
use crate::tools::knowledge::codebase::{Codebase, enrichment::Task};
use serde_json::{Value, json};

/// Session record and worker transcript line: one hint, and whether a request carried it.
pub(in crate::agent) const RECORD: &str = "edit_hint";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::agent) struct Stamp {
    pub revision: Revision,
    pub instruction: u64,
}

#[derive(Default)]
pub(in crate::agent) struct Enrichment {
    pending: Option<(Stamp, Task)>,
    /// Hints handed out by `poll` that no answered request has settled yet.
    offered: Vec<String>,
}

impl Enrichment {
    /// Cancel and discard on every effect/steering change, even if the result is already ready.
    pub fn invalidate(&mut self, current: Stamp) {
        if self
            .pending
            .as_ref()
            .is_some_and(|(stamp, _)| *stamp != current)
        {
            self.pending = None;
        }
    }

    /// Returns false for a busy worker; optional enrichment never queues behind an older job.
    /// Edits are recorded even then, and reported with the next admitted request.
    pub fn submit(
        &mut self,
        cache: &Codebase,
        edited: &[String],
        related: Vec<String>,
        current: Stamp,
    ) -> bool {
        self.invalidate(current);
        if self.pending.is_some() {
            cache.record_edits(edited);
            return false;
        }
        self.pending = cache
            .try_edit_hints(edited, related)
            .map(|task| (current, task));
        self.pending.is_some()
    }

    /// Ready hints can be attached to a later tool result or a bounded advisory request note.
    /// There is deliberately no wait, timeout, heartbeat or join on the turn's critical path.
    pub fn poll(&mut self, current: Stamp) -> Option<String> {
        self.invalidate(current);
        let hints = match self.pending.as_ref()?.1.try_take() {
            Ok(hints) => hints,
            Err(std::sync::mpsc::TryRecvError::Empty) => return None,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.pending = None;
                return None;
            }
        };
        self.pending = None;
        if hints.text.is_empty() {
            return None;
        }
        self.offered.push(hints.text.clone());
        Some(hints.text)
    }

    /// Settle offered hints against `sent`, the exact request a reply answered. Higher-priority
    /// advice can displace a queued hint, so being queued does not mean the model saw it.
    pub fn settle_offered(&mut self, sent: &[Value]) -> Vec<Value> {
        std::mem::take(&mut self.offered)
            .into_iter()
            .map(|text| {
                let delivered = sent.iter().any(|message| {
                    message["dial_transient"] == true
                        && message["content"]
                            .as_str()
                            .is_some_and(|content| content.contains(&text))
                });
                let outcome = if delivered { "delivered" } else { "not_sent" };
                json!({"version":1,"outcome":outcome,"text":text})
            })
            .collect()
    }
}

impl Agent<'_> {
    /// Keep hint outcomes for later measurement, placed before the reply that could act on them.
    /// A worker's private session is discarded, so its records go to its transcript.
    pub(in crate::agent) fn record_edit_hints(
        &mut self,
        hints: Vec<Value>,
        ui: &mut dyn crate::agent::Ui,
    ) {
        for hint in hints {
            let saved = match &self.grant {
                Some(grant) => grant
                    .transcript
                    .as_ref()
                    .map_or(Ok(()), |transcript| transcript.edit_hint(&hint)),
                None if self.session.owns_journal() => {
                    self.session.append_custom_entry(RECORD, hint).map(|_| ())
                }
                None => Ok(()),
            };
            if let Err(error) = saved {
                ui.diagnostic(&format!("Post-edit hint was not recorded: {error:#}"));
            }
        }
    }
}

#[cfg(test)]
mod tests;
