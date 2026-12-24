//! What Dial does when a reply goes in circles: one bounded retry sequence shared by every detector,
//! and a private record of each stop so its cause can be investigated later.
//!
//! Records hold the redacted request and reply. They stay in the project's private state directory
//! and Dial never sends them anywhere. `crates/dial-llm/examples/loop_probe.rs` inspects and replays them.

use crate::llm::thinking_loop::{LoopEvidence, LoopKind};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// Stops without an accepted reply between them after which a request stops retrying by itself.
/// The main turn then asks again as a new step, so its time, cost and step limits and any waiting
/// user message are checked before each further attempt. Side requests fail.
pub(in crate::agent) const MAX_REQUEST_STOPS: u32 = 3;
/// Records kept per project; older ones are deleted.
const MAX_RECORDS: usize = 50;
/// Bytes of the stopped reply kept in a record, from its end.
pub(in crate::agent) const MAX_REPLY_BYTES: usize = 64 * 1024;
const MAX_LISTED_CALLS: usize = 6;
const MAX_CALL_CHARS: usize = 160;
const MAX_QUOTE_CHARS: usize = 200;

/// Attached to the error of a stopped reply.
#[derive(Debug, Clone)]
pub(in crate::agent) struct Stopped {
    pub evidence: LoopEvidence,
    /// The reply up to the stop, reasoning and answer text together.
    pub reply: String,
}

impl std::fmt::Display for Stopped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the model kept repeating itself")
    }
}

/// Where the current request's stops are recorded.
#[derive(Debug, Clone)]
pub(in crate::agent) struct Site {
    pub dir: PathBuf,
    pub session: String,
    pub step: u32,
}

/// The stops since the last accepted reply. Lives for one turn.
#[derive(Debug, Default)]
pub(in crate::agent) struct LoopLog {
    pub site: Option<Site>,
    pub stops: u32,
    /// The notice for the next step's request, when the last request handed its retry to the turn.
    pub redirect: Option<String>,
    /// The latest record, until the next reply shows whether the retry worked.
    open: Option<(PathBuf, Value)>,
}

/// One stop, as recorded.
pub(in crate::agent) struct Stop<'a> {
    pub stopped: &'a Stopped,
    pub reason: &'a str,
    pub model: &'a str,
    /// The request body as sent, or null when the transport does not expose it.
    pub request: Value,
    pub retrying: bool,
}

impl LoopLog {
    /// Counts a stop and saves its record. Returns the record's path when it was saved.
    pub fn stop(&mut self, stop: Stop<'_>) -> anyhow::Result<Option<PathBuf>> {
        self.stops += 1;
        self.settle("looped_again", &[])?;
        let Some(site) = &self.site else {
            return Ok(None);
        };
        let at_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_millis() as u64);
        let mut record = json!({
            "version": 1,
            "at_ms": at_ms,
            "session": site.session,
            "step": site.step,
            "model": stop.model,
            "stop": self.stops,
            "kind": stop.stopped.evidence.kind,
            "reason": stop.reason,
            "repeated": stop.stopped.evidence.repeated,
            "reply": stop.stopped.reply,
            "retrying": stop.retrying,
            "request": stop.request,
            "next": null,
        });
        // A replay of a redacted request is not the same request, so say how much was replaced.
        record["redactions"] = json!(crate::storage::redact::redact_value(&mut record));
        crate::platform::atomic::private_dir(&site.dir)?;
        let path = site
            .dir
            .join(format!("{at_ms:013}-{}-{}.json", site.step, self.stops));
        crate::platform::atomic::write_private(&path, &serde_json::to_vec_pretty(&record)?)?;
        prune(&site.dir);
        self.open = stop.retrying.then(|| (path.clone(), record));
        Ok(Some(path))
    }

    /// Completes the latest record with what the next reply did.
    pub fn settle(&mut self, outcome: &str, tools: &[&str]) -> anyhow::Result<()> {
        let Some((path, mut record)) = self.open.take() else {
            return Ok(());
        };
        record["next"] = json!({"outcome": outcome, "tools": tools});
        crate::platform::atomic::write_private(&path, &serde_json::to_vec_pretty(&record)?)
    }
}

