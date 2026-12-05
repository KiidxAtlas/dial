//! Bounded conversation previews from the same public pages used by the worker viewer.
use super::LiveTaskControl;
use crate::agent::workers::child_transcript::WorkerReader;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};

const WORKERS: usize = 12;
const EVENTS_PER_WORKER: usize = 24;
const PREVIEW_CHARS: usize = 160;

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkerActivityKind {
    Response,
    Tool,
    Error,
    Message,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct WorkerActivityEvent {
    pub kind: WorkerActivityKind,
    pub title: String,
    pub summary: String,
    /// Zero-based among public transcript messages, not raw journal records.
    pub entry: Option<usize>,
}

#[derive(Deserialize, Serialize)]
pub struct WorkerActivity {
    pub id: String,
    pub node: String,
    pub events: Vec<WorkerActivityEvent>,
}

#[derive(Default)]
pub(super) struct ActivityCache(BTreeMap<String, Follow>);

#[derive(Default)]
struct Follow {
    offset: u64,
    entry: usize,
    events: VecDeque<WorkerActivityEvent>,
}

impl LiveTaskControl {
    /// One bounded read per selected current-incarnation worker, with a cache shared across
    /// actor and busy RPC reads. Neither locks the worker registry during disk I/O nor follows
    /// paths supplied by callers. A new incarnation gets a fresh cursor and entry numbering.
    pub fn activity(&self) -> Vec<WorkerActivity> {
        let jobs: Vec<_> = self
            .jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter(|(_, job)| job.transcript.is_some() && self.tree.owns(&job.body))
            .map(|(id, job)| (id.clone(), job.clone()))
            .collect();
        let mut candidates: Vec<_> = jobs
            .into_iter()
            .map(|(id, job)| {
                let (node, at) = job.body.read(|n| {
                    let at = n.result.data.as_ref().and_then(|data| {
                        data["last_activity_ms"]
                            .as_u64()
                            .or(data["started_ms"].as_u64())
                    });
                    (n.id.clone(), at.unwrap_or(0))
                });
                (at, node, id, job)
            })
            .collect();
        // The registry is ordered by public id; preserve that order when times tie.
        candidates.sort_by_key(|(at, _, _, _)| std::cmp::Reverse(*at));
        candidates.truncate(WORKERS);
        let mut cache = self.activity.lock().unwrap_or_else(|e| e.into_inner());
        cache
            .0
            .retain(|node, _| candidates.iter().any(|(_, n, _, _)| n == node));
        let mut feeds = Vec::new();
        for (_, node, id, job) in candidates {
            let Some(reader) = &job.transcript else {
                continue;
            };
            let events = cache.0.entry(node.clone()).or_default().advance(reader);
            if let Some(events) = events
                && self.current_node(&id).as_deref() == Some(&node)
            {
                feeds.push(WorkerActivity { id, node, events });
            } else {
                cache.0.remove(&node);
            }
        }
        feeds
    }
}

impl Follow {
    fn advance(&mut self, reader: &WorkerReader) -> Option<Vec<WorkerActivityEvent>> {
        let page = reader.page(self.offset).ok()?;
        self.offset = page["next"].as_u64()?;
        for message in page["messages"].as_array()? {
            let entry = Some(self.entry);
            self.entry += 1;
            let text = message["content"].as_str().unwrap_or_default();
            match message["role"].as_str() {
                Some("user") => self.push_text(WorkerActivityKind::Message, "prompt", text, entry),
                Some("assistant") => {
                    self.push_text(WorkerActivityKind::Response, "response", text, entry);
                    if let Some(calls) = message["tool_calls"].as_array() {
                        for call in calls {
                            let name = call["function"]["name"].as_str().unwrap_or("tool");
                            self.push(event(WorkerActivityKind::Tool, name, "", entry));
                        }
                    }
                }
                Some("tool") => {
                    let (kind, title) = if message["is_error"] == true {
                        (WorkerActivityKind::Error, "tool failed")
                    } else {
                        (WorkerActivityKind::Tool, "tool result")
                    };
                    // Raw tool input/output can contain arbitrary workspace or credential data.
                    self.push(event(kind, title, "", entry));
                }
                _ => {}
            }
        }
        let pending = page["pending"].as_str().unwrap_or_default();
        let pending = (!pending.trim().is_empty())
            .then(|| event(WorkerActivityKind::Response, "responding", pending, None));
        let skip = usize::from(pending.is_some() && self.events.len() == EVENTS_PER_WORKER);
        Some(
            self.events
                .iter()
                .skip(skip)
                .cloned()
                .chain(pending)
                .collect(),
        )
    }

    fn push_text(
        &mut self,
        kind: WorkerActivityKind,
        title: &str,
        text: &str,
        entry: Option<usize>,
    ) {
        if !text.trim().is_empty() {
            self.push(event(kind, title, text, entry));
        }
    }

    fn push(&mut self, event: WorkerActivityEvent) {
        if self.events.len() == EVENTS_PER_WORKER {
            self.events.pop_front();
        }
        self.events.push_back(event);
    }
}

fn event(
    kind: WorkerActivityKind,
    title: &str,
    summary: &str,
    entry: Option<usize>,
) -> WorkerActivityEvent {
    let preview = |text: &str| {
        // Take only a one-line preview and never emit terminal control characters.
        text.split_whitespace()
            .flat_map(|word| word.chars().chain(std::iter::once(' ')))
            .filter(|c| !c.is_control())
            .take(PREVIEW_CHARS)
            .collect::<String>()
            .trim_end()
            .to_owned()
    };
    WorkerActivityEvent {
        kind,
        title: preview(title),
        summary: preview(summary),
        entry,
    }
}

#[cfg(test)]
mod tests;