/// Deletes the oldest records over the limit. Names start with the time, so they sort by age.
fn prune(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut records: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .collect();
    records.sort();
    let excess = records.len().saturating_sub(MAX_RECORDS);
    for path in &records[..excess] {
        // A record that cannot be deleted now is retried after the next stop.
        let _ = std::fs::remove_file(path);
    }
}

fn clip(text: &str, chars: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(chars) {
        Some((end, _)) => format!("{}…", &line[..end]),
        None => line,
    }
}

/// The repeated text on one short, redacted line.
pub(in crate::agent) fn quote(evidence: &LoopEvidence) -> String {
    clip(
        &crate::storage::redact::redact_text(&evidence.repeated),
        MAX_QUOTE_CHARS,
    )
}

/// The latest tool calls since the user's last message that already have a result, oldest first.
pub(in crate::agent) fn completed_calls(messages: &[Value]) -> Vec<String> {
    let start = messages
        .iter()
        .rposition(|message| message["role"] == "user" && message["dial_transient"] != true)
        .unwrap_or(0);
    let recent = &messages[start..];
    let answered: std::collections::HashSet<&str> = recent
        .iter()
        .filter(|message| message["role"] == "tool")
        .filter_map(|message| message["tool_call_id"].as_str())
        .collect();
    let mut calls: Vec<String> = Vec::new();
    for call in recent
        .iter()
        .filter_map(|message| message["tool_calls"].as_array())
        .flatten()
        .filter(|call| call["id"].as_str().is_some_and(|id| answered.contains(id)))
    {
        let name = call["function"]["name"].as_str().unwrap_or("tool");
        let arguments = call["function"]["arguments"].as_str().unwrap_or_default();
        let line = clip(
            &crate::storage::redact::redact_text(&format!("{name} {arguments}")),
            MAX_CALL_CHARS,
        );
        if !calls.contains(&line) {
            calls.push(line);
        }
    }
    calls.split_off(calls.len().saturating_sub(MAX_LISTED_CALLS))
}

/// One sentence naming the finished calls, or nothing when there are none.
pub(in crate::agent) fn completed_note(messages: &[Value]) -> String {
    let calls = completed_calls(messages);
    if calls.is_empty() {
        return String::new();
    }
    format!(
        "\nAlready done, with results above: {}. Don't repeat these unless something changed.",
        calls.join("; ")
    )
}

/// The notice sent with a retry. `stops` counts this stop.
pub(in crate::agent) fn redirect(
    evidence: &LoopEvidence,
    messages: &[Value],
    stops: u32,
) -> String {
    let what = match evidence.kind {
        LoopKind::CodeBlock => "quoting the same code",
        LoopKind::Statements | LoopKind::Phrase => "restating the same sentences",
        LoopKind::ExactCycle | LoopKind::Paragraphs => "repeating the same text",
        LoopKind::HeaderRun => "writing headings without acting",
        LoopKind::Hesitation => "second-guessing itself instead of acting",
    };
    let next = if stops + 1 >= MAX_REQUEST_STOPS {
        "Earlier retries repeated too. Make one tool call now, or give your final answer now. If the task describes a problem you cannot find, say so."
    } else {
        "Take the next step now: run the check that settles the question, make the change, or answer. If the task doesn't match what you found, say so instead of looking again. Don't guess consequential details."
    };
    format!(
        "<dial-notice kind=\"thinking_loop\">\nYour last reply was stopped: it kept {what}: {:?}. Prior effects remain.{}\n{next}\n</dial-notice>",
        quote(evidence),
        completed_note(messages),
    )
}

/// The notice sent when a post-redirect retry came back completely empty (no text and no tool calls).
pub(in crate::agent) fn empty_after_redirect(messages: &[Value]) -> String {
    format!(
        "<dial-notice kind=\"thinking_loop\">\nYour redirected reply was empty. Prior effects remain.{}\nEmit your next tool call or final answer directly now.\n</dial-notice>",
        completed_note(messages),
    )
}

#[cfg(test)]
mod tests;
